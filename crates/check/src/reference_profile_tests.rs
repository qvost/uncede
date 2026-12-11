//! Authored unit observations establish parser behavior, not native qualification.

use super::*;
use grist::{Column, ObservedDestination, ObservedTable};
use serde_json::Value;
use source::{
    FieldObservation, SourceData, SourceProperty, SourceRecord, SourceTable, SourceValue,
};

fn scalar(value: Value) -> FieldObservation {
    FieldObservation {
        value: Some(SourceValue::Scalar(value)),
        gap: None,
        partial_reference_members: None,
    }
}

fn record(source: &str, id: usize) -> RecordRef {
    RecordRef {
        data_source: source.into(),
        id: format!("r{id:02}"),
    }
}

fn property(id: &str, kind: &str, target: Option<&str>) -> SourceProperty {
    SourceProperty {
        id: id.into(),
        name: id.into(),
        kind: kind.into(),
        target: target.map(str::to_owned),
        expression: None,
    }
}

fn column(kind: &str) -> Column {
    Column {
        kind: kind.into(),
        is_formula: false,
        formula: String::new(),
    }
}

struct Fixture {
    source: SourceData,
    destination: ObservedDestination,
    candidate: CandidateManifest,
}

impl Fixture {
    fn new() -> Self {
        let people: BTreeMap<_, _> = (1..=27)
            .map(|i| {
                (
                    record("people", i).id,
                    SourceRecord {
                        fields: BTreeMap::from([
                            ("title".into(), scalar(json!("Acme"))),
                            ("code".into(), scalar(json!(i))),
                        ]),
                    },
                )
            })
            .collect();
        let projects: BTreeMap<_, _> = [0, 1, 2, 26]
            .into_iter()
            .map(|i| {
                (
                    record("projects", i).id,
                    SourceRecord {
                        fields: BTreeMap::from([
                            (
                                "members".into(),
                                FieldObservation {
                                    value: Some(SourceValue::References(
                                        (1..=i).map(|i| record("people", i)).collect(),
                                    )),
                                    gap: None,
                                    partial_reference_members: None,
                                },
                            ),
                            ("ordinary_null".into(), scalar(Value::Null)),
                        ]),
                    },
                )
            })
            .collect();
        let table = |properties, records| SourceTable {
            properties,
            records,
            schema_receipts: vec!["authored-before".into(), "authored-after".into()],
            enumeration_complete: true,
            ..Default::default()
        };
        let source = SourceData {
            manifest: serde_json::from_value(json!({"format_version":1,"origin":"synthetic","api_version":"controlled",
                "scope":{"instance":"authored RefList tests","data_sources":["people","projects"]},
                "interval":{"started_ms":0,"finished_ms":1},"observations":[],"limits":[],"assumptions":[],"parent":null})).unwrap(),
            gaps: vec![], tables: BTreeMap::from([
                ("people".into(), table(BTreeMap::from([("title".into(), property("title", "title", None)),
                    ("code".into(), property("code", "number", None))]), people)),
                ("projects".into(), table(BTreeMap::from([("members".into(), property("members", "relation", Some("people"))),
                    ("ordinary_null".into(), property("ordinary_null", "number", None))]), projects)),
            ]),
        };
        let mapping =
            |source: &str, target: &str, properties: &[&str], ids: Vec<usize>| TableMapping {
                source_data_source: source.into(),
                destination_table: target.into(),
                properties: properties
                    .iter()
                    .map(|p| PropertyMapping {
                        source_property: (*p).into(),
                        destination_column: (*p).into(),
                        disposition: Disposition::Native,
                    })
                    .collect(),
                rows: ids
                    .into_iter()
                    .map(|i| RowMapping {
                        source_record: record(source, i).id,
                        destination_row: 100 + i as i64,
                    })
                    .collect(),
            };
        let candidate = CandidateManifest {
            format_version: 1,
            capture: Digest::of(b"authored capture"),
            contract: Digest::of(b"authored contract"),
            plan: Digest::of(b"authored plan"),
            run_id: "test".into(),
            destination: DestinationIdentity {
                base_url: "http://127.0.0.1:9".into(),
                document_id: "unused".into(),
            },
            tables: vec![
                mapping("people", "People", &["title", "code"], (1..=27).collect()),
                mapping(
                    "projects",
                    "Projects",
                    &["members", "ordinary_null"],
                    vec![0, 1, 2, 26],
                ),
            ],
            created_ms: 0,
        };
        let destination = ObservedDestination {
            tables: BTreeMap::from([
                (
                    "People".into(),
                    ObservedTable {
                        columns: BTreeMap::from([
                            ("UncedeSourceId".into(), column("Text")),
                            ("title".into(), column("Text")),
                            ("code".into(), column("Numeric")),
                        ]),
                        rows: (1..=27)
                            .map(|i| {
                                (
                                    100 + i,
                                    BTreeMap::from([
                                        ("UncedeSourceId".into(), json!(format!("r{i:02}"))),
                                        ("title".into(), json!("Acme")),
                                        ("code".into(), json!(i)),
                                    ]),
                                )
                            })
                            .collect(),
                    },
                ),
                (
                    "Projects".into(),
                    ObservedTable {
                        columns: BTreeMap::from([
                            ("UncedeSourceId".into(), column("Text")),
                            ("members".into(), column("RefList:People")),
                            ("ordinary_null".into(), column("Numeric")),
                        ]),
                        rows: [0, 1, 2, 26]
                            .into_iter()
                            .map(|i| {
                                (
                                    100 + i,
                                    BTreeMap::from([
                                        ("UncedeSourceId".into(), json!(format!("r{i:02}"))),
                                        ("ordinary_null".into(), Value::Null),
                                        (
                                            "members".into(),
                                            json!([
                                                "r",
                                                "People",
                                                (1..=i).map(|i| 100 + i).collect::<Vec<_>>()
                                            ]),
                                        ),
                                    ]),
                                )
                            })
                            .collect(),
                    },
                ),
            ]),
            unavailable: BTreeMap::new(),
            state_before: Some("1:stable".into()),
            state_after: Some("1:stable".into()),
            access_equal: true,
            owner_only: Ok(()),
            receipts: vec![],
        };
        Self {
            source,
            destination,
            candidate,
        }
    }

