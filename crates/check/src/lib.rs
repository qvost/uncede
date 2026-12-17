//! Independent source interpretation, destination observation, and preservation verdicts.

mod grist;
mod numeric;
mod probe;
mod references;
mod source;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer, ser::SerializeMap};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use uncede_artifact::*;

pub use grist::GristReadConnection;
pub use probe::DisposableDestinationSession;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Checked,
    Partial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingStatus {
    Matched,
    Changed,
    Unresolved,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Finding {
    pub obligation: String,
    pub status: FindingStatus,
    pub detail: String,
    pub evidence: Vec<Digest>,
}

#[derive(Clone, Debug, Serialize)]
struct DestinationObservation {
    format_version: u32,
    kind: &'static str,
    receipts: Vec<Digest>,
}

/// Constructed only by `evaluate`; deserializing a saved tag cannot mint a verdict.
#[derive(Clone, Debug)]
pub struct EvaluatedCandidate {
    format_version: u32,
    capture: Digest,
    contract: Digest,
    candidate: Digest,
    behavior_profile: BehaviorProfile,
    destination: DestinationIdentity,
    source_origin: EvidenceOrigin,
    checked_started_ms: u64,
    checked_finished_ms: u64,
    state_before: Option<String>,
    state_after: Option<String>,
    verdict: Verdict,
    findings: Vec<Finding>,
    limitations: Vec<String>,
    checker_build: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvaluationHeader {
    format_version: u32,
    capture: Digest,
    contract: Digest,
    candidate: Digest,
    #[serde(default, skip_serializing_if = "BehaviorProfile::is_legacy")]
    behavior_profile: BehaviorProfile,
    destination: DestinationIdentity,
    source_origin: EvidenceOrigin,
    checked_started_ms: u64,
    checked_finished_ms: u64,
    state_before: Option<String>,
    state_after: Option<String>,
    verdict: Verdict,
    limitations: Vec<String>,
    checker_build: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct FindingResult {
    status: FindingStatus,
    detail: String,
    evidence: Vec<Digest>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NormalizedFinding {
    obligation: String,
    result: usize,
}

// Field order matches the key-sorted objects in the persisted dictionary encoding.
#[derive(Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct BorrowedFindingResult<'a> {
    detail: &'a str,
    evidence: &'a [Digest],
    status: FindingStatus,
}

#[derive(Serialize)]
struct BorrowedNormalizedFinding<'a> {
    obligation: &'a str,
    result: usize,
}

struct PersistedEvaluation<'a> {
    report: &'a EvaluatedCandidate,
    finding_results: Vec<BorrowedFindingResult<'a>>,
    findings: Vec<BorrowedNormalizedFinding<'a>>,
}

impl Serialize for PersistedEvaluation<'_> {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let report = self.report;
        let mut map = serializer.serialize_map(Some(if report.behavior_profile.is_legacy() {
            17
        } else {
            18
        }))?;
        // Preserve historical canonical bytes without constructing an intermediate Value tree.
        if !report.behavior_profile.is_legacy() {
            map.serialize_entry("behavior_profile", &report.behavior_profile)?;
        }
        map.serialize_entry("candidate", &report.candidate)?;
        map.serialize_entry("capture", &report.capture)?;
        map.serialize_entry("checked_finished_ms", &report.checked_finished_ms)?;
        map.serialize_entry("checked_started_ms", &report.checked_started_ms)?;
        map.serialize_entry("checker_build", &report.checker_build)?;
        map.serialize_entry("contract", &report.contract)?;
        map.serialize_entry("destination", &report.destination)?;
        map.serialize_entry("evaluation_encoding", "finding_dictionary_v1")?;
        map.serialize_entry("finding_results", &self.finding_results)?;
        map.serialize_entry("findings", &self.findings)?;
        map.serialize_entry("format_version", &report.format_version)?;
        map.serialize_entry("limitations", &report.limitations)?;
        map.serialize_entry("source_origin", &report.source_origin)?;
        map.serialize_entry("state_after", &report.state_after)?;
        map.serialize_entry("state_before", &report.state_before)?;
        map.serialize_entry("verdict", &report.verdict)?;
        map.end()
    }
}

impl EvaluatedCandidate {
    /// Persist repeated finding payloads once while keeping the public JSON output expanded.
    pub fn persist(&self, store: &ObjectStore) -> Result<Digest> {
        let mut results = Vec::new();
        let mut result_indices = BTreeMap::new();
        let mut findings = Vec::with_capacity(self.findings.len());
        for finding in &self.findings {
            let result = BorrowedFindingResult {
                status: finding.status,
                detail: &finding.detail,
                evidence: &finding.evidence,
            };
            let result = *result_indices.entry(result).or_insert_with(|| {
                let index = results.len();
                results.push(result);
                index
            });
            findings.push(BorrowedNormalizedFinding {
                obligation: &finding.obligation,
                result,
            });
        }
        Ok(store.put_json(&PersistedEvaluation {
            report: self,
            finding_results: results,
            findings,
        })?)
    }
}

impl Serialize for EvaluatedCandidate {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(15))?;
        map.serialize_entry("format_version", &self.format_version)?;
        map.serialize_entry("capture", &self.capture)?;
        map.serialize_entry("contract", &self.contract)?;
        map.serialize_entry("candidate", &self.candidate)?;
        if !self.behavior_profile.is_legacy() {
            map.serialize_entry("behavior_profile", &self.behavior_profile)?;
        }
        map.serialize_entry("destination", &self.destination)?;
        map.serialize_entry("source_origin", &self.source_origin)?;
        map.serialize_entry("checked_started_ms", &self.checked_started_ms)?;
        map.serialize_entry("checked_finished_ms", &self.checked_finished_ms)?;
        map.serialize_entry("state_before", &self.state_before)?;
        map.serialize_entry("state_after", &self.state_after)?;
        map.serialize_entry("verdict", &self.verdict)?;
        map.serialize_entry("findings", &self.findings)?;
        map.serialize_entry("limitations", &self.limitations)?;
        map.serialize_entry("checker_build", &self.checker_build)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for EvaluatedCandidate {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut header_value = serde_json::Value::deserialize(deserializer)?;
        let encoding = header_value
            .as_object_mut()
            .ok_or_else(|| serde::de::Error::custom("evaluation must be an object"))?
            .remove("evaluation_encoding");
        let result_dictionary = header_value
            .as_object_mut()
            .expect("object checked above")
            .remove("finding_results");
        let findings_value = header_value
            .as_object_mut()
            .expect("object checked above")
            .remove("findings")
            .ok_or_else(|| serde::de::Error::custom("missing findings"))?;
        let header: EvaluationHeader =
            serde_json::from_value(header_value).map_err(serde::de::Error::custom)?;
        let findings = match encoding {
            None => {
                if result_dictionary.is_some()
                    || findings_value.as_array().is_none_or(|items| {
                        items.iter().any(|item| {
                            item.get("result").is_some() || item.get("evidence").is_none()
                        })
                    })
                {
                    return Err(serde::de::Error::custom(
                        "legacy findings cannot contain normalized entries",
                    ));
                }
                serde_json::from_value(findings_value).map_err(serde::de::Error::custom)?
            }
            Some(serde_json::Value::String(encoding)) if encoding == "finding_dictionary_v1" => {
                let results: Vec<FindingResult> =
                    serde_json::from_value(result_dictionary.ok_or_else(|| {
                        serde::de::Error::custom("missing finding result dictionary")
                    })?)
                    .map_err(serde::de::Error::custom)?;
                let entries: Vec<NormalizedFinding> =
                    serde_json::from_value(findings_value).map_err(serde::de::Error::custom)?;
                let mut used = vec![false; results.len()];
                let mut unique = BTreeSet::new();
                if results.iter().any(|item| !unique.insert(item)) {
                    return Err(serde::de::Error::custom(
                        "finding result dictionary contains duplicate entries",
                    ));
                }
                let findings = entries
                    .into_iter()
                    .map(|entry| {
                        let result = results.get(entry.result).ok_or_else(|| {
                            serde::de::Error::custom("finding result index out of range")
                        })?;
                        used[entry.result] = true;
                        Ok(Finding {
                            obligation: entry.obligation,
                            status: result.status,
                            detail: result.detail.clone(),
                            evidence: result.evidence.clone(),
                        })
                    })
                    .collect::<std::result::Result<Vec<_>, D::Error>>()?;
                if used.iter().any(|used| !used) {
                    return Err(serde::de::Error::custom(
                        "finding result dictionary contains unused entries",
                    ));
                }
                findings
            }
            _ => {
                return Err(serde::de::Error::custom("unsupported evaluation encoding"));
            }
        };
        Ok(Self {
            format_version: header.format_version,
            capture: header.capture,
            contract: header.contract,
            candidate: header.candidate,
            behavior_profile: header.behavior_profile,
            destination: header.destination,
            source_origin: header.source_origin,
            checked_started_ms: header.checked_started_ms,
            checked_finished_ms: header.checked_finished_ms,
            state_before: header.state_before,
            state_after: header.state_after,
            verdict: header.verdict,
            findings,
            limitations: header.limitations,
            checker_build: header.checker_build,
        })
    }
}

