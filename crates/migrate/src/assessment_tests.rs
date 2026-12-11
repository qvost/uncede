//! Migration API controls using the independently authored synthetic capture corpus.
//! This test adapter seals literal fixture receipts. It imports no checker semantics.

use super::*;
use serde_json::json;
use std::collections::BTreeMap;
use uncede_artifact::{
    CaptureLimit, EnumerationReceipt, EvidenceOrigin, EvidenceRequirement, Obligation,
    ObservationInterval, ObservationKind, ObservationReceipt, RequestReceipt, ResponseReceipt,
    Scenario, SourceScope, read_reference,
};

struct Evidence {
    directory: PathBuf,
    capture: Digest,
    contract: BehaviorContract,
}

impl Drop for Evidence {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

impl Evidence {
    fn corpus(name: &str) -> Self {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../capture/tests/fixtures")
            .join(name);
        let bytes = fs::read(source.join("capture.json")).unwrap();
        let declared = fs::read_to_string(source.join("capture.sha256")).unwrap();
        assert_eq!(
            Digest::of(&bytes).as_str(),
            declared.split_whitespace().next().unwrap()
        );
        let manifest: Value = serde_json::from_slice(&bytes).unwrap();
        let directory =
            std::env::temp_dir().join(format!("uncede-assessment-gaps-{}", uuid::Uuid::new_v4()));
        let store = ObjectStore::new(&directory);
        let receipts = manifest["observations"].as_array().unwrap();
        let bodies: Vec<Value> = receipts
            .iter()
            .map(|receipt| {
                let bytes =
                    fs::read(source.join(receipt["response"]["body_path"].as_str().unwrap()))
                        .unwrap();
                assert_eq!(
                    Digest::of(&bytes).as_str(),
                    receipt["response"]["body_sha256"].as_str().unwrap()
                );
                serde_json::from_slice(&bytes).unwrap()
            })
            .collect();
        let page_sources: BTreeMap<String, String> = bodies
            .iter()
            .flat_map(|body| body["results"].as_array().into_iter().flatten())
            .filter_map(|page| {
                Some((
                    page["id"].as_str()?.into(),
                    page["parent"]["data_source_id"].as_str()?.into(),
                ))
            })
            .collect();
        let observations: Vec<_> = receipts
            .iter()
            .zip(&bodies)
            .enumerate()
            .map(|(index, (receipt, body))| {
                let path = receipt["request"]["path"].as_str().unwrap();
                let parts: Vec<_> = path.split('/').collect();
                let kind = match parts.get(2).copied() {
                    Some("data_sources") if parts.len() == 4 => ObservationKind::Schema {
                        data_source: parts[3].into(),
                        phase: if receipt["id"].as_str().unwrap().ends_with("-after") {
                            "after"
                        } else {
                            "before"
                        }
                        .into(),
                    },
                    Some("data_sources") if parts.get(4) == Some(&"query") => {
                        ObservationKind::Rows {
                            data_source: parts[3].into(),
                        }
                    }
                    Some("pages") if parts.get(4) == Some(&"properties") => {
                        ObservationKind::Property {
                            data_source: page_sources[parts[3]].clone(),
                            page: parts[3].into(),
                            property: parts[5].into(),
                        }
                    }
                    _ => panic!("unexpected public corpus operation"),
                };
                let mut query = BTreeMap::<String, Vec<String>>::new();
                for pair in receipt["request"]["query"].as_array().unwrap() {
                    query
                        .entry(pair[0].as_str().unwrap().into())
                        .or_default()
                        .push(pair[1].as_str().unwrap().into());
                }
                ObservationReceipt {
                    id: receipt["id"].as_str().unwrap().into(),
                    kind,
                    observed_ms: index as u64,
                    request: RequestReceipt {
                        method: receipt["request"]["method"].as_str().unwrap().into(),
                        path: path.into(),
                        headers: serde_json::from_value(receipt["request"]["headers"].clone())
                            .unwrap(),
                        query,
                        body: receipt["request"]
                            .get("body")
                            .filter(|v| !v.is_null())
                            .cloned(),
                    },
                    response: ResponseReceipt {
                        status: receipt["response"]["status"].as_u64().unwrap() as u16,
                        headers: serde_json::from_value(receipt["response"]["headers"].clone())
                            .unwrap(),
                        body: store.put_json(body).unwrap(),
                    },
                    enumeration: receipt
                        .get("pagination")
                        .map(|pagination| EnumerationReceipt {
                            series: pagination["enumeration"].as_str().unwrap().into(),
                            ordinal: pagination["ordinal"].as_u64().unwrap() as u32,
                            has_more: body["has_more"].as_bool().unwrap_or(false),
                            next_receipt: pagination["next_observation"]
                                .as_str()
                                .map(str::to_owned),
                        }),
                    transformations: vec![
                        "Literal public synthetic fixture sealed by the migration test adapter"
                            .into(),
                    ],
                }
            })
            .collect();
        let capture = store
            .put_json(&CaptureManifest {
                format_version: FORMAT_VERSION,
                origin: EvidenceOrigin::Synthetic,
                api_version: manifest["channel"]["api_version"].as_str().unwrap().into(),
                scope: SourceScope {
                    instance: format!("synthetic-assessment:{name}"),
                    data_sources: serde_json::from_value(
                        manifest["scope"]["data_source_ids"].clone(),
                    )
                    .unwrap(),
                },
                interval: ObservationInterval {
                    started_ms: 0,
                    finished_ms: observations.len() as u64,
                },
                observations,
                limits: vec![],
                assumptions: vec!["Synthetic fixture; no native qualification".into()],
                parent: None,
            })
            .unwrap();
        let contract = BehaviorContract {
            format_version: FORMAT_VERSION,
            capture: capture.clone(),
            behavior_profile: Default::default(),
            inputs: Default::default(),
            inventory: vec![],
            obligations: vec![Obligation {
                id: "declared-source-scope".into(),
                required: true,
                evidence: EvidenceRequirement::CapturedReads,
                scenario: Scenario::Capability {
                    feature: "complete_capture_for_translation".into(),
                    data_source: None,
                    property: None,
                },
            }],
        };
        Self {
            directory,
            capture,
            contract,
        }
    }