    fn status(&self, count: usize, property: &str, profile: BehaviorProfile) -> FindingStatus {
        let map = Correspondence::validate_with_profile(
            &self.source,
            &self.candidate,
            &self.destination,
            profile,
        );
        compare_snapshot(
            &Query::Field {
                record: record("projects", count),
                property: property.into(),
            },
            &self.source,
            &self.destination,
            &map,
        )
        .0
    }
}

#[test]
fn expanded_profile_checks_empty_single_multi_and_paginated_size_membership() {
    let fixture = Fixture::new();
    let map = Correspondence::validate_with_profile(
        &fixture.source,
        &fixture.candidate,
        &fixture.destination,
        BehaviorProfile::RefListV1,
    );
    assert!(map.identity_valid);
    for count in [0, 1, 2, 26] {
        assert_eq!(
            fixture.status(count, "members", BehaviorProfile::RefListV1),
            FindingStatus::Matched
        );
        assert_eq!(
            fixture.status(count, "ordinary_null", BehaviorProfile::RefListV1),
            FindingStatus::Matched
        );
    }
    assert_eq!(
        fixture.status(2, "members", BehaviorProfile::LegacyV0),
        FindingStatus::Unresolved
    );
}

#[test]
fn empty_reflist_requires_the_declared_table_and_native_column_kind() {
    let mut fixture = Fixture::new();
    for kind in ["RefList:Other", "Ref:People", "Text", "Any"] {
        fixture
            .destination
            .tables
            .get_mut("Projects")
            .unwrap()
            .columns
            .get_mut("members")
            .unwrap()
            .kind = kind.into();
        assert_eq!(
            fixture.status(0, "members", BehaviorProfile::RefListV1),
            FindingStatus::Changed,
            "{kind}"
        );
    }
    fixture
        .destination
        .tables
        .get_mut("Projects")
        .unwrap()
        .columns
        .get_mut("members")
        .unwrap()
        .kind = "RefList:People".into();
    let target = fixture.source.tables.get_mut("people").unwrap();
    target.schema_receipts.clear();
    target.enumeration_complete = false;
    target
        .gaps
        .push("selected linked source schema could not be observed".into());
    assert_eq!(
        fixture.status(0, "members", BehaviorProfile::RefListV1),
        FindingStatus::Unresolved
    );
}