impl EvaluatedCandidate {
    pub fn verdict(&self) -> Verdict {
        self.verdict
    }
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }
    pub fn limitations(&self) -> &[String] {
        &self.limitations
    }
}

pub struct EvaluateRequest<'a> {
    pub store: &'a ObjectStore,
    pub capture: &'a Digest,
    pub contract: &'a BehaviorContract,
    pub candidate: &'a CandidateManifest,
    pub connection: &'a GristReadConnection,
    pub source_traces: &'a [SourceTraceEvidence],
    pub destination_probe: Option<&'a DisposableDestinationSession>,
}

/// Freeze a complete first-route inventory by interpreting retained raw source bodies.
pub fn freeze(store: &ObjectStore, capture: &Digest) -> Result<BehaviorContract> {
    let source = source::SourceData::read(store, capture)?;
    Ok(freeze_source(capture, &source))
}

/// Freeze the complete inventory with explicitly declared, bounded edit inputs.
pub fn freeze_with_inputs(
    store: &ObjectStore,
    capture: &Digest,
    inputs: &ContractInputs,
) -> Result<BehaviorContract> {
    freeze_with_profile(store, capture, inputs, BehaviorProfile::LegacyV0)
}

/// Freeze every obligation under one explicitly declared supported-behavior profile.
pub fn freeze_with_profile(
    store: &ObjectStore,
    capture: &Digest,
    inputs: &ContractInputs,
    profile: BehaviorProfile,
) -> Result<BehaviorContract> {
    inputs.validate()?;
    let source = source::SourceData::read_with_profile(store, capture, profile)?;
    freeze_source_with_profile(capture, &source, inputs, profile)
}

#[cfg(test)]
fn freeze_source_with_inputs(
    capture: &Digest,
    source: &source::SourceData,
    inputs: &ContractInputs,
) -> Result<BehaviorContract> {
    freeze_source_with_profile(capture, source, inputs, BehaviorProfile::LegacyV0)
}

fn freeze_source_with_profile(
    capture: &Digest,
    source: &source::SourceData,
    inputs: &ContractInputs,
    profile: BehaviorProfile,
) -> Result<BehaviorContract> {
    inputs.validate()?;
    let mut contract = freeze_source_profile(capture, source, profile);
    contract.inputs = inputs.clone();
    if let Some(value) = &inputs.reference_rename {
        for obligation in &mut contract.obligations {
            if obligation.id.starts_with("rename:")
                && let Scenario::EditTrace { steps } = &mut obligation.scenario
                && let Some(TraceStep::Edit {
                    edit:
                        Edit::SetField {
                            value: edit_value, ..
                        },
                }) = steps.first_mut()
            {
                *edit_value = json!(value);
            }
        }
    }
    Ok(contract)
}

fn freeze_source(capture: &Digest, source: &source::SourceData) -> BehaviorContract {
    freeze_source_profile(capture, source, BehaviorProfile::LegacyV0)
}

