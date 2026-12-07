//! Controlled contract construction tests, not native source behavior evidence.

use super::*;

fn source() -> source::SourceData {
    let record = |id: &str| RecordRef {
        data_source: "customers".into(),
        id: id.into(),
    };
    source::SourceData {
        manifest: CaptureManifest {
            format_version: FORMAT_VERSION,
            origin: EvidenceOrigin::Synthetic,
            api_version: "controlled".into(),
            scope: SourceScope {
                instance: "input bounds test".into(),
                data_sources: vec!["customers".into(), "tasks".into()],
            },
            interval: ObservationInterval {
                started_ms: 0,
                finished_ms: 0,
            },
            observations: vec![],
            limits: vec![],
            assumptions: vec![],
            parent: None,
        },
        tables: BTreeMap::from([
            (
                "customers".into(),
                source::SourceTable {
                    properties: BTreeMap::from([(
                        "title".into(),
                        source::SourceProperty {
                            id: "title".into(),
                            name: "Name".into(),
                            kind: "title".into(),
                            target: None,
                            expression: None,
                        },
                    )]),
                    records: BTreeMap::from([
                        ("C1".into(), source::SourceRecord::default()),
                        ("C2".into(), source::SourceRecord::default()),
                    ]),
                    enumeration_complete: true,
                    ..Default::default()
                },
            ),
            (
                "tasks".into(),
                source::SourceTable {
                    properties: BTreeMap::from([(
                        "customer".into(),
                        source::SourceProperty {
                            id: "customer".into(),
                            name: "Customer".into(),
                            kind: "relation".into(),
                            target: Some("customers".into()),
                            expression: None,
                        },
                    )]),
                    records: BTreeMap::from([(
                        "T1".into(),
                        source::SourceRecord {
                            fields: BTreeMap::from([(
                                "customer".into(),
                                source::FieldObservation {
                                    value: Some(source::SourceValue::References(vec![record(
                                        "C2",
                                    )])),
                                    gap: None,
                                    partial_reference_members: None,
                                },
                            )]),
                        },
                    )]),
                    enumeration_complete: true,
                    ..Default::default()
                },
            ),
        ]),
        gaps: vec![],
    }
}

#[test]
fn declared_input_changes_only_the_frozen_rename_literal_and_bound_input() {
    let source = source();
    let capture = Digest::of(b"controlled capture");
    let original = freeze_source(&capture, &source);
    let inputs = ContractInputs {
        reference_rename: Some("South renamed".into()),
    };
    let selected = freeze_source_with_inputs(&capture, &source, &inputs).unwrap();
    assert_eq!(selected.inputs, inputs);
    assert_ne!(
        Digest::of(&serde_json::to_vec(&original).unwrap()),
        Digest::of(&serde_json::to_vec(&selected).unwrap())
    );
    let mut renamed = 0;
    for (old, new) in original.obligations.iter().zip(&selected.obligations) {
        if new.id.starts_with("rename:") {
            renamed += 1;
            let Scenario::EditTrace { steps } = &new.scenario else {
                panic!("rename scenario changed type")
            };
            assert!(
                matches!(&steps[0], TraceStep::Edit { edit: Edit::SetField { value, .. } } if value == "South renamed")
            );
            let Scenario::EditTrace { steps: old_steps } = &old.scenario else {
                panic!()
            };
            assert_eq!(&steps[1..], &old_steps[1..]);
            assert_eq!(new.required, old.required);
            assert_eq!(new.evidence, old.evidence);
        } else {
            assert_eq!(
                serde_json::to_value(old).unwrap(),
                serde_json::to_value(new).unwrap()
            );
        }
    }
    assert_eq!(renamed, 1);
    assert_eq!(
        serde_json::to_value(&original.inventory).unwrap(),
        serde_json::to_value(&selected.inventory).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&original).unwrap(),
        serde_json::to_value(
            freeze_source_with_inputs(&capture, &source, &ContractInputs::default()).unwrap()
        )
        .unwrap()
    );
}

#[test]
fn invalid_declared_input_cannot_be_refrozen() {
    assert!(
        freeze_source_with_inputs(
            &Digest::of(b"capture"),
            &source(),
            &ContractInputs {
                reference_rename: Some("\n".into())
            }
        )
        .is_err()
    );
}