#[test]
fn reflist_cannot_match_a_swapped_bijection_followed_by_the_destination_relation() {
    let mut fixture = Fixture::new();
    fixture.candidate.tables[0].rows[0].destination_row = 102;
    fixture.candidate.tables[0].rows[1].destination_row = 101;
    fixture
        .destination
        .tables
        .get_mut("Projects")
        .unwrap()
        .rows
        .get_mut(&101)
        .unwrap()
        .insert("members".into(), json!(["r", "People", [102]]));
    let map = Correspondence::validate_with_profile(
        &fixture.source,
        &fixture.candidate,
        &fixture.destination,
        BehaviorProfile::RefListV1,
    );
    assert!(!map.identity_valid);
    assert_eq!(
        fixture.status(1, "members", BehaviorProfile::RefListV1),
        FindingStatus::Changed
    );
}

#[test]
fn reflist_requires_observed_target_identity_metadata_even_when_the_relation_or_table_is_empty() {
    for corruption in [
        "missing_column",
        "kind",
        "formula",
        "formula_text",
        "missing_value",
        "conflicting_value",
        "reserved_mapping",
    ] {
        let mut fixture = Fixture::new();
        let target = fixture.destination.tables.get_mut("People").unwrap();
        match corruption {
            "missing_column" => {
                target.columns.remove("UncedeSourceId");
            }
            "kind" => target.columns.get_mut("UncedeSourceId").unwrap().kind = "Any".into(),
            "formula" => target.columns.get_mut("UncedeSourceId").unwrap().is_formula = true,
            "formula_text" => {
                target.columns.get_mut("UncedeSourceId").unwrap().formula = "$title".into()
            }
            "missing_value" => {
                target.rows.get_mut(&101).unwrap().remove("UncedeSourceId");
            }
            "conflicting_value" => {
                target
                    .rows
                    .get_mut(&101)
                    .unwrap()
                    .insert("UncedeSourceId".into(), json!("r02"));
            }
            "reserved_mapping" => {
                fixture.candidate.tables[0].properties[0].destination_column =
                    "UncedeSourceId".into()
            }
            _ => unreachable!(),
        }
        for count in [0, 1, 2, 26] {
            assert_eq!(
                fixture.status(count, "members", BehaviorProfile::RefListV1),
                FindingStatus::Changed,
                "{corruption}/{count}"
            );
        }
    }
    let mut fixture = Fixture::new();
    fixture
        .source
        .tables
        .get_mut("people")
        .unwrap()
        .records
        .clear();
    fixture.candidate.tables[0].rows.clear();
    fixture
        .destination
        .tables
        .get_mut("People")
        .unwrap()
        .rows
        .clear();
    assert_eq!(
        fixture.status(0, "members", BehaviorProfile::RefListV1),
        FindingStatus::Matched
    );
    fixture
        .destination
        .tables
        .get_mut("People")
        .unwrap()
        .columns
        .remove("UncedeSourceId");
    assert_eq!(
        fixture.status(0, "members", BehaviorProfile::RefListV1),
        FindingStatus::Changed
    );
    fixture.destination.tables.remove("People");
    fixture.destination.unavailable.insert(
        "People".into(),
        "destination identity read is unavailable".into(),
    );
    assert_eq!(
        fixture.status(0, "members", BehaviorProfile::RefListV1),
        FindingStatus::Unresolved
    );
}