fn freeze_source_profile(
    capture: &Digest,
    source: &source::SourceData,
    profile: BehaviorProfile,
) -> BehaviorContract {
    let mut obligations = vec![
        capability("destination:owner_only", "owner_only", None, None, true),
        capability(
            "destination:consistent_state",
            "consistent_destination_state",
            None,
            None,
            true,
        ),
        capability("capture:scope", "captured_scope_complete", None, None, true),
        capability(
            "source:sharing",
            "source_sharing_equivalence",
            None,
            None,
            false,
        ),
    ];
    let mut inventory = Vec::new();
    let transformed: Vec<_> = source
        .manifest
        .observations
        .iter()
        .filter(|receipt| !receipt.transformations.is_empty())
        .map(|receipt| receipt.id.clone())
        .collect();
    if !transformed.is_empty() {
        obligations.push(capability(
            "source:native_channel_byte_equality",
            "native_channel_byte_equality",
            None,
            None,
            false,
        ));
        inventory.push(FeatureInventoryItem {
            data_source: String::new(),
            property: None,
            feature: "transformed_observations".into(),
            observations: transformed,
        });
    }
    for (table_id, table) in &source.tables {
        obligations.push(capability(
            &format!("identity:{table_id}"),
            "identity_coverage",
            Some(table_id),
            None,
            true,
        ));
        for property in table.properties.values() {
            inventory.push(FeatureInventoryItem {
                data_source: table_id.clone(),
                property: Some(property.id.clone()),
                feature: property.kind.clone(),
                observations: table.schema_receipts.clone(),
            });
            if let Some(observations) = table.multi_target_relations.get(&property.id) {
                inventory.push(FeatureInventoryItem {
                    data_source: table_id.clone(),
                    property: Some(property.id.clone()),
                    feature: "multi_target_relation".into(),
                    observations: observations.iter().cloned().collect(),
                });
            }
            if !source::supported_kind(&property.kind) {
                obligations.push(capability(
                    &format!("feature:{table_id}:{}", property.id),
                    &format!("unsupported:{}", property.kind),
                    Some(table_id),
                    Some(&property.id),
                    false,
                ));
            }
        }
        for (record_id, record) in &table.records {
            let record_ref = RecordRef {
                data_source: table_id.clone(),
                id: record_id.clone(),
            };
            obligations.push(Obligation {
                id: format!("record:{table_id}:{record_id}"),
                required: true,
                evidence: EvidenceRequirement::CapturedReads,
                scenario: Scenario::Snapshot {
                    query: Query::RecordExists {
                        record: record_ref.clone(),
                    },
                },
            });
            for property in table.properties.values() {
                let query = if property.kind == "relation" {
                    Query::Reference {
                        record: record_ref.clone(),
                        property: property.id.clone(),
                    }
                } else {
                    Query::Field {
                        record: record_ref.clone(),
                        property: property.id.clone(),
                    }
                };
                obligations.push(Obligation {
                    id: format!("snapshot:{table_id}:{record_id}:{}", property.id),
                    required: profile.is_legacy() || source::supported_kind(&property.kind),
                    scenario: Scenario::Snapshot {
                        query: query.clone(),
                    },
                    evidence: EvidenceRequirement::CapturedReads,
                });
                if property.kind == "formula" {
                    let operand = property
                        .expression
                        .as_deref()
                        .and_then(source::doubled_property)
                        .and_then(|name| table.properties.values().find(|p| p.name == name));
                    if let Some(operand) = operand {
                        obligations.push(capability(
                            &format!("formula:{table_id}:{record_id}:{}", property.id),
                            "native_numeric_formula",
                            Some(table_id),
                            Some(&property.id),
                            true,
                        ));
                        let mut steps = Vec::new();
                        for value in [7i64, -7, 0, i32::MIN as i64, i32::MAX as i64] {
                            steps.push(TraceStep::Edit {
                                edit: Edit::SetField {
                                    record: record_ref.clone(),
                                    property: operand.id.clone(),
                                    value: json!(value),
                                },
                            });
                            steps.push(TraceStep::Query {
                                query: query.clone(),
                            });
                        }
                        obligations.push(Obligation {
                            id: format!("edits:{table_id}:{record_id}:{}", property.id),
                            required: true,
                            scenario: Scenario::EditTrace { steps },
                            evidence: EvidenceRequirement::NativeTrace,
                        });
                    } else {
                        obligations.push(capability(
                            &format!("formula:{table_id}:{record_id}:{}", property.id),
                            "unsupported_formula",
                            Some(table_id),
                            Some(&property.id),
                            true,
                        ));
                        let mut steps = Vec::new();
                        for input in table.properties.values() {
                            let Some(source::SourceValue::Scalar(current)) = record
                                .fields
                                .get(&input.id)
                                .and_then(|field| field.value.as_ref())
                            else {
                                continue;
                            };
                            let value = match input.kind.as_str() {
                                "number" => {
                                    json!(if source::same_scalar(current, &json!(7)) {
                                        -7
                                    } else {
                                        7
                                    })
                                }
                                "checkbox" => match current.as_bool() {
                                    Some(value) => json!(!value),
                                    None => continue,
                                },
                                "title" | "rich_text" => {
                                    json!(if current.as_str()
                                        == Some("Uncede unsupported formula edit probe")
                                    {
                                        "Uncede alternate unsupported formula edit probe"
                                    } else {
                                        "Uncede unsupported formula edit probe"
                                    })
                                }
                                _ => continue,
                            };
                            steps.push(TraceStep::Edit {
                                edit: Edit::SetField {
                                    record: record_ref.clone(),
                                    property: input.id.clone(),
                                    value,
                                },
                            });
                            steps.push(TraceStep::Query {
                                query: query.clone(),
                            });
                        }
                        let scenario = if steps.is_empty() {
                            Scenario::Capability {
                                feature: "unsupported_formula_edit_sequence".into(),
                                data_source: Some(table_id.clone()),
                                property: Some(property.id.clone()),
                            }
                        } else {
                            Scenario::EditTrace { steps }
                        };
                        obligations.push(Obligation {
                            id: format!("edits:{table_id}:{record_id}:{}", property.id),
                            required: true,
                            evidence: EvidenceRequirement::NativeTrace,
                            scenario,
                        });
                    }
                }
                if profile == BehaviorProfile::RefListV1 && property.kind == "relation" {
                    obligations.extend(references::obligations(
                        &record_ref,
                        property,
                        record.fields.get(&property.id),
                        source,
                    ));
                }
                if profile.is_legacy()
                    && let Some(source::SourceValue::References(targets)) = record
                        .fields
                        .get(&property.id)
                        .and_then(|f| f.value.as_ref())
                    && targets.len() == 1
                {
                    let target = &targets[0];
                    if let Some(target_table) = source.tables.get(&target.data_source) {
                        if let Some(title) =
                            target_table.properties.values().find(|p| p.kind == "title")
                        {
                            obligations.push(Obligation {
                                id: format!("rename:{table_id}:{record_id}:{}", property.id),
                                required: true,
                                evidence: EvidenceRequirement::NativeTrace,
                                scenario: Scenario::EditTrace {
                                    steps: vec![
                                        TraceStep::Edit {
                                            edit: Edit::SetField {
                                                record: target.clone(),
                                                property: title.id.clone(),
                                                value: json!("Uncede reference rename probe"),
                                            },
                                        },
                                        TraceStep::Query {
                                            query: query.clone(),
                                        },
                                    ],
                                },
                            });
                        }
                        if let Some(other) =
                            target_table.records.keys().find(|id| **id != target.id)
                        {
                            obligations.push(Obligation {
                                id: format!("reassign:{table_id}:{record_id}:{}", property.id),
                                required: true,
                                evidence: EvidenceRequirement::NativeTrace,
                                scenario: Scenario::EditTrace {
                                    steps: vec![
                                        TraceStep::Edit {
                                            edit: Edit::SetReference {
                                                record: record_ref.clone(),
                                                property: property.id.clone(),
                                                target: Some(RecordRef {
                                                    data_source: target.data_source.clone(),
                                                    id: other.clone(),
                                                }),
                                            },
                                        },
                                        TraceStep::Query { query },
                                    ],
                                },
                            });
                        }
                    }
                }
            }
        }
    }
    for (index, gap) in source.gaps.iter().enumerate() {
        inventory.push(FeatureInventoryItem {
            data_source: String::new(),
            property: None,
            feature: format!("observation_gap:{gap}"),
            observations: vec![],
        });
        obligations.push(capability(
            &format!("gap:{index}"),
            "observation_gap",
            None,
            None,
            true,
        ));
    }
    BehaviorContract {
        format_version: FORMAT_VERSION,
        capture: capture.clone(),
        behavior_profile: profile,
        obligations,
        inventory,
        inputs: ContractInputs::default(),
    }
}

fn capability(
    id: &str,
    feature: &str,
    table: Option<&str>,
    property: Option<&str>,
    required: bool,
) -> Obligation {
    Obligation {
        id: id.into(),
        required,
        evidence: EvidenceRequirement::CapturedReads,
        scenario: Scenario::Capability {
            feature: feature.into(),
            data_source: table.map(str::to_owned),
            property: property.map(str::to_owned),
        },
    }
}

fn obligation_ids(contract: &BehaviorContract) -> Result<BTreeSet<&str>> {
    let ids: BTreeSet<_> = contract.obligations.iter().map(|o| o.id.as_str()).collect();
    ensure!(
        ids.len() == contract.obligations.len(),
        "duplicate obligation IDs"
    );
    Ok(ids)
}

/// Validate exact finding coverage, including optional obligations.
/// This checks identifiers only. It does not admit evidence or issue a verdict.
pub fn validate_finding_inventory<'a>(
    contract: &BehaviorContract,
    finding_ids: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let expected = obligation_ids(contract)?;
    let mut seen = BTreeSet::new();
    for id in finding_ids {
        ensure!(expected.contains(id), "unknown finding obligation: {id}");
        ensure!(seen.insert(id), "duplicate finding obligation: {id}");
    }
    for id in expected {
        ensure!(seen.contains(id), "missing finding for obligation: {id}");
    }
    Ok(())
}

/// Compares a deterministic serialization stream against one retained byte
/// buffer, without allocating a second full copy of the encoded value.
struct ByteEqualityWriter<'a> {
    expected: &'a [u8],
    position: usize,
    mismatch: bool,
}

impl<'a> ByteEqualityWriter<'a> {
    fn new(expected: &'a [u8]) -> Self {
        Self {
            expected,
            position: 0,
            mismatch: false,
        }
    }

    fn is_equal(&self) -> bool {
        !self.mismatch && self.position == self.expected.len()
    }
}

