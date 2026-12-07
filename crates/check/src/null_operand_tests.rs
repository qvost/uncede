//! These controlled values test claim policy, not native empty-value semantics.

use super::*;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn materialized_edit_finding(operand: Option<Value>) -> FindingStatus {
    let directory = std::env::temp_dir().join(format!(
        "uncede-null-operand-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let store = ObjectStore::new(&directory);
    let source = source::SourceData {
        manifest: CaptureManifest {
            format_version: FORMAT_VERSION,
            origin: EvidenceOrigin::Synthetic,
            api_version: "controlled-claim-policy".into(),
            scope: SourceScope {
                instance: "controlled null operand".into(),
                data_sources: vec!["tasks".into()],
            },
            interval: ObservationInterval {
                started_ms: 0,
                finished_ms: 0,
            },
            observations: vec![],
            limits: vec![],
            assumptions: vec!["not native empty-value evidence".into()],
            parent: None,
        },
        tables: BTreeMap::from([(
            "tasks".into(),
            source::SourceTable {
                properties: [
                    ("estimate", "Estimate", "number"),
                    ("double", "Double", "formula"),
                ]
                .into_iter()
                .map(|(id, name, kind)| {
                    (
                        id.into(),
                        source::SourceProperty {
                            id: id.into(),
                            name: name.into(),
                            kind: kind.into(),
                            target: None,
                            expression: (kind == "formula")
                                .then(|| "prop(\"Estimate\") * 2".into()),
                        },
                    )
                })
                .collect(),
                records: BTreeMap::from([(
                    "T1".into(),
                    source::SourceRecord {
                        fields: [
                            (
                                "estimate".into(),
                                source::FieldObservation {
                                    value: operand.clone().map(source::SourceValue::Scalar),
                                    gap: operand.is_none().then(|| "unobserved operand".into()),
                                    partial_reference_members: None,
                                },
                            ),
                            (
                                "double".into(),
                                source::FieldObservation {
                                    value: Some(source::SourceValue::Scalar(Value::Null)),
                                    gap: None,
                                    partial_reference_members: None,
                                },
                            ),
                        ]
                        .into(),
                    },
                )]),
                enumeration_complete: true,
                ..Default::default()
            },
        )]),
        gaps: vec![],
    };
    let capture = store.put_json(&source.manifest).unwrap();
    let contract = freeze_source(&capture, &source);
    let candidate = CandidateManifest {
        format_version: FORMAT_VERSION,
        capture: capture.clone(),
        contract: Digest::of(&serde_json::to_vec(&contract).unwrap()),
        plan: Digest::of(b"controlled materialized plan"),
        run_id: "controlled materialized candidate".into(),
        destination: DestinationIdentity {
            base_url: "http://127.0.0.1:1".into(),
            document_id: "controlled".into(),
        },
        tables: vec![TableMapping {
            source_data_source: "tasks".into(),
            destination_table: "Tasks".into(),
            rows: vec![RowMapping {
                source_record: "T1".into(),
                destination_row: 1,
            }],
            properties: [("estimate", "Estimate"), ("double", "Double")]
                .into_iter()
                .map(|(id, column)| PropertyMapping {
                    source_property: id.into(),
                    destination_column: column.into(),
                    disposition: if id == "double" {
                        Disposition::Materialized {
                            reason: "explicit observed-result choice".into(),
                        }
                    } else {
                        Disposition::Native
                    },
                })
                .collect(),
        }],
        created_ms: 0,
    };
    let destination = grist::ObservedDestination {
        tables: BTreeMap::from([(
            "Tasks".into(),
            grist::ObservedTable {
                columns: ["Estimate", "Double"]
                    .into_iter()
                    .map(|id| {
                        (
                            id.into(),
                            grist::Column {
                                kind: "Numeric".into(),
                                is_formula: false,
                                formula: String::new(),
                            },
                        )
                    })
                    .collect(),
                rows: BTreeMap::from([(
                    1,
                    BTreeMap::from([
                        ("Estimate".into(), operand.unwrap_or(Value::Null)),
                        ("Double".into(), Value::Null),
                    ]),
                )]),
            },
        )]),
        unavailable: BTreeMap::new(),
        state_before: Some("controlled:1".into()),
        state_after: Some("controlled:1".into()),
        access_equal: true,
        owner_only: Ok(()),
        receipts: vec![],
    };
    let map = Correspondence::validate(&source, &candidate, &destination);
    let connection = GristReadConnection::new("http://127.0.0.1:1", None).unwrap();
    let request = EvaluateRequest {
        store: &store,
        capture: &capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    };
    let obligation = contract
        .obligations
        .iter()
        .find(|o| o.id == "edits:tasks:T1:double")
        .unwrap();
    let Scenario::EditTrace { steps } = &obligation.scenario else {
        panic!("missing edit inventory")
    };
    let finding = check_trace(obligation, steps, &source, &destination, &map, &request);
    assert!(
        finding.2.is_empty(),
        "no executed native trace may be invented"
    );
    std::fs::remove_dir_all(directory).unwrap();
    finding.0
}

#[test]
fn null_and_unobserved_materialized_operands_keep_recalculation_unresolved() {
    for operand in [
        Some(Value::Null),
        None,
        Some(json!(3.5)),
        Some(json!(2147483648_i64)),
    ] {
        assert_eq!(
            materialized_edit_finding(operand),
            FindingStatus::Unresolved
        );
    }
}

#[test]
fn materializing_an_in_domain_zero_still_reports_lost_formula_behavior() {
    assert_eq!(
        materialized_edit_finding(Some(json!(0))),
        FindingStatus::Changed
    );
}