#[test]
fn list_counterfeits_and_wrong_identities_do_not_normalize_to_matches() {
    let mut fixture = Fixture::new();
    for bad in [
        json!(["r", "People", [101]]),
        json!(["r", "People", [101, 103]]),
        json!(["L", 101, 102, 102]),
        json!(["L", 101, 102.5]),
        json!(["L", true, 102]),
        json!(["C"]),
        json!(["E", "hidden"]),
        json!("Acme, Acme"),
        json!(["L", 101, 0]),
    ] {
        fixture
            .destination
            .tables
            .get_mut("Projects")
            .unwrap()
            .rows
            .get_mut(&102)
            .unwrap()
            .insert("members".into(), bad.clone());
        assert_eq!(
            fixture.status(2, "members", BehaviorProfile::RefListV1),
            FindingStatus::Changed,
            "{bad}"
        );
    }
    fixture
        .destination
        .tables
        .get_mut("Projects")
        .unwrap()
        .rows
        .get_mut(&102)
        .unwrap()
        .insert("members".into(), json!(["r", "People", [102, 101]]));
    assert_eq!(
        fixture.status(2, "members", BehaviorProfile::RefListV1),
        FindingStatus::Matched
    );
    assert_eq!(
        references::write_back(&json!(["r", "People", [102, 101]]), "People").unwrap(),
        json!(["L", 102, 101])
    );
}

#[test]
fn v1_freezes_contract_bound_rename_and_complete_membership_steps() {
    let fixture = Fixture::new();
    let contract = freeze_source_profile(
        &fixture.candidate.capture,
        &fixture.source,
        BehaviorProfile::RefListV1,
    );
    let trace = contract
        .obligations
        .iter()
        .find(|o| o.id == "membership:projects:r26:members")
        .unwrap();
    let Scenario::EditTrace { steps } = &trace.scenario else {
        panic!()
    };
    let cardinalities: Vec<_> = steps
        .iter()
        .filter_map(|s| match s {
            TraceStep::Edit {
                edit: Edit::SetReferences { targets, .. },
            } => Some(targets.len()),
            _ => None,
        })
        .collect();
    assert_eq!(cardinalities, [25, 26, 0]);
    assert!(
        contract
            .obligations
            .iter()
            .any(|o| o.id == "rename:projects:r26:members")
    );
    let empty = contract
        .obligations
        .iter()
        .find(|o| o.id == "membership:projects:r00:members")
        .unwrap();
    let Scenario::EditTrace { steps } = &empty.scenario else {
        panic!()
    };
    assert!(
        matches!(&steps[0], TraceStep::Edit { edit: Edit::SetReferences { targets, .. } } if targets.len() == 1)
    );
}

#[test]
fn unsupported_properties_remain_gaps_without_disabling_supported_identity_probes() {
    let mut fixture = Fixture::new();
    let projects = fixture.source.tables.get_mut("projects").unwrap();
    projects.properties.insert(
        "unsupported".into(),
        property("unsupported", "rollup", None),
    );
    for row in projects.records.values_mut() {
        row.fields.insert(
            "unsupported".into(),
            FieldObservation {
                value: None,
                gap: Some("unsupported property family: rollup".into()),
                partial_reference_members: None,
            },
        );
    }
    fixture.candidate.tables[1]
        .properties
        .push(PropertyMapping {
            source_property: "unsupported".into(),
            destination_column: "unsupported".into(),
            disposition: Disposition::Omitted {
                reason: "unsupported rollup".into(),
            },
        });
    let map = Correspondence::validate_with_profile(
        &fixture.source,
        &fixture.candidate,
        &fixture.destination,
        BehaviorProfile::RefListV1,
    );
    assert!(map.identity_valid);
    assert_eq!(
        fixture.status(2, "unsupported", BehaviorProfile::RefListV1),
        FindingStatus::Unresolved
    );
    let contract = freeze_source_profile(
        &fixture.candidate.capture,
        &fixture.source,
        BehaviorProfile::RefListV1,
    );
    assert!(
        contract
            .obligations
            .iter()
            .filter(|o| o.id.ends_with(":unsupported"))
            .all(|o| !o.required)
    );
    fixture
        .destination
        .tables
        .get_mut("Projects")
        .unwrap()
        .rows
        .get_mut(&102)
        .unwrap()
        .insert("UncedeSourceId".into(), json!("r01"));
    let map = Correspondence::validate_with_profile(
        &fixture.source,
        &fixture.candidate,
        &fixture.destination,
        BehaviorProfile::RefListV1,
    );
    assert!(!map.identity_valid);
    assert_eq!(
        check_capability(
            "identity_coverage",
            Some("projects"),
            None,
            &fixture.source,
            &fixture.destination,
            &map
        )
        .0,
        FindingStatus::Changed
    );
}

