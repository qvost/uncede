use crate::{
    Correspondence, NegativeReferenceRenameAdmission,
    grist::GristReadConnection,
    source::{self, SourceData, SourceValue},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use uncede_artifact::*;

pub(crate) struct ProbeOutcome {
    pub(crate) receipt: Digest,
    pub(crate) result: Result<Option<String>, String>,
}

enum ProbeAdmission<'a> {
    CompleteIdentity(Option<&'a [SourceValue]>),
    NegativeReferenceRename(&'a NegativeReferenceRenameAdmission),
}

/// An explicitly authorized, separately validated disposable destination copy.
/// It cannot point at the user's candidate and never contains source write authority.
pub struct DisposableDestinationSession {
    connection: GristReadConnection,
    original: DestinationIdentity,
    copy: DestinationIdentity,
    initial_fingerprint: Digest,
    profile: BehaviorProfile,
}

impl DisposableDestinationSession {
    /// Call only after the user has granted writes to this named disposable copy.
    /// This performs reads, verifies owner restriction, and compares actual data/schema.
    pub fn authorize_copy(
        store: &ObjectStore,
        connection: GristReadConnection,
        candidate: &CandidateManifest,
        copy_document_id: &str,
    ) -> Result<Self> {
        Self::authorize_copy_with_profile(
            store,
            connection,
            candidate,
            copy_document_id,
            BehaviorProfile::LegacyV0,
        )
    }

    pub fn authorize_copy_with_profile(
        store: &ObjectStore,
        connection: GristReadConnection,
        candidate: &CandidateManifest,
        copy_document_id: &str,
        profile: BehaviorProfile,
    ) -> Result<Self> {
        ensure!(
            !copy_document_id.is_empty() && copy_document_id != candidate.destination.document_id,
            "probe destination must be a different explicit disposable document"
        );
        connection.validate_destination(&candidate.destination)?;
        let original = connection.observe_with_profile(store, candidate, profile)?;
        ensure!(
            original.consistent(),
            "candidate state or access is unstable"
        );
        original
            .owner_only
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.clone()))?;
        let initial_fingerprint = original.fingerprint()?;
        let mut copy_candidate = candidate.clone();
        copy_candidate.destination.document_id = copy_document_id.into();
        let observed_copy = connection.observe_with_profile(store, &copy_candidate, profile)?;
        ensure!(
            observed_copy.consistent(),
            "disposable copy state or access is unstable"
        );
        observed_copy
            .owner_only
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.clone()))?;
        ensure!(
            observed_copy.fingerprint()? == initial_fingerprint,
            "disposable copy does not correspond to actual candidate data and schema"
        );
        Ok(Self {
            connection,
            original: candidate.destination.clone(),
            copy: copy_candidate.destination,
            initial_fingerprint,
            profile,
        })
    }

    pub(crate) fn execute(
        &self,
        store: &ObjectStore,
        candidate: &CandidateManifest,
        source: &SourceData,
        map: &Correspondence<'_>,
        steps: &[TraceStep],
        expected: Option<&[SourceValue]>,
    ) -> Result<ProbeOutcome> {
        self.execute_admitted(
            store,
            candidate,
            source,
            map,
            steps,
            ProbeAdmission::CompleteIdentity(expected),
        )
    }

    pub(crate) fn execute_reference_counterexample(
        &self,
        store: &ObjectStore,
        candidate: &CandidateManifest,
        source: &SourceData,
        map: &Correspondence<'_>,
        steps: &[TraceStep],
        admission: &NegativeReferenceRenameAdmission,
    ) -> Result<ProbeOutcome> {
        self.execute_admitted(
            store,
            candidate,
            source,
            map,
            steps,
            ProbeAdmission::NegativeReferenceRename(admission),
        )
    }

    fn execute_admitted(
        &self,
        store: &ObjectStore,
        candidate: &CandidateManifest,
        source: &SourceData,
        map: &Correspondence<'_>,
        steps: &[TraceStep],
        admission: ProbeAdmission<'_>,
    ) -> Result<ProbeOutcome> {
        let (expected, negative_rename) = match admission {
            ProbeAdmission::CompleteIdentity(expected) => (expected, None),
            ProbeAdmission::NegativeReferenceRename(admission) => (None, Some(admission)),
        };
        ensure!(
            candidate.destination.base_url == self.original.base_url
                && candidate.destination.document_id == self.original.document_id
                && map.profile == self.profile,
            "probe grant belongs to a different candidate"
        );
        let current_original =
            self.connection
                .observe_with_profile(store, candidate, self.profile)?;
        ensure!(
            current_original.consistent(),
            "candidate state or access is unstable before probing"
        );
        current_original
            .owner_only
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.clone()))?;
        ensure!(
            current_original.fingerprint()? == self.initial_fingerprint,
            "candidate changed after disposable-copy admission"
        );
        let mut copy_candidate = candidate.clone();
        copy_candidate.destination = self.copy.clone();
        let current_copy =
            self.connection
                .observe_with_profile(store, &copy_candidate, self.profile)?;
        ensure!(
            current_copy.consistent(),
            "disposable copy state or access is unstable before probing"
        );
        current_copy
            .owner_only
            .as_ref()
            .map_err(|e| anyhow::anyhow!(e.clone()))?;
        ensure!(
            current_copy.fingerprint()? == self.initial_fingerprint,
            "disposable probe initial state is not the admitted candidate state"
        );
        if let Some(admission) = negative_rename {
            ensure!(
                admission.candidate == Digest::of(&serde_json::to_vec(candidate)?)
                    && admission.steps == Digest::of(&serde_json::to_vec(steps)?)
                    && map.errors.is_empty()
                    && map.gaps.is_empty(),
                "negative reference admission does not bind this candidate and exact rename sequence"
            );
        } else {
            ensure!(
                map.identity_valid && map.errors.is_empty() && map.gaps.is_empty(),
                "identity correspondence must be fully valid before any disposable edit"
            );
        }
        let initial_revision = current_copy
            .state_before
            .as_deref()
            .and_then(|state| state.split_once(':'))
            .and_then(|(revision, _)| revision.parse::<u64>().ok())
            .context("native scratch revision is unavailable")?;
        let mut receipts = current_original.receipts.clone();
        receipts.extend(current_copy.receipts.clone());
        let mut queries = Vec::new();
        let mut edit_observations = Vec::new();
        let mut undo = Vec::new();
        let mut skipped_edits = Vec::new();
        let mut forward_writes = 0u64;
        let mut restoration_writes = 0u64;
        let mut query_index = 0;
        let mut mismatch = None;
        let result: Result<()> = (|| {
            for action in steps {
                match action {
                    TraceStep::Edit { edit } => {
                        let (record, property, value) = match edit {
                            Edit::SetField {
                                record,
                                property,
                                value,
                            } => {
                                let schema = source
                                    .tables
                                    .get(&record.data_source)
                                    .and_then(|t| t.properties.get(property))
                                    .context("edit has no source property")?;
                                ensure!(
                                    matches!(
                                        schema.kind.as_str(),
                                        "number" | "title" | "rich_text" | "checkbox"
                                    ),
                                    "edit is outside the admitted scalar family"
                                );
                                if schema.kind == "number" {
                                    ensure!(
                                        source::int32(value).is_some(),
                                        "probe operand is outside the admitted integer domain"
                                    );
                                }
                                (record, property, value.clone())
                            }
                            Edit::SetReference {
                                record,
                                property,
                                target,
                            } => {
                                ensure!(
                                    map.profile.is_legacy(),
                                    "scalar reference edits require the legacy profile"
                                );
                                let value = if let Some(target) = target {
                                    let row = map
                                        .row_id(target)
                                        .context("reference edit target identity unavailable")?;
                                    Value::from(row)
                                } else {
                                    Value::from(0)
                                };
                                (record, property, value)
                            }
                            Edit::SetReferences {
                                record,
                                property,
                                targets,
                            } => {
                                ensure!(
                                    map.profile == BehaviorProfile::RefListV1
                                        && targets.len() <= crate::references::MAX_TARGETS,
                                    "multi-target edits require the bounded v1 profile"
                                );
                                let schema = source
                                    .tables
                                    .get(&record.data_source)
                                    .and_then(|t| t.properties.get(property))
                                    .context("reference edit schema is unavailable")?;
                                ensure!(
                                    schema.kind == "relation",
                                    "reference edit targets a scalar property"
                                );
                                let mut rows = std::collections::BTreeSet::new();
                                for target in targets {
                                    ensure!(
                                        schema.target.as_ref() == Some(&target.data_source),
                                        "reference edit target belongs to another source"
                                    );
                                    let row = map
                                        .row_id(target)
                                        .context("reference edit target identity unavailable")?;
                                    ensure!(
                                        rows.insert(row),
                                        "reference edit contains duplicate identities"
                                    );
                                }
                                let value = if rows.is_empty() {
                                    Value::Null
                                } else {
                                    let mut encoded = vec![Value::from("L")];
                                    encoded.extend(rows.into_iter().map(Value::from));
                                    Value::Array(encoded)
                                };
                                (record, property, value)
                            }
                        };
                        let (table, row, mapping) = map.cell(record, property)?;
                        let old = self.read_cell(
                            store,
                            &table.destination_table,
                            row,
                            &mapping.destination_column,
                            &mut receipts,
                        )?;
                        let no_op = if let Edit::SetReferences { .. } = edit {
                            let target = source.tables[&record.data_source].properties[property]
                                .target
                                .as_ref()
                                .context("reference edit target schema unavailable")?;
                            let target = &map
                                .tables
                                .get(target)
                                .context("reference target table unavailable")?
                                .destination_table;
                            crate::references::decode(&old, target).map_err(anyhow::Error::msg)?
                                == crate::references::decode(&value, target)
                                    .map_err(anyhow::Error::msg)?
                        } else {
                            source::same_scalar(&old, &value)
                        };
                        if no_op {
                            skipped_edits.push(serde_json::json!({"kind":"declared_no_op","edit":edit,"observed":old}));
                            continue;
                        }
                        undo.push((
                            table.destination_table.clone(),
                            row,
                            mapping.destination_column.clone(),
                            old,
                        ));
                        forward_writes += 1;
                        self.connection.patch_cell(
                            store,
                            &self.copy.document_id,
                            crate::grist::CellAddress {
                                table: &table.destination_table,
                                row,
                                column: &mapping.destination_column,
                            },
                            value,
                            &mut receipts,
                        )?;
                        if negative_rename.is_some() {
                            let actual = self.read_cell(
                                store,
                                &table.destination_table,
                                row,
                                &mapping.destination_column,
                                &mut receipts,
                            )?;
                            let TraceStep::Edit {
                                edit: Edit::SetField { value, .. },
                            } = action
                            else {
                                bail!("negative reference proof admitted a non-scalar rename")
                            };
                            ensure!(
                                source::same_scalar(&actual, value),
                                "negative reference rename was not observed natively"
                            );
                            edit_observations
                                .push(serde_json::json!({"edit":edit,"actual":actual}));
                        }
                    }
                    TraceStep::Query { query } => {
                        let step = query_index;
                        query_index += 1;
                        let (record, property) = match query {
                            Query::Field { record, property }
                            | Query::Reference { record, property } => (record, property),
                            Query::RecordExists { .. } => {
                                bail!("existence queries are not in the initial edit probe family")
                            }
                        };
                        let (table, row, mapping) = map.cell(record, property)?;
                        let rows = self.connection.records(
                            store,
                            &self.copy.document_id,
                            &table.destination_table,
                            &mut receipts,
                            self.profile,
                        )?;
                        let actual = rows
                            .get("records")
                            .and_then(Value::as_array)
                            .and_then(|rows| {
                                rows.iter()
                                    .find(|r| r.get("id").and_then(Value::as_i64) == Some(row))
                            })
                            .and_then(|r| r.get("fields"))
                            .and_then(|f| f.get(&mapping.destination_column))
                            .context("queried scratch cell is unavailable")?;
                        queries.push(
                            serde_json::json!({"query_index":step,"query":query,"actual":actual}),
                        );
                        let Some(expected) = expected else { continue };
                        let expected = expected
                            .get(step)
                            .context("source query evidence is incomplete")?;
                        let agrees = match expected {
                            SourceValue::Scalar(value) => source::same_scalar(value, actual),
                            SourceValue::References(targets) => {
                                if map.profile == BehaviorProfile::RefListV1 {
                                    let schema =
                                        &source.tables[&record.data_source].properties[property];
                                    let metadata = &current_copy.tables[&table.destination_table]
                                        .columns[&mapping.destination_column];
                                    let (status, detail) = crate::references::compare(
                                        schema.target.as_deref(),
                                        targets,
                                        actual,
                                        &metadata.kind,
                                        source,
                                        map,
                                    );
                                    ensure!(status != crate::FindingStatus::Unresolved, "{detail}");
                                    status == crate::FindingStatus::Matched
                                } else {
                                    ensure!(
                                        targets.len() <= 1,
                                        "multi-target native query outside v0"
                                    );
                                    match targets.first() {
                                        Some(target) => map
                                            .row_id(target)
                                            .is_some_and(|row| actual.as_i64() == Some(row)),
                                        None => actual.is_null() || actual.as_i64() == Some(0),
                                    }
                                }
                            }
                        };
                        if !agrees {
                            mismatch = Some(format!(
                                "native destination query after edit differs at declared step {query_index}; this counterexample applies only to the executed sequence"
                            ));
                        }
                    }
                }
            }
            ensure!(
                expected.is_none_or(|values| query_index == values.len()),
                "source/destination query count mismatch"
            );
            Ok(())
        })();
        let mut restore_error = None;
        for (table, row, column, value) in undo.into_iter().rev() {
            let restore: Result<()> = (|| {
                let actual = self.read_cell(store, &table, row, &column, &mut receipts)?;
                if source::same_scalar(&actual, &value) {
                    skipped_edits.push(serde_json::json!({"kind":"restoration_no_op","table":table,"row":row,"column":column,"observed":actual}));
                    return Ok(());
                }
                restoration_writes += 1;
                let value = if let Some(target) = current_copy.tables[&table].columns[&column]
                    .kind
                    .strip_prefix("RefList:")
                {
                    crate::references::write_back(&value, target).map_err(anyhow::Error::msg)?
                } else {
                    value
                };
                self.connection.patch_cell(
                    store,
                    &self.copy.document_id,
                    crate::grist::CellAddress {
                        table: &table,
                        row,
                        column: &column,
                    },
                    value,
                    &mut receipts,
                )
            })();
            if let Err(error) = restore {
                restore_error = Some(error);
                break;
            }
        }
        let validation: Result<()> = (|| {
            if let Some(error) = &restore_error {
                bail!("probe restoration failed; disposable copy is no longer reusable: {error}");
            }
            let final_copy =
                self.connection
                    .observe_with_profile(store, &copy_candidate, self.profile)?;
            receipts.extend(final_copy.receipts.clone());
            ensure!(
                final_copy.consistent(),
                "scratch state or access changed during restoration reads"
            );
            ensure!(
                final_copy.fingerprint()? == self.initial_fingerprint,
                "scratch restore did not reproduce admitted initial data/schema"
            );
            final_copy
                .owner_only
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.clone()))?;
            let final_revision = final_copy
                .state_before
                .as_deref()
                .and_then(|state| state.split_once(':'))
                .and_then(|(revision, _)| revision.parse::<u64>().ok())
                .context("final native scratch revision unavailable")?;
            let expected_revision = initial_revision
                .checked_add(forward_writes)
                .and_then(|revision| revision.checked_add(restoration_writes))
                .context("native action count overflowed its admitted range")?;
            ensure!(
                final_revision == expected_revision,
                "scratch action history does not match the bounded edits and restoration; concurrent or no-op effects require separate reconciliation"
            );
            let final_original =
                self.connection
                    .observe_with_profile(store, candidate, self.profile)?;
            receipts.extend(final_original.receipts.clone());
            ensure!(
                final_original.consistent(),
                "original candidate state or access changed during final reads"
            );
            ensure!(
                final_original.state_before == current_original.state_before
                    && final_original.fingerprint()? == self.initial_fingerprint,
                "original candidate changed during disposable probing"
            );
            final_original
                .owner_only
                .as_ref()
                .map_err(|e| anyhow::anyhow!(e.clone()))?;
            Ok(())
        })();
        let run_error = result.err().map(|e| e.to_string());
        let validation_error = validation.err().map(|e| e.to_string());
        let receipt = store.put_json(&serde_json::json!({
            "format_version":FORMAT_VERSION,
            "kind":"destination_probe_trace",
            "comparison":if negative_rename.is_some() {"reference_representation_counterexample"} else if expected.is_some() {"admitted_native_source_trace"} else {"destination_observation_only"},
            "candidate":candidate.destination,
            "disposable_document":self.copy.document_id,
            "steps":steps,
            "queries":queries,
            "edit_observations":edit_observations,
            "skipped_edits":skipped_edits,
            "forward_writes":forward_writes,
            "restoration_writes":restoration_writes,
            "receipts":receipts,
            "counterexample":mismatch,
            "run_error":run_error,
            "restoration_error":restore_error.as_ref().map(ToString::to_string),
            "validation_error":validation_error
        }))?;
        let outcome = match run_error.or(validation_error) {
            Some(error) => Err(error),
            None => Ok(mismatch),
        };
        Ok(ProbeOutcome {
            receipt,
            result: outcome,
        })
    }

    fn read_cell(
        &self,
        store: &ObjectStore,
        table: &str,
        row: i64,
        column: &str,
        receipts: &mut Vec<Digest>,
    ) -> Result<Value> {
        let records = self.connection.records(
            store,
            &self.copy.document_id,
            table,
            receipts,
            self.profile,
        )?;
        records
            .get("records")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter()
                    .find(|record| record.get("id").and_then(Value::as_i64) == Some(row))
            })
            .and_then(|record| record.get("fields"))
            .and_then(|fields| fields.get(column))
            .cloned()
            .context("native scratch cell is unavailable")
    }
}