impl std::io::Write for ByteEqualityWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if !self.mismatch {
            let end = self.position.saturating_add(bytes.len());
            if self.expected.get(self.position..end) == Some(bytes) {
                self.position = end;
            } else {
                self.mismatch = true;
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Check original evidence and native destination reads. This never invokes migration.
pub fn evaluate(request: EvaluateRequest<'_>) -> Result<EvaluatedCandidate> {
    let started = now_ms();
    obligation_ids(request.contract)?;
    let profile = request.contract.behavior_profile;
    let source = source::SourceData::read_with_profile(request.store, request.capture, profile)?;
    let contract_digest = {
        let frozen = freeze_source_with_profile(
            request.capture,
            &source,
            &request.contract.inputs,
            profile,
        )?;
        // Compare exact serialized bytes without retaining a second contract buffer.
        let contract_bytes = serde_json::to_vec(request.contract)?;
        let mut comparison = ByteEqualityWriter::new(&contract_bytes);
        serde_json::to_writer(&mut comparison, &frozen)?;
        ensure!(
            comparison.is_equal(),
            "contract differs from the complete independently frozen obligation inventory"
        );
        // Release the frozen inventory before observing the destination.
        drop(frozen);
        Digest::of(&contract_bytes)
    };
    ensure!(
        request.candidate.format_version == FORMAT_VERSION
            && request.candidate.capture == *request.capture
            && request.candidate.contract == contract_digest,
        "candidate dependencies do not match capture and frozen contract"
    );
    request
        .connection
        .validate_destination(&request.candidate.destination)?;
    let observation =
        request
            .connection
            .observe_with_profile(request.store, request.candidate, profile)?;
    let correspondence =
        Correspondence::validate_with_profile(&source, request.candidate, &observation, profile);
    let destination_observation = request.store.put_json(&DestinationObservation {
        format_version: FORMAT_VERSION,
        kind: "destination_observation",
        receipts: observation.receipts.clone(),
    })?;
    let mut findings = Vec::new();
    for obligation in &request.contract.obligations {
        let (status, detail, extra_evidence) = match &obligation.scenario {
            Scenario::Snapshot { query } => {
                let (status, detail) =
                    compare_snapshot(query, &source, &observation, &correspondence);
                (status, detail, vec![])
            }
            Scenario::Capability {
                feature,
                data_source,
                property,
            } => {
                let (status, detail) = check_capability(
                    feature,
                    data_source.as_deref(),
                    property.as_deref(),
                    &source,
                    &observation,
                    &correspondence,
                );
                let evidence = if feature == "native_channel_byte_equality" {
                    vec![request.capture.clone()]
                } else {
                    vec![]
                };
                (status, detail, evidence)
            }
            Scenario::EditTrace { steps } => check_trace(
                obligation,
                steps,
                &source,
                &observation,
                &correspondence,
                &request,
            ),
        };
        let mut evidence = vec![destination_observation.clone()];
        evidence.extend(extra_evidence);
        findings.push(Finding {
            obligation: obligation.id.clone(),
            status,
            detail,
            evidence,
        });
    }
    validate_finding_inventory(
        request.contract,
        findings.iter().map(|finding| finding.obligation.as_str()),
    )?;
    let verdict = if request
        .contract
        .obligations
        .iter()
        .zip(&findings)
        .all(|(o, f)| !o.required || f.status == FindingStatus::Matched)
    {
        Verdict::Checked
    } else {
        Verdict::Partial
    };
    let mut limitations = source.manifest.assumptions.clone();
    limitations.extend(
        source
            .manifest
            .limits
            .iter()
            .map(|l| format!("{}: {}", l.code, l.detail)),
    );
    limitations.push("Findings apply only to the selected scope, captured observations, and evaluated destination interval. Product administrators remain trusted.".into());
    limitations.push("Capture collectors and native trace provenance/admission remain trusted. Artifact hashes and origin tags do not authenticate vendor responses.".into());
    if source.manifest.origin != EvidenceOrigin::Native {
        limitations.push("Source observations are not native. Synthetic/imported evidence cannot establish executed native source behavior.".into());
    }
    let executable = std::fs::read(std::env::current_exe()?)
        .context("checker executable cannot be identified")?;
    Ok(EvaluatedCandidate {
        format_version: FORMAT_VERSION,
        capture: request.capture.clone(),
        contract: contract_digest,
        candidate: Digest::of(&serde_json::to_vec(request.candidate)?),
        behavior_profile: profile,
        destination: request.candidate.destination.clone(),
        source_origin: source.manifest.origin,
        checked_started_ms: started,
        checked_finished_ms: now_ms(),
        state_before: observation.state_before,
        state_after: observation.state_after,
        verdict,
        findings,
        limitations,
        checker_build: format!(
            "uncede-check/{} executable-sha256:{}",
            env!("CARGO_PKG_VERSION"),
            Digest::of(&executable)
        ),
    })
}

struct Correspondence<'a> {
    profile: BehaviorProfile,
    tables: BTreeMap<String, &'a TableMapping>,
    rows: BTreeMap<String, BTreeMap<String, i64>>,
    properties: BTreeMap<String, BTreeMap<String, &'a PropertyMapping>>,
    errors: BTreeMap<String, String>,
    gaps: BTreeMap<String, String>,
    identity_valid: bool,
    identity_results: BTreeMap<String, OnceLock<(FindingStatus, String)>>,
}

impl<'a> Correspondence<'a> {
    #[cfg(test)]
    fn validate(
        source: &source::SourceData,
        candidate: &'a CandidateManifest,
        destination: &grist::ObservedDestination,
    ) -> Self {
        Self::validate_with_profile(source, candidate, destination, BehaviorProfile::LegacyV0)
    }

    fn validate_with_profile(
        source: &source::SourceData,
        candidate: &'a CandidateManifest,
        destination: &grist::ObservedDestination,
        profile: BehaviorProfile,
    ) -> Self {
        let mut result = Self {
            profile,
            tables: BTreeMap::new(),
            rows: BTreeMap::new(),
            properties: BTreeMap::new(),
            errors: BTreeMap::new(),
            gaps: BTreeMap::new(),
            identity_valid: false,
            identity_results: source
                .tables
                .keys()
                .map(|table| (table.clone(), OnceLock::new()))
                .collect(),
        };
        let mut destination_tables = BTreeSet::new();
        for mapping in &candidate.tables {
            result.rows.insert(
                mapping.source_data_source.clone(),
                mapping
                    .rows
                    .iter()
                    .map(|r| (r.source_record.clone(), r.destination_row))
                    .collect(),
            );
            result.properties.insert(
                mapping.source_data_source.clone(),
                mapping
                    .properties
                    .iter()
                    .map(|p| (p.source_property.clone(), p))
                    .collect(),
            );
            if result
                .tables
                .insert(mapping.source_data_source.clone(), mapping)
                .is_some()
                || !destination_tables.insert(&mapping.destination_table)
            {
                result.errors.insert(
                    mapping.source_data_source.clone(),
                    "duplicate source or destination table mapping".into(),
                );
            }
        }
        let unknown_sources: Vec<_> = result
            .tables
            .keys()
            .filter(|key| !source.tables.contains_key(*key))
            .cloned()
            .collect();
        if !unknown_sources.is_empty() {
            for key in source.tables.keys() {
                result.errors.insert(
                    key.clone(),
                    format!(
                        "candidate maps unknown source tables: {}",
                        unknown_sources.join(", ")
                    ),
                );
            }
        }
        for (table_id, table) in &source.tables {
            let Some(mapping) = result.tables.get(table_id) else {
                result.errors.insert(
                    table_id.clone(),
                    "source table has no correspondence".into(),
                );
                continue;
            };
            if let Some(reason) = destination.unavailable.get(&mapping.destination_table) {
                result.gaps.insert(table_id.clone(), reason.clone());
                continue;
            }
            let Some(actual) = destination.tables.get(&mapping.destination_table) else {
                result.errors.insert(
                    table_id.clone(),
                    "actual destination table is unreadable or absent".into(),
                );
                continue;
            };
            let source_rows: BTreeSet<_> = table.records.keys().cloned().collect();
            let mapped_sources: BTreeSet<_> = mapping
                .rows
                .iter()
                .map(|r| r.source_record.clone())
                .collect();
            let mapped_rows: BTreeSet<_> = mapping.rows.iter().map(|r| r.destination_row).collect();
            let actual_rows: BTreeSet<_> = actual.rows.keys().copied().collect();
            if mapped_sources.len() != mapping.rows.len()
                || mapped_rows.len() != mapping.rows.len()
                || mapped_sources != source_rows
                || mapped_rows != actual_rows
                || mapped_rows.iter().any(|r| *r <= 0)
            {
                result.errors.insert(
                    table_id.clone(),
                    "identity map is not a bijection covering the captured and actual rows".into(),
                );
            }
            let properties: BTreeSet<_> = mapping
                .properties
                .iter()
                .map(|p| p.source_property.as_str())
                .collect();
            let columns: BTreeSet<_> = mapping
                .properties
                .iter()
                .map(|p| p.destination_column.as_str())
                .collect();
            if properties.len() != mapping.properties.len()
                || columns.len() != mapping.properties.len()
                || properties != table.properties.keys().map(String::as_str).collect()
            {
                result.errors.insert(
                    table_id.clone(),
                    "property correspondence is duplicate or incomplete".into(),
                );
            }
            if profile == BehaviorProfile::RefListV1 {
                let identity_column = actual.columns.get("UncedeSourceId");
                let valid_column = identity_column.is_some_and(|column| {
                    column.kind == "Text" && !column.is_formula && column.formula.trim().is_empty()
                });
                let reserved_mapping = mapping
                    .properties
                    .iter()
                    .any(|property| property.destination_column == "UncedeSourceId");
                let valid_values = mapping.rows.iter().all(|row| {
                    actual
                        .rows
                        .get(&row.destination_row)
                        .and_then(|fields| fields.get("UncedeSourceId"))
                        .and_then(serde_json::Value::as_str)
                        == Some(row.source_record.as_str())
                });
                if !valid_column || reserved_mapping || !valid_values {
                    result.errors.entry(table_id.clone()).or_insert_with(||
                        "v1 native source identity column metadata or values disagree with the mapped captured identities".into());
                }
            }
        }
        result.identity_valid = source.tables.keys().all(|table_id| {
            check_capability(
                "identity_coverage",
                Some(table_id),
                None,
                source,
                destination,
                &result,
            )
            .0 == FindingStatus::Matched
        });
        result
    }