#[test]
fn trace_applicability_requires_exact_contract_and_steps_under_the_expanded_profile() {
    let mut fixture = Fixture::new();
    fixture.source.manifest.origin = EvidenceOrigin::Native;
    let path = std::env::temp_dir().join(format!(
        "uncede-profile-binding-{}-{}",
        std::process::id(),
        now_ms()
    ));
    let store = ObjectStore::new(&path);
    let steps = vec![TraceStep::Query {
        query: Query::Reference {
            record: record("projects", 2),
            property: "members".into(),
        },
    }];
    let obligation = Obligation {
        id: "contract-bound-membership".into(),
        required: true,
        evidence: EvidenceRequirement::NativeTrace,
        scenario: Scenario::EditTrace {
            steps: steps.clone(),
        },
    };
    let contract = BehaviorContract {
        format_version: FORMAT_VERSION,
        capture: fixture.candidate.capture.clone(),
        behavior_profile: BehaviorProfile::RefListV1,
        inventory: vec![],
        inputs: Default::default(),
        obligations: vec![obligation.clone()],
    };
    fixture.candidate.contract = store.put_json(&contract).unwrap();
    let trace = SourceTraceEvidence { format_version: FORMAT_VERSION, capture: fixture.candidate.capture.clone(),
        contract: Some(fixture.candidate.contract.clone()), origin: EvidenceOrigin::Native,
        obligation: obligation.id.clone(), steps: steps.clone(), assumptions: vec!["Authored unit receipt input, no qualification claim".into()],
        observations: vec![ObservationReceipt { id: "membership-query".into(), observed_ms: 2,
            kind: ObservationKind::SourceTrace { trace: obligation.id.clone(), step: 0 },
            request: RequestReceipt { method: "GET".into(), path: "/v1/pages/r02/properties/members".into(),
                headers: BTreeMap::from([("Notion-Version".into(), fixture.source.manifest.api_version.clone())]),
                query: BTreeMap::from([("page_size".into(), vec!["25".into()])]), body: None },
            response: ResponseReceipt { status: 200, headers: BTreeMap::new(), body: store.put_json(&json!({"object":"list","has_more":false,
                "next_cursor":null,"results":[{"id":"members","type":"relation","relation":{"id":"r01"}},
                {"id":"members","type":"relation","relation":{"id":"r02"}}]})).unwrap() },
            enumeration: Some(EnumerationReceipt { series: "membership".into(), ordinal: 0, has_more: false, next_receipt: None }), transformations: vec![] }] };
    let connection = GristReadConnection::new("http://127.0.0.1:9", None).unwrap();
    let map = Correspondence::validate_with_profile(
        &fixture.source,
        &fixture.candidate,
        &fixture.destination,
        BehaviorProfile::RefListV1,
    );
    assert!(map.identity_valid);
    for corruption in 0..4 {
        let mut current = trace.clone();
        match corruption {
            0 => {}
            1 => current.contract = None,
            2 => current.contract = Some(Digest::of(b"another profile-bound contract")),
            3 => {
                current.steps[0] = TraceStep::Query {
                    query: Query::Reference {
                        record: record("projects", 1),
                        property: "members".into(),
                    },
                }
            }
            _ => unreachable!(),
        }
        let root = store.put_json(&current).unwrap();
        let traces = [current];
        let request = EvaluateRequest {
            store: &store,
            capture: &fixture.candidate.capture,
            contract: &contract,
            candidate: &fixture.candidate,
            connection: &connection,
            source_traces: &traces,
            destination_probe: None,
        };
        let (status, detail, evidence) = check_trace(
            &obligation,
            &steps,
            &fixture.source,
            &fixture.destination,
            &map,
            &request,
        );
        assert_eq!(status, FindingStatus::Unresolved);
        assert_eq!(
            evidence.contains(&root),
            corruption == 0,
            "corruption {corruption}: {detail}"
        );
        assert_eq!(
            detail.contains("applicable source evidence exists"),
            corruption == 0,
            "corruption {corruption}: {detail}"
        );
    }
    std::fs::remove_dir_all(path).unwrap();
}