    fn assess(&self, output: &str) -> Result<Assessment> {
        assess_frozen(
            AssessRequest {
                capture_store: self.directory.clone(),
                capture: self.capture.clone(),
                contract: Digest::of(&serde_json::to_vec(&self.contract).unwrap()),
                output: self.directory.join(output),
                materialize_unsupported_formulas: false,
            },
            &self.contract,
        )
    }

    fn change_capture(&mut self, change: impl FnOnce(&ObjectStore, &mut CaptureManifest)) {
        let store = ObjectStore::new(&self.directory);
        let mut capture: CaptureManifest = store.read_json(&self.capture).unwrap();
        change(&store, &mut capture);
        self.capture = store.put_json(&capture).unwrap();
        self.contract.capture = self.capture.clone();
    }
}

fn assert_structured_blocker(fixture_name: &str, reason: &str, observation: &str) {
    for annotate in [false, true] {
        let mut evidence = Evidence::corpus(fixture_name);
        if annotate {
            evidence.change_capture(|_, capture| {
                capture.limits.push(CaptureLimit {
                    code: match fixture_name {
                        "relation-inaccessible" => "read_failed",
                        "schema-drift" => "schema_drift",
                        _ => "query_result_limit",
                    }
                    .into(),
                    detail: "Explicitly unresolved source evidence".into(),
                    observations: vec![observation.into()],
                })
            });
        }
        let assessment = evidence
            .assess("run")
            .expect("expected source gaps must produce a structured assessment");
        assert!(!assessment.ready);
        assert!(
            assessment
                .blockers
                .iter()
                .any(|b| b.contains(reason) && b.contains(observation)),
            "{:?}",
            assessment.blockers
        );
        let run = evidence.directory.join("run");
        assert_eq!(
            read_reference(&run.join("capture.ref"), "capture").unwrap(),
            evidence.capture
        );
        assert_eq!(
            read_reference(&run.join("contract.ref"), "contract").unwrap(),
            assessment.contract
        );
        assert_eq!(
            read_reference(&run.join("plan.ref"), "plan").unwrap(),
            assessment.plan
        );
        let store = ObjectStore::new(&run);
        let retained: BehaviorContract = store.read_json(&assessment.contract).unwrap();
        assert_eq!(
            serde_json::to_vec(&retained).unwrap(),
            serde_json::to_vec(&evidence.contract).unwrap()
        );
        let capture: CaptureManifest = store.read_json(&evidence.capture).unwrap();
        capture.validate(&store).unwrap();
        assert_eq!(capture.origin, EvidenceOrigin::Synthetic);
        for receipt in capture.observations {
            assert_eq!(
                store.read(&receipt.response.body).unwrap(),
                ObjectStore::new(&evidence.directory)
                    .read(&receipt.response.body)
                    .unwrap()
            );
        }
        let plan = load_plan(&run, &assessment.plan).unwrap();
        assert!(!plan.blockers.is_empty());
        assert!(
            plan.tables.is_empty(),
            "a blocked source gap must not yield an executable partial translation"
        );
    }
}

#[test]
fn inaccessible_related_source_retains_contract_and_structured_blocker() {
    assert_structured_blocker("relation-inaccessible", "404", "customers-schema-before");
}

#[test]
fn schema_conflict_retains_contract_and_structured_blocker() {
    assert_structured_blocker("schema-drift", "schema changed", "tasks-schema-after");
}

#[test]
fn explicit_incomplete_query_retains_contract_and_structured_blocker() {
    assert_structured_blocker("query-capped", "incomplete", "tasks-page-1");
}

#[test]
fn synthetic_provenance_and_transform_disclosures_do_not_block_complete_capture() {
    let mut evidence = Evidence::corpus("customers-tasks");
    let disclosure = "Synthetic observations do not establish native source behavior or native Notion API compatibility.";
    evidence.change_capture(|_, capture| capture.assumptions.push(disclosure.into()));
    let assessment = evidence.assess("run").unwrap();
    assert!(assessment.ready, "{:?}", assessment.blockers);
    assert!(assessment.disclosures.iter().any(|item| item == disclosure));
    let run = evidence.directory.join("run");
    let plan = load_plan(&run, &assessment.plan).unwrap();
    assert_eq!(plan.tables.len(), 2);
    let store = ObjectStore::new(&run);
    let retained: CaptureManifest = store.read_json(&evidence.capture).unwrap();
    assert_eq!(retained.origin, EvidenceOrigin::Synthetic);
    assert!(
        retained
            .observations
            .iter()
            .all(|r| !r.transformations.is_empty())
    );
}

#[test]
fn source_gaps_do_not_mask_identity_forgery_or_corrupt_objects() {
    for fault in 0..4 {
        let mut evidence = Evidence::corpus("relation-inaccessible");
        if fault != 0 {
            evidence.change_capture(|store, capture| {
                let receipt = capture
                    .observations
                    .iter_mut()
                    .find(|r| {
                        r.id == if fault == 2 {
                            "tasks-page-1"
                        } else {
                            "tasks-schema-after"
                        }
                    })
                    .unwrap();
                if fault == 3 {
                    receipt.response.body = store
                        .put(b"invalid JSON with a valid content hash")
                        .unwrap();
                } else {
                    let mut body: Value = store.read_json(&receipt.response.body).unwrap();
                    if fault == 1 {
                        body["id"] = json!("forged-other-source");
                    } else {
                        body["results"][0]["parent"]["data_source_id"] =
                            json!("forged-other-source");
                    }
                    receipt.response.body = store.put_json(&body).unwrap();
                }
            });
        } else {
            let store = ObjectStore::new(&evidence.directory);
            let capture: CaptureManifest = store.read_json(&evidence.capture).unwrap();
            fs::write(
                evidence
                    .directory
                    .join("objects")
                    .join(capture.observations[1].response.body.as_str()),
                b"corrupted",
            )
            .unwrap();
        }
        assert!(evidence.assess("run").is_err());
        assert!(!evidence.directory.join("run/plan.ref").exists());
    }
}

#[test]
fn explicit_null_operand_can_materialize_its_observed_formula_without_coercion() {
    let mut evidence = Evidence::corpus("customers-tasks");
    evidence.change_capture(|store, capture| {
        let receipt = capture
            .observations
            .iter_mut()
            .find(|receipt| receipt.id == "tasks-page-1")
            .unwrap();
        let mut body: Value = store.read_json(&receipt.response.body).unwrap();
        body["results"][0]["properties"]["Estimate"]["number"] = Value::Null;
        body["results"][0]["properties"]["Double"]["formula"]["number"] = Value::Null;
        receipt.response.body = store.put_json(&body).unwrap();
    });
    for (id, property) in [("operand", "estM"), ("formula", "calc")] {
        evidence.contract.obligations.push(Obligation {
            id: id.into(),
            required: true,
            evidence: EvidenceRequirement::CapturedReads,
            scenario: Scenario::Snapshot {
                query: uncede_artifact::Query::Field {
                    record: uncede_artifact::RecordRef {
                        data_source: "10000000-0000-4000-8000-000000000002".into(),
                        id: "40000000-0000-4000-8000-000000000001".into(),
                    },
                    property: property.into(),
                },
            },
        });
    }
    let blocked = evidence.assess("blocked").unwrap();
    assert!(
        !blocked.ready,
        "materialization must remain an explicit choice"
    );
    let assessment = assess_frozen(
        AssessRequest {
            capture_store: evidence.directory.clone(),
            capture: evidence.capture.clone(),
            contract: Digest::of(&serde_json::to_vec(&evidence.contract).unwrap()),
            output: evidence.directory.join("materialized"),
            materialize_unsupported_formulas: true,
        },
        &evidence.contract,
    )
    .unwrap();
    assert!(assessment.ready, "{:?}", assessment.blockers);
    let plan = load_plan(&evidence.directory.join("materialized"), &assessment.plan).unwrap();
    let table = plan
        .tables
        .iter()
        .find(|table| table.mapping.source_data_source == "10000000-0000-4000-8000-000000000002")
        .unwrap();
    for property in ["estM", "calc"] {
        let mapping = table
            .mapping
            .properties
            .iter()
            .find(|mapping| mapping.source_property == property)
            .unwrap();
        assert_eq!(
            table.rows[0].fields.get(&mapping.destination_column),
            Some(&Value::Null),
            "explicit null must remain a present null, not missing or zero"
        );
        if property == "calc" {
            assert!(matches!(
                mapping.disposition,
                uncede_artifact::Disposition::Materialized { .. }
            ));
        }
    }
    assert!(
        table
            .columns
            .iter()
            .all(|column| !matches!(column.kind, ColumnKind::Double { .. }))
    );
}

#[test]
fn alternate_allocation_changes_actual_ids_and_binds_reconstructed_references() {
    let evidence = Evidence::corpus("customers-tasks");
    let ascending = evidence.assess("ascending").unwrap();
    let ascending = load_plan(&evidence.directory.join("ascending"), &ascending.plan).unwrap();
    assert!(
        serde_json::to_value(&ascending)
            .unwrap()
            .get("destination_row_order")
            .is_none(),
        "the default allocation must retain its original serialized shape"
    );
    let reverse = assess_frozen_with_allocation(
        AssessRequest {
            capture_store: evidence.directory.clone(),
            capture: evidence.capture.clone(),
            contract: Digest::of(&serde_json::to_vec(&evidence.contract).unwrap()),
            output: evidence.directory.join("reverse"),
            materialize_unsupported_formulas: false,
        },
        &evidence.contract,
        DestinationRowOrder::ReverseSourceId,
    )
    .unwrap();
    assert!(reverse.ready, "{:?}", reverse.blockers);
    let run = evidence.directory.join("reverse");
    let mut reversed = load_plan(&run, &reverse.plan).unwrap();
    assert_eq!(
        reversed.destination_row_order,
        DestinationRowOrder::ReverseSourceId
    );
    let rows = |plan: &Plan| {
        plan.tables[0]
            .mapping
            .rows
            .iter()
            .map(|row| (row.source_record.clone(), row.destination_row))
            .collect::<BTreeMap<_, _>>()
    };
    let source_id = "30000000-0000-4000-8000-000000000002";
    assert_eq!(rows(&ascending)[source_id], 2);
    assert_eq!(rows(&reversed)[source_id], 1);
    assert_eq!(
        reversed.tables[1].rows[0].references.values().next(),
        Some(&json!(1)),
        "the reference must target the newly allocated row for the same source identity"
    );
    assert_eq!(reversed.tables[0].rows.len(), 2);
    for table in &ascending.tables {
        let alternative = reversed
            .tables
            .iter()
            .find(|other| other.mapping.source_data_source == table.mapping.source_data_source)
            .unwrap();
        for row in &table.rows {
            let source_id = &row.fields["UncedeSourceId"];
            let remapped = alternative
                .rows
                .iter()
                .find(|other| other.fields["UncedeSourceId"] == *source_id)
                .unwrap();
            assert_eq!(row.fields, remapped.fields);
        }
    }
    reversed.destination_row_order = DestinationRowOrder::SourceId;
    let tampered = ObjectStore::new(&run).put_json(&reversed).unwrap();
    assert!(
        load_plan(&run, &tampered).is_err(),
        "allocation metadata cannot be changed without reconstructing the bound plan"
    );
}