    fn cell(
        &self,
        record: &RecordRef,
        property: &str,
    ) -> Result<(&TableMapping, i64, &PropertyMapping)> {
        self.cell_at(&record.data_source, &record.id, property)
    }

    fn cell_at(
        &self,
        table_id: &str,
        record_id: &str,
        property: &str,
    ) -> Result<(&TableMapping, i64, &PropertyMapping)> {
        if let Some(error) = self.errors.get(table_id) {
            bail!("{error}");
        }
        let table = self
            .tables
            .get(table_id)
            .context("source table has no destination correspondence")?;
        let row = self
            .rows
            .get(table_id)
            .and_then(|rows| rows.get(record_id))
            .copied()
            .context("source record has no unique destination row")?;
        let property = self
            .properties
            .get(table_id)
            .and_then(|p| p.get(property))
            .context("property has no destination column")?;
        Ok((table, row, property))
    }

    fn row_id(&self, record: &RecordRef) -> Option<i64> {
        self.rows.get(&record.data_source)?.get(&record.id).copied()
    }
}

fn matched(detail: impl Into<String>) -> (FindingStatus, String) {
    (FindingStatus::Matched, detail.into())
}
fn changed(detail: impl Into<String>) -> (FindingStatus, String) {
    (FindingStatus::Changed, detail.into())
}
fn unresolved(detail: impl Into<String>) -> (FindingStatus, String) {
    (FindingStatus::Unresolved, detail.into())
}

fn compare_snapshot(
    query: &Query,
    source: &source::SourceData,
    destination: &grist::ObservedDestination,
    map: &Correspondence<'_>,
) -> (FindingStatus, String) {
    let (record, property) = match query {
        Query::RecordExists { record } => {
            if let Some(gap) = map.gaps.get(&record.data_source) {
                return unresolved(gap);
            }
            if let Some(error) = map.errors.get(&record.data_source) {
                return changed(error);
            }
            let exists = map
                .tables
                .get(&record.data_source)
                .and_then(|t| map.row_id(record).map(|row| (t, row)))
                .and_then(|(t, r)| {
                    destination
                        .tables
                        .get(&t.destination_table)
                        .map(|d| d.rows.contains_key(&r))
                })
                .unwrap_or(false);
            return if exists {
                matched("captured record has a distinct actual destination row")
            } else {
                changed("captured record is absent from the actual destination")
            };
        }
        Query::Field { record, property } | Query::Reference { record, property } => {
            (record, property)
        }
    };
    compare_field(
        &record.data_source,
        &record.id,
        property,
        source,
        destination,
        map,
    )
}

fn compare_field(
    table_id: &str,
    record_id: &str,
    property: &str,
    source: &source::SourceData,
    destination: &grist::ObservedDestination,
    map: &Correspondence<'_>,
) -> (FindingStatus, String) {
    if let Some(gap) = map.gaps.get(table_id) {
        return unresolved(gap);
    }
    let Some(source_table) = source.tables.get(table_id) else {
        return unresolved("source table was not observed");
    };
    if !source_table.gaps.is_empty() {
        return unresolved(source_table.gaps.join("; "));
    }
    let Some(field) = source_table
        .records
        .get(record_id)
        .and_then(|r| r.fields.get(property))
    else {
        return unresolved("source property was not observed; absence and null are not inferred");
    };
    let Some(expected) = &field.value else {
        return unresolved(
            field
                .gap
                .clone()
                .unwrap_or_else(|| "source value is unavailable".into()),
        );
    };
    let (table, row, mapping) = match map.cell_at(table_id, record_id, property) {
        Ok(v) => v,
        Err(error) => return changed(error.to_string()),
    };
    if matches!(
        mapping.disposition,
        Disposition::Archived { .. } | Disposition::Omitted { .. }
    ) {
        return unresolved(
            "property is archived or omitted, so no editable value claim is established",
        );
    }
    let Some(actual_table) = destination.tables.get(&table.destination_table) else {
        return unresolved("destination table read unavailable");
    };
    let Some(actual) = actual_table
        .rows
        .get(&row)
        .and_then(|fields| fields.get(&mapping.destination_column))
    else {
        return changed("actual destination cell is absent");
    };
    match expected {
        source::SourceValue::Scalar(expected) => {
            if source::same_scalar(expected, actual) {
                matched(
                    "actual typed destination value agrees with the captured source observation",
                )
            } else {
                changed(format!(
                    "typed destination value differs: observed {actual}, captured {expected}"
                ))
            }
        }
        source::SourceValue::References(targets) => {
            let Some(column) = actual_table.columns.get(&mapping.destination_column) else {
                return changed("reference column metadata is absent");
            };
            if map.profile == BehaviorProfile::RefListV1 {
                if column.is_formula {
                    return changed("reference membership is stored in a formula column");
                }
                return references::compare(
                    source_table
                        .properties
                        .get(property)
                        .and_then(|p| p.target.as_deref()),
                    targets,
                    actual,
                    &column.kind,
                    source,
                    map,
                );
            }
            if targets.len() > 1 {
                return unresolved(
                    "multi-target relations are outside the initial reference family",
                );
            }
            let expected_row = targets.first().and_then(|target| {
                map.tables
                    .get(&target.data_source)
                    .and_then(|t| map.row_id(target).map(|row| (t, row)))
            });
            let expected_column_type = targets
                .first()
                .and_then(|target| map.tables.get(&target.data_source))
                .map(|t| format!("Ref:{}", t.destination_table));
            if let Some(kind) = expected_column_type {
                if column.kind != kind {
                    return changed(
                        "actual destination column is not a reference to the mapped target table",
                    );
                }
            } else if !column.kind.starts_with("Ref:") {
                return changed(
                    "an empty source relation was reconstructed as a non-reference value",
                );
            }
            if targets.is_empty() {
                return if actual.is_null() || actual.as_i64() == Some(0) {
                    matched("observed empty relation remains an empty native reference")
                } else {
                    changed("observed empty relation gained a target")
                };
            }
            let Some((target_table, expected_row)) = expected_row else {
                return unresolved(
                    "referenced source identity has no validated target correspondence",
                );
            };
            if map.errors.contains_key(&target_table.source_data_source) {
                return changed("referenced table has an invalid identity correspondence");
            }
            if actual.as_i64() == Some(expected_row) {
                matched("actual native reference points to the separately validated target row")
            } else {
                changed("native reference points to a different record identity")
            }
        }
    }
}

fn check_identity_coverage(
    table_id: &str,
    source: &source::SourceData,
    destination: &grist::ObservedDestination,
    map: &Correspondence<'_>,
) -> (FindingStatus, String) {
    if let Some(gap) = map.gaps.get(table_id) {
        return unresolved(gap);
    }
    if let Some(error) = map.errors.get(table_id) {
        return changed(error);
    }
    let Some(table) = source.tables.get(table_id) else {
        return unresolved("source table unavailable");
    };
    if !table.gaps.is_empty() || !table.enumeration_complete {
        return unresolved("captured source inventory is incomplete");
    }
    for record_id in table.records.keys() {
        for property in table.properties.keys() {
            if map.profile == BehaviorProfile::RefListV1
                && !source::supported_kind(&table.properties[property].kind)
            {
                continue;
            }
            let result = compare_field(table_id, record_id, property, source, destination, map);
            if result.0 == FindingStatus::Changed {
                return changed(format!(
                    "identity correspondence disagrees with actual values: {}",
                    result.1
                ));
            }
            if result.0 == FindingStatus::Unresolved {
                return unresolved(format!(
                    "identity correspondence cannot be fully validated: {}",
                    result.1
                ));
            }
        }
    }
    matched(
        "bijection, row coverage, typed values and relation edges independently validate the proposed correspondence",
    )
}

fn check_capability(
    feature: &str,
    data_source: Option<&str>,
    property: Option<&str>,
    source: &source::SourceData,
    destination: &grist::ObservedDestination,
    map: &Correspondence<'_>,
) -> (FindingStatus, String) {
    match feature {
        "owner_only" => match &destination.owner_only {
            Ok(()) => matched(
                "effective access is restricted to the current owner at both observations; deployment administrators remain trusted",
            ),
            Err(error) => unresolved(error),
        },
        "consistent_destination_state" => {
            if destination.consistent() {
                matched(
                    "native document state and separately observed effective access remained stable across the bounded read interval",
                )
            } else {
                unresolved(
                    "destination state or access changed, or the required native state binding was unavailable",
                )
            }
        }
        "captured_scope_complete" => {
            if source.gaps.is_empty()
                && source
                    .tables
                    .values()
                    .all(|t| t.gaps.is_empty() && t.enumeration_complete)
            {
                matched(
                    "selected-source enumeration and access receipts meet the bounded capture requirements; no atomic snapshot is implied",
                )
            } else {
                unresolved(source.all_gaps().join("; "))
            }
        }
        "identity_coverage" => {
            let table_id = data_source.unwrap_or_default();
            // The cache belongs only to this independently observed immutable correspondence.
            if let Some(result) = map.identity_results.get(table_id) {
                result
                    .get_or_init(|| check_identity_coverage(table_id, source, destination, map))
                    .clone()
            } else {
                check_identity_coverage(table_id, source, destination, map)
            }
        }
        "native_numeric_formula" => {
            let Some(table_id) = data_source else {
                return unresolved("formula source table unavailable");
            };
            let Some(property_id) = property else {
                return unresolved("formula property unavailable");
            };
            let Some(table) = map.tables.get(table_id) else {
                return changed("formula table has no destination correspondence");
            };
            let Some(mapping) = table
                .properties
                .iter()
                .find(|p| p.source_property == property_id)
            else {
                return changed("formula property has no destination correspondence");
            };
            let Some(column) = destination
                .tables
                .get(&table.destination_table)
                .and_then(|t| t.columns.get(&mapping.destination_column))
            else {
                return unresolved("formula metadata could not be read");
            };
            if !column.is_formula || column.formula.trim().is_empty() {
                return changed(
                    "captured formula was materialized; actual destination metadata has no executable formula",
                );
            }
            if column.kind != "Numeric" {
                return unresolved(
                    "the declared signed-32-bit doubling fragment requires independently established Numeric output; narrower or unknown result types cannot inherit that evidence",
                );
            }
            matched(
                "actual destination has a native Numeric formula; this metadata finding does not establish edit equivalence",
            )
        }
        "source_sharing_equivalence" => {
            unresolved("reconstruction of source sharing and inherited permissions is outside v0")
        }
        "native_channel_byte_equality" => unresolved(format!(
            "{} retained source observations declare transformations. Their hashes identify retained transformed bytes only; original native-channel byte equality is not established. Typed value and behavior findings remain separately scoped to retained evidence",
            source
                .manifest
                .observations
                .iter()
                .filter(|receipt| !receipt.transformations.is_empty())
                .count()
        )),
        "unsupported_formula_edit_sequence" => unresolved(
            "formula edit behavior is outside the independently supported fragment, and no observed editable scalar inputs were available to freeze an edit/query sequence",
        ),
        "observation_gap" => unresolved(source.gaps.join("; ")),
        _ => unresolved(format!("unsupported or unobserved capability: {feature}")),
    }
}

struct NegativeReferenceRenameAdmission {
    candidate: Digest,
    steps: Digest,
}

struct ReferenceRepresentationCounterexample {
    evidence: serde_json::Value,
    rename_admission: Option<NegativeReferenceRenameAdmission>,
}

fn reference_representation_counterexample(
    query: &Query,
    obligation: &Obligation,
    source: &source::SourceData,
    destination: &grist::ObservedDestination,
    map: &Correspondence<'_>,
    request: &EvaluateRequest<'_>,
) -> Option<ReferenceRepresentationCounterexample> {
    let Query::Reference { record, property } = query else {
        return None;
    };
    if !map.profile.is_legacy()
        || !destination.consistent()
        || destination.receipts.is_empty()
        || !map.errors.is_empty()
        || !map.gaps.is_empty()
        || !source.gaps.is_empty()
    {
        return None;
    }
    let (table, row, mapping) = map.cell(record, property).ok()?;
    if !matches!(mapping.disposition, Disposition::Native) {
        return None;
    }
    let actual_table = destination.tables.get(&table.destination_table)?;
    let column = actual_table.columns.get(&mapping.destination_column)?;
    let actual = actual_table
        .rows
        .get(&row)?
        .get(&mapping.destination_column)?;
    if column.kind != "Text"
        || column.is_formula
        || !column.formula.trim().is_empty()
        || !actual.is_string()
    {
        return None;
    }
    let source_table = source.tables.get(&record.data_source)?;
    if !source_table.enumeration_complete || !source_table.gaps.is_empty() {
        return None;
    }
    let schema = source_table.properties.get(property)?;
    let source::SourceValue::References(targets) = source_table
        .records
        .get(&record.id)?
        .fields
        .get(property)?
        .value
        .as_ref()?
    else {
        return None;
    };
    let [target] = targets.as_slice() else {
        return None;
    };
    if schema.kind != "relation"
        || schema.target.as_deref() != Some(target.data_source.as_str())
        || check_capability(
            "identity_coverage",
            Some(&target.data_source),
            None,
            source,
            destination,
            map,
        )
        .0 != FindingStatus::Matched
    {
        return None;
    }
    let target_table = source.tables.get(&target.data_source)?;
    if !target_table.records.contains_key(&target.id) {
        return None;
    }
    let mut record_anchors = 0;
    for record_id in source_table.records.keys() {
        for property_id in source_table.properties.keys().filter(|id| *id != property) {
            if compare_field(
                &record.data_source,
                record_id,
                property_id,
                source,
                destination,
                map,
            )
            .0 != FindingStatus::Matched
            {
                return None;
            }
            if record_id == &record.id {
                record_anchors += 1;
            }
        }
    }
    if record_anchors == 0 {
        return None;
    }
    let target_mapping = map.tables.get(&target.data_source)?;
    let rename_admission = match &obligation.scenario {
        Scenario::EditTrace { steps } => match steps.as_slice() {
            [
                TraceStep::Edit {
                    edit:
                        Edit::SetField {
                            record: edited,
                            property,
                            value,
                        },
                },
                TraceStep::Query { query: after },
            ] if edited == target
                && after == query
                && value.is_string()
                && target_table
                    .properties
                    .get(property)
                    .is_some_and(|p| p.kind == "title") =>
            {
                Some(NegativeReferenceRenameAdmission {
                    candidate: Digest::of(&serde_json::to_vec(request.candidate).ok()?),
                    steps: Digest::of(&serde_json::to_vec(steps).ok()?),
                })
            }
            _ => None,
        },
        _ => None,
    };
    Some(ReferenceRepresentationCounterexample {
        rename_admission,
        evidence: json!({
            "format_version": FORMAT_VERSION,
            "kind": "reference_representation_counterexample",
            "comparison": "retained_source_reference_vs_observed_destination_representation",
            "execution": "no_edit_sequence_executed",
            "capture": request.capture,
            "source_origin": source.manifest.origin,
            "obligation": obligation.id,
            "declared_scenario": obligation.scenario,
            "source_reference": { "record": record, "property": property, "target": target },
            "candidate": request.candidate.destination,
            "destination_cell": {
                "table": table.destination_table,
                "row": row,
                "column": mapping.destination_column,
                "column_type": column.kind,
                "is_formula": column.is_formula,
                "formula": column.formula,
                "value": actual,
                "required_column_type": format!("Ref:{}", target_mapping.destination_table)
            },
            "correspondence_basis": "complete structural bijections, matching other captured fields, and fully validated target-table identities",
            "state_before": destination.state_before,
            "state_after": destination.state_after,
            "receipts": destination.receipts
        }),
    })
}

fn check_trace(
    obligation: &Obligation,
    steps: &[TraceStep],
    source: &source::SourceData,
    destination: &grist::ObservedDestination,
    map: &Correspondence<'_>,
    request: &EvaluateRequest<'_>,
) -> (FindingStatus, String, Vec<Digest>) {
    let mut evidence = Vec::new();
    let outcome = (|| {
        let mut formula_targets = BTreeSet::new();
        let mut formula_gap = None;
        for step in steps {
            let TraceStep::Query { query } = step else {
                continue;
            };
            let (record, property) = match query {
                Query::Field { record, property } | Query::Reference { record, property } => {
                    (record, property)
                }
                Query::RecordExists { .. } => continue,
            };
            if let Some(counterexample) = reference_representation_counterexample(
                query,
                obligation,
                source,
                destination,
                map,
                request,
            ) {
                return match request.store.put_json(&counterexample.evidence) {
                    Ok(receipt) => {
                        evidence.push(receipt);
                        if let (Some(session), Some(admission)) = (
                            request.destination_probe,
                            counterexample.rename_admission.as_ref(),
                        ) {
                            return match session.execute_reference_counterexample(
                                request.store,
                                request.candidate,
                                source,
                                map,
                                steps,
                                admission,
                            ) {
                                Ok(outcome) => {
                                    evidence.push(outcome.receipt);
                                    match outcome.result {
                                        Ok(_) => changed(
                                            "stored Text reference counterexample after an executed disposable rename and native query; the source-bound target was renamed, the task retained stored Text, and restoration was verified",
                                        ),
                                        Err(error) => unresolved(format!(
                                            "negative reference rename could not establish bounded execution and restoration: {error}"
                                        )),
                                    }
                                }
                                Err(error) => unresolved(format!(
                                    "negative reference rename preflight could not establish safe execution: {error}"
                                )),
                            };
                        }
                        changed(
                            "structural reference representation counterexample: a completely observed source reference maps to a stored Text value, not a native reference; no edit sequence executed",
                        )
                    }
                    Err(error) => unresolved(format!(
                        "structural reference evidence could not be retained: {error}"
                    )),
                };
            }
            if !formula_targets.insert((&record.data_source, &record.id, property)) {
                continue;
            }
            if source
                .tables
                .get(&record.data_source)
                .and_then(|t| t.properties.get(property))
                .is_some_and(|p| p.kind == "formula")
            {
                let operand = source.tables.get(&record.data_source).and_then(|t| {
                    t.properties
                        .get(property)
                        .and_then(|p| p.expression.as_deref())
                        .and_then(source::doubled_property)
                        .and_then(|name| t.properties.values().find(|p| p.name == name))
                });
                if operand.is_none()
                    && map
                        .properties
                        .get(&record.data_source)
                        .and_then(|properties| properties.get(property))
                        .is_some_and(|mapping| {
                            matches!(mapping.disposition, Disposition::Materialized { .. })
                        })
                {
                    formula_gap.get_or_insert("formula fragment not independently supported");
                    continue;
                }
                if let Some(operand) = operand {
                    let current = source
                        .tables
                        .get(&record.data_source)
                        .and_then(|t| t.records.get(&record.id))
                        .and_then(|r| r.fields.get(&operand.id))
                        .and_then(|f| f.value.as_ref());
                    if !matches!(current, Some(source::SourceValue::Scalar(v)) if source::int32(v).is_some())
                    {
                        formula_gap.get_or_insert("current formula operand is missing, null, or outside the declared integer domain");
                        continue;
                    }
                }
                let capability = check_capability(
                    "native_numeric_formula",
                    Some(&record.data_source),
                    Some(property),
                    source,
                    destination,
                    map,
                );
                if capability.0 == FindingStatus::Changed {
                    return capability;
                }
                if operand.is_none() {
                    formula_gap.get_or_insert("formula fragment not independently supported");
                    continue;
                }
            }
        }
        if let Some(reason) = formula_gap {
            return unresolved(reason);
        }
        if !destination.consistent() {
            return unresolved(
                "candidate state is not stable enough to bind disposable edit evidence",
            );
        }
        if !map.identity_valid {
            return unresolved(
                "identity correspondence must be fully validated before edit probes",
            );
        }
        let trace = request.source_traces.iter().find(|trace| {
            trace.capture == *request.capture
                && trace
                    .contract
                    .as_ref()
                    .is_none_or(|root| root == &request.candidate.contract)
                && (request.contract.behavior_profile.is_legacy()
                    || trace.contract.as_ref() == Some(&request.candidate.contract))
                && trace.obligation == obligation.id
                && trace.origin == EvidenceOrigin::Native
                && trace.steps == steps
        });
        let source_comparison = if source.manifest.origin != EvidenceOrigin::Native {
            Err("synthetic or imported source observations cannot establish a native source edit trace".to_owned())
        } else if let Some(trace) = trace {
            match source::native_trace_queries_with_profile(
                request.store,
                source,
                trace,
                request.contract.behavior_profile,
            ) {
                Ok(values) => match request.store.put_json(trace) {
                    Ok(digest) => {
                        evidence.push(digest);
                        Ok(values)
                    }
                    Err(error) => Err(format!("source trace could not be retained: {error}")),
                },
                Err(error) => Err(format!(
                    "source trace is inapplicable or incomplete: {error}"
                )),
            }
        } else {
            Err(
                "no admitted applicable native source trace for this obligation and capture"
                    .to_owned(),
            )
        };
        let Some(session) = request.destination_probe else {
            return unresolved(match &source_comparison {
                Ok(_) => "applicable source evidence exists, but no explicit disposable destination write grant was supplied".to_owned(),
                Err(reason) => reason.clone(),
            });
        };
        match session.execute(
            request.store,
            request.candidate,
            source,
            map,
            steps,
            source_comparison.as_ref().ok().map(Vec::as_slice),
        ) {
            Ok(outcome) => {
                evidence.push(outcome.receipt);
                match (source_comparison, outcome.result) {
                    (Err(reason), Ok(_)) => unresolved(format!(
                        "destination observation only, source comparison unavailable: {reason}; executed native destination sequence and restoration receipts are retained"
                    )),
                    (Err(reason), Err(error)) => unresolved(format!(
                        "destination observation only, source comparison unavailable: {reason}; destination probe could not establish restoration or bounded execution: {error}"
                    )),
                    (Ok(_), Ok(None)) => matched(
                        "source and disposable native destination observations agree on exactly the executed edit/query sequence",
                    ),
                    (Ok(_), Ok(Some(reason))) => changed(reason),
                    (Ok(_), Err(error)) => unresolved(format!(
                        "destination probe could not establish behavior: {error}"
                    )),
                }
            }
            Err(error) => unresolved(format!(
                "destination probe preflight could not establish a safe execution: {error}"
            )),
        }
    })();
    (outcome.0, outcome.1, evidence)
}

#[cfg(test)]
mod null_operand_tests;

#[cfg(test)]
mod contract_input_tests;

#[cfg(test)]
mod reference_profile_tests;

#[cfg(test)]
mod evaluation_storage_tests;

#[cfg(test)]
mod identity_cache_tests {
    use super::*;

    #[test]
    fn identity_results_preserve_failures_and_refresh_with_new_observations() {
        let source = source::SourceData {
            manifest: serde_json::from_value(json!({
                "format_version": FORMAT_VERSION, "origin": "synthetic", "api_version": "test",
                "scope": {"instance": "test", "data_sources": ["table"]},
                "interval": {"started_ms": 0, "finished_ms": 0},
                "observations": [], "parent": null
            }))
            .unwrap(),
            tables: BTreeMap::from([(
                "table".into(),
                source::SourceTable {
                    properties: BTreeMap::from([(
                        "value".into(),
                        source::SourceProperty {
                            id: "value".into(),
                            name: "Value".into(),
                            kind: "number".into(),
                            target: None,
                            expression: None,
                        },
                    )]),
                    records: BTreeMap::from([(
                        "record".into(),
                        source::SourceRecord {
                            fields: BTreeMap::from([(
                                "value".into(),
                                source::FieldObservation {
                                    value: Some(source::SourceValue::Scalar(json!(7))),
                                    gap: None,
                                    partial_reference_members: None,
                                },
                            )]),
                        },
                    )]),
                    enumeration_complete: true,
                    ..Default::default()
                },
            )]),
            gaps: vec![],
        };
        let candidate = CandidateManifest {
            format_version: FORMAT_VERSION,
            capture: Digest::of(b"capture"),
            contract: Digest::of(b"contract"),
            plan: Digest::of(b"plan"),
            run_id: "test".into(),
            destination: DestinationIdentity {
                base_url: "http://localhost".into(),
                document_id: "doc".into(),
            },
            tables: vec![TableMapping {
                source_data_source: "table".into(),
                destination_table: "Table".into(),
                properties: vec![PropertyMapping {
                    source_property: "value".into(),
                    destination_column: "Value".into(),
                    disposition: Disposition::Native,
                }],
                rows: vec![RowMapping {
                    source_record: "record".into(),
                    destination_row: 1,
                }],
            }],
            created_ms: 0,
        };
        for (value, unavailable, status) in [
            (json!(7), false, FindingStatus::Matched),
            (json!(8), false, FindingStatus::Changed),
            (json!(7), true, FindingStatus::Unresolved),
        ] {
            let destination = grist::ObservedDestination {
                tables: BTreeMap::from([(
                    "Table".into(),
                    grist::ObservedTable {
                        columns: BTreeMap::new(),
                        rows: BTreeMap::from([(1, BTreeMap::from([("Value".into(), value)]))]),
                    },
                )]),
                unavailable: if unavailable {
                    BTreeMap::from([("Table".into(), "read failed".into())])
                } else {
                    BTreeMap::new()
                },
                state_before: None,
                state_after: None,
                access_equal: false,
                owner_only: Err("unobserved".into()),
                receipts: vec![],
            };
            let map = Correspondence::validate(&source, &candidate, &destination);
            let expected = check_identity_coverage("table", &source, &destination, &map);
            for property in ["value", "missing"] {
                let record = RecordRef {
                    data_source: "table".into(),
                    id: "record".into(),
                };
                let direct =
                    compare_field("table", "record", property, &source, &destination, &map);
                for query in [
                    Query::Field {
                        record: record.clone(),
                        property: property.into(),
                    },
                    Query::Reference {
                        record: record.clone(),
                        property: property.into(),
                    },
                ] {
                    assert_eq!(
                        compare_snapshot(&query, &source, &destination, &map),
                        direct
                    );
                }
            }
            assert_eq!(expected.0, status);
            assert_eq!(map.identity_valid, status == FindingStatus::Matched);
            for _ in 0..2 {
                assert_eq!(
                    check_capability(
                        "identity_coverage",
                        Some("table"),
                        None,
                        &source,
                        &destination,
                        &map
                    ),
                    expected
                );
            }
        }
    }
}

#[cfg(test)]
mod byte_equality_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn serialization_comparison_preserves_bytes_and_length_across_chunks() {
        for (expected, chunks, equal) in [
            (b"".as_slice(), vec![], true),
            (b"abc".as_slice(), vec![b"a".as_slice(), b"", b"bc"], true),
            (b"abc".as_slice(), vec![b"ab".as_slice()], false),
            (b"abc".as_slice(), vec![b"abcd".as_slice()], false),
            (b"abc".as_slice(), vec![b"abd".as_slice(), b"abc"], false),
        ] {
            let mut comparison = ByteEqualityWriter::new(expected);
            for chunk in chunks {
                comparison.write_all(chunk).unwrap();
            }
            comparison.flush().unwrap();
            assert_eq!(comparison.is_equal(), equal);
        }
    }

    #[test]
    fn serialized_numbers_and_nested_values_keep_their_exact_representation() {
        for raw in [
            r#"{"value":-0.0}"#,
            r#"{"value":0.0}"#,
            r#"{"value":9007199254740993}"#,
            r#"{"items":[null,true,"quotes \" and 日本語",{"n":1e-10}]}"#,
        ] {
            let value: serde_json::Value = serde_json::from_str(raw).unwrap();
            let bytes = serde_json::to_vec(&value).unwrap();
            let mut comparison = ByteEqualityWriter::new(&bytes);
            serde_json::to_writer(&mut comparison, &value).unwrap();
            assert!(comparison.is_equal());
        }
        let negative: serde_json::Value = serde_json::from_str("-0.0").unwrap();
        let positive: serde_json::Value = serde_json::from_str("0.0").unwrap();
        let bytes = serde_json::to_vec(&positive).unwrap();
        let mut comparison = ByteEqualityWriter::new(&bytes);
        serde_json::to_writer(&mut comparison, &negative).unwrap();
        assert!(!comparison.is_equal());
    }
}
