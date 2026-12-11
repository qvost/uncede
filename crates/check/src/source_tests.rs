//! Controlled receipt admission tests. Native labels here are test inputs.

use super::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    path: PathBuf,
    store: ObjectStore,
    source: SourceData,
    trace: SourceTraceEvidence,
}

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "uncede-trace-control-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let store = ObjectStore::new(&path);
        let manifest = CaptureManifest {
            format_version: FORMAT_VERSION,
            origin: EvidenceOrigin::Native,
            api_version: "2026-12-01".into(),
            scope: SourceScope {
                instance: "controlled unit inputs".into(),
                data_sources: vec!["tasks".into(), "customers".into()],
            },
            interval: ObservationInterval {
                started_ms: 1,
                finished_ms: 2,
            },
            observations: vec![],
            limits: vec![],
            assumptions: vec![],
            parent: None,
        };
        let property = |id: &str, name: &str, kind: &str, target: Option<&str>| SourceProperty {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            target: target.map(str::to_owned),
            expression: None,
        };
        let source = SourceData {
            manifest: manifest.clone(),
            gaps: vec![],
            tables: BTreeMap::from([
                (
                    "tasks".into(),
                    SourceTable {
                        properties: BTreeMap::from([
                            (
                                "estimate".into(),
                                property("estimate", "Estimate", "number", None),
                            ),
                            (
                                "double".into(),
                                property("double", "Double", "formula", None),
                            ),
                            (
                                "customer".into(),
                                property("customer", "Customer", "relation", Some("customers")),
                            ),
                        ]),
                        records: BTreeMap::from([("T1".into(), SourceRecord::default())]),
                        ..Default::default()
                    },
                ),
                (
                    "customers".into(),
                    SourceTable {
                        properties: BTreeMap::from([(
                            "title".into(),
                            property("title", "Name", "title", None),
                        )]),
                        records: BTreeMap::from([
                            ("C1".into(), SourceRecord::default()),
                            ("C2".into(), SourceRecord::default()),
                        ]),
                        ..Default::default()
                    },
                ),
            ]),
        };
        let obligation = "edits:tasks:T1:double";
        let trace = SourceTraceEvidence {
            format_version: FORMAT_VERSION,
            capture: store.put_json(&manifest).unwrap(),
            contract: None,
            origin: EvidenceOrigin::Native,
            obligation: obligation.into(),
            assumptions: vec!["controlled receipt admission input".into()],
            steps: vec![
                TraceStep::Edit {
                    edit: Edit::SetField {
                        record: record("tasks", "T1"),
                        property: "estimate".into(),
                        value: json!(7),
                    },
                },
                TraceStep::Query {
                    query: Query::Field {
                        record: record("tasks", "T1"),
                        property: "double".into(),
                    },
                },
            ],
            observations: vec![
                observed(
                    &store,
                    obligation,
                    0,
                    "PATCH",
                    "/v1/pages/T1",
                    Some(json!({"properties":{"estimate":{"number":7}}})),
                    json!({"id":"T1","parent":{"data_source_id":"tasks"},"properties":{"Estimate":{"id":"estimate","type":"number","number":7}}}),
                ),
                observed(
                    &store,
                    obligation,
                    1,
                    "GET",
                    "/v1/pages/T1/properties/double",
                    None,
                    json!({"id":"double","type":"formula","formula":{"type":"number","number":14}}),
                ),
            ],
        };
        Self {
            path,
            store,
            source,
            trace,
        }
    }

    fn reference(&mut self) {
        self.trace.steps = vec![
            TraceStep::Edit {
                edit: Edit::SetReference {
                    record: record("tasks", "T1"),
                    property: "customer".into(),
                    target: Some(record("customers", "C2")),
                },
            },
            TraceStep::Query {
                query: Query::Reference {
                    record: record("tasks", "T1"),
                    property: "customer".into(),
                },
            },
        ];
        self.trace.observations = vec![
            observed(
                &self.store,
                &self.trace.obligation,
                0,
                "PATCH",
                "/v1/pages/T1",
                Some(json!({"properties":{"Customer":{"relation":[{"id":"C2"}]}}})),
                json!({"id":"T1","parent":{"data_source_id":"tasks"},"properties":{"Customer":{"id":"customer","type":"relation","relation":[{"id":"C2"}],"has_more":false}}}),
            ),
            observed(
                &self.store,
                &self.trace.obligation,
                1,
                "GET",
                "/v1/pages/T1/properties/customer",
                None,
                json!({"object":"list","has_more":false,"results":[{"id":"customer","type":"relation","relation":{"id":"C2"}}]}),
            ),
        ];
    }

    fn rejects(&self, trace: &SourceTraceEvidence, cause: &str) {
        let error = native_trace_queries(&self.store, &self.source, trace)
            .unwrap_err()
            .to_string();
        assert!(error.contains(cause), "{error} does not identify {cause}");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn record(data_source: &str, id: &str) -> RecordRef {
    RecordRef {
        data_source: data_source.into(),
        id: id.into(),
    }
}

fn observed(
    store: &ObjectStore,
    trace: &str,
    step: usize,
    method: &str,
    path: &str,
    body: Option<Value>,
    response: Value,
) -> ObservationReceipt {
    ObservationReceipt {
        id: format!("step-{step}"),
        kind: ObservationKind::SourceTrace {
            trace: trace.into(),
            step,
        },
        observed_ms: 3 + step as u64,
        request: RequestReceipt {
            method: method.into(),
            path: path.into(),
            headers: BTreeMap::from([("Notion-Version".into(), "2026-12-01".into())]),
            query: BTreeMap::new(),
            body,
        },
        response: ResponseReceipt {
            status: 200,
            headers: BTreeMap::new(),
            body: store.put_json(&response).unwrap(),
        },
        enumeration: None,
        transformations: vec![],
    }
}

#[test]
fn native_trace_admission_reads_literal_receipts_and_rejects_different_requests() {
    let fixture = Fixture::new();
    let values = native_trace_queries(&fixture.store, &fixture.source, &fixture.trace).unwrap();
    assert!(matches!(&values[..], [SourceValue::Scalar(value)] if same_scalar(value, &json!(14))));
    let mut trace = fixture.trace.clone();
    trace.observations[0].request.body = Some(json!({"properties":{"estimate":{"number":3}}}));
    fixture.rejects(&trace, "request payload differs");
    trace.observations[0].request.body = Some(json!({"properties":{"double":{"number":7}}}));
    fixture.rejects(&trace, "different or ambiguous property");
    trace.observations[0].request.body =
        Some(json!({"properties":{"estimate":{"number":7},"double":{"number":14}}}));
    fixture.rejects(&trace, "exactly its declared property");
    trace.observations[0].request.body =
        Some(json!({"properties":{"estimate":{"number":7}},"archived":true}));
    fixture.rejects(&trace, "undeclared effects");
}

#[test]
fn native_trace_admission_binds_version_time_kind_indices_and_captured_records() {
    let fixture = Fixture::new();
    let mut trace = fixture.trace.clone();
    trace.observations[1]
        .request
        .headers
        .insert("Notion-Version".into(), "2022-06-28".into());
    fixture.rejects(&trace, "version does not match");
    trace = fixture.trace.clone();
    trace.observations[1].observed_ms = 2;
    fixture.rejects(&trace, "not monotonic");
    trace = fixture.trace.clone();
    trace.observations[0].kind = ObservationKind::SourceTrace {
        trace: "unrelated".into(),
        step: 0,
    };
    fixture.rejects(&trace, "trace/step binding");
    trace = fixture.trace.clone();
    trace.observations[1].kind = trace.observations[0].kind.clone();
    fixture.rejects(&trace, "trace/step binding");
    trace = fixture.trace.clone();
    trace.observations[1].id = trace.observations[0].id.clone();
    fixture.rejects(&trace, "IDs are empty or duplicate");
    trace = fixture.trace.clone();
    trace.observations[1].kind = ObservationKind::Rows {
        data_source: "tasks".into(),
    };
    fixture.rejects(&trace, "wrong observation kind");
    trace = fixture.trace.clone();
    if let TraceStep::Edit {
        edit: Edit::SetField { record, .. },
    } = &mut trace.steps[0]
    {
        record.id = "uncaptured".into();
    }
    fixture.rejects(&trace, "not captured");
    trace = fixture.trace.clone();
    if let TraceStep::Query {
        query: Query::Field { record, .. },
    } = &mut trace.steps[1]
    {
        record.data_source = "unselected".into();
    }
    fixture.rejects(&trace, "outside selected source scope");
}

#[test]
fn native_relation_trace_requires_exact_declared_target_and_captured_target_scope() {
    let mut fixture = Fixture::new();
    fixture.reference();
    assert!(native_trace_queries(&fixture.store, &fixture.source, &fixture.trace).is_ok());
    let mut trace = fixture.trace.clone();
    trace.observations[0].request.body =
        Some(json!({"properties":{"customer":{"relation":[{"id":"C1"}]}}}));
    fixture.rejects(&trace, "request payload differs");
    trace = fixture.trace.clone();
    if let TraceStep::Edit {
        edit: Edit::SetReference {
            target: Some(target),
            ..
        },
    } = &mut trace.steps[0]
    {
        target.id = "uncaptured".into();
    }
    fixture.rejects(&trace, "not captured");
    trace = fixture.trace.clone();
    if let TraceStep::Edit {
        edit: Edit::SetReference {
            target: Some(target),
            ..
        },
    } = &mut trace.steps[0]
    {
        target.data_source = "tasks".into();
    }
    fixture.rejects(&trace, "different source data source");
}

#[test]
fn materialized_formula_query_is_disproved_even_when_a_later_query_is_plain_data() {
    use crate::grist::{Column, ObservedDestination, ObservedTable};
    use crate::{Correspondence, EvaluateRequest, FindingStatus, GristReadConnection};
    let fixture = Fixture::new();
    let mapping = TableMapping {
        source_data_source: "tasks".into(),
        destination_table: "Tasks".into(),
        properties: vec![PropertyMapping {
            source_property: "double".into(),
            destination_column: "Double".into(),
            disposition: Disposition::Native,
        }],
        rows: vec![RowMapping {
            source_record: "T1".into(),
            destination_row: 1,
        }],
    };
    let destination = ObservedDestination {
        tables: BTreeMap::from([(
            "Tasks".into(),
            ObservedTable {
                columns: BTreeMap::from([(
                    "Double".into(),
                    Column {
                        kind: "Numeric".into(),
                        is_formula: false,
                        formula: String::new(),
                    },
                )]),
                rows: BTreeMap::new(),
            },
        )]),
        unavailable: BTreeMap::new(),
        state_before: Some("1:stable".into()),
        state_after: Some("1:stable".into()),
        access_equal: true,
        owner_only: Ok(()),
        receipts: vec![],
    };
    let candidate = CandidateManifest {
        format_version: FORMAT_VERSION,
        capture: fixture.trace.capture.clone(),
        contract: Digest::of(b"contract"),
        plan: Digest::of(b"plan"),
        run_id: "controlled".into(),
        destination: DestinationIdentity {
            base_url: "http://127.0.0.1:9".into(),
            document_id: "unused".into(),
        },
        tables: vec![mapping],
        created_ms: 0,
    };
    let map = Correspondence::validate(&fixture.source, &candidate, &destination);
    let contract = BehaviorContract {
        format_version: FORMAT_VERSION,
        capture: fixture.trace.capture.clone(),
        behavior_profile: BehaviorProfile::LegacyV0,
        obligations: vec![],
        inventory: vec![],
        inputs: Default::default(),
    };
    let connection = GristReadConnection::new("http://127.0.0.1:9", None).unwrap();
    let steps = vec![
        TraceStep::Query {
            query: Query::Field {
                record: record("tasks", "T1"),
                property: "double".into(),
            },
        },
        TraceStep::Query {
            query: Query::Field {
                record: record("tasks", "T1"),
                property: "estimate".into(),
            },
        },
    ];
    let obligation = Obligation {
        id: "controlled-mixed-query".into(),
        required: true,
        evidence: EvidenceRequirement::NativeTrace,
        scenario: Scenario::EditTrace {
            steps: steps.clone(),
        },
    };
    let request = EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.trace.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    };
    let (status, detail, _) = crate::check_trace(
        &obligation,
        &steps,
        &fixture.source,
        &destination,
        &map,
        &request,
    );
    assert_eq!(status, FindingStatus::Changed);
    assert!(detail.contains("materialized"));
}

#[test]
fn complete_relation_observations_and_partial_membership_must_agree() {
    for (inline_targets, inline_complete, property_targets, conflicted) in [
        (vec!["C2"], true, vec!["C2"], false),
        (vec!["C1"], true, vec!["C2"], true),
        (vec!["C1"], false, vec!["C2"], true),
        (vec!["C1"], false, vec!["C1", "C2"], false),
        (vec![], false, vec!["C2"], false),
        (vec!["C1"], true, vec!["C1", "C2"], true),
        (vec!["C1", "C2"], true, vec!["C1", "C2"], false),
        (vec!["C1", "C2"], false, vec!["C2"], true),
    ] {
        let fixture = Fixture::new();
        let mut manifest = fixture.source.manifest.clone();
        manifest.interval.finished_ms = 100;
        manifest.observations.clear();
        let mut add = |kind: ObservationKind, body: Value, enumerated: bool| {
            let index = manifest.observations.len();
            let (method, path, request_body) = match &kind {
                ObservationKind::Schema { data_source, .. } => {
                    ("GET", format!("/v1/data_sources/{data_source}"), None)
                }
                ObservationKind::Rows { data_source } => (
                    "POST",
                    format!("/v1/data_sources/{data_source}/query"),
                    Some(json!({"page_size":100})),
                ),
                ObservationKind::Property { page, property, .. } => (
                    "GET",
                    format!("/v1/pages/{page}/properties/{property}"),
                    None,
                ),
                _ => unreachable!(),
            };
            let mut receipt = observed(
                &fixture.store,
                "controlled-source-observations",
                index,
                method,
                &path,
                request_body,
                body,
            );
            receipt.kind = kind;
            receipt.enumeration = enumerated.then(|| EnumerationReceipt {
                series: format!("series-{index}"),
                ordinal: 0,
                has_more: false,
                next_receipt: None,
            });
            manifest.observations.push(receipt);
        };
        for phase in ["before", "after"] {
            for table in ["customers", "tasks"] {
                let properties = if table == "tasks" {
                    json!({"Customer":{"id":"customer","type":"relation","relation":{"data_source_id":"customers"}}})
                } else {
                    json!({})
                };
                add(
                    ObservationKind::Schema {
                        data_source: table.into(),
                        phase: phase.into(),
                    },
                    json!({"id":table,"properties":properties}),
                    false,
                );
            }
        }
        add(
            ObservationKind::Rows {
                data_source: "customers".into(),
            },
            json!({"has_more":false,"results":[
                {"id":"C1","parent":{"data_source_id":"customers"},"properties":{}},
                {"id":"C2","parent":{"data_source_id":"customers"},"properties":{}}
            ]}),
            true,
        );
        add(
            ObservationKind::Rows {
                data_source: "tasks".into(),
            },
            json!({"has_more":false,"results":[{"id":"T1","parent":{"data_source_id":"tasks"},"properties":{
                "Customer":{"id":"customer","type":"relation","has_more":!inline_complete,"relation":inline_targets.iter().map(|id| json!({"id":id})).collect::<Vec<_>>()}
            }}]}),
            true,
        );
        add(
            ObservationKind::Property {
                data_source: "tasks".into(),
                page: "T1".into(),
                property: "customer".into(),
            },
            json!({"object":"list","has_more":false,"results":property_targets.iter().map(|id| json!({"id":"customer","type":"relation","relation":{"id":id}})).collect::<Vec<_>>()}),
            true,
        );
        let capture = fixture.store.put_json(&manifest).unwrap();
        let source = SourceData::read(&fixture.store, &capture).unwrap();
        let contract = crate::freeze(&fixture.store, &capture).unwrap();
        let observed_multiplicity = inline_targets.len() > 1 || property_targets.len() > 1;
        assert_eq!(
            contract.inventory.iter().any(|item| {
                item.data_source == "tasks"
                    && item.property.as_deref() == Some("customer")
                    && item.feature == "multi_target_relation"
            }),
            observed_multiplicity,
            "multiplicity must survive property pagination and conflicting observations"
        );
        let field = &source.tables["tasks"].records["T1"].fields["customer"];
        if conflicted {
            assert!(field.value.is_none());
            assert!(
                source
                    .all_gaps()
                    .iter()
                    .any(|gap| gap.contains("observations disagree"))
            );
        } else {
            let Some(SourceValue::References(targets)) = &field.value else {
                panic!("complete property evidence should establish the relation");
            };
            assert_eq!(
                targets,
                &property_targets
                    .iter()
                    .map(|id| record("customers", id))
                    .collect::<Vec<_>>()
            );
            assert!(field.gap.is_none());
            assert!(source.all_gaps().is_empty());
        }
    }
}

#[test]
fn unfamiliar_capture_limit_codes_remain_required_observation_gaps() {
    let fixture = Fixture::new();
    let mut manifest = fixture.source.manifest.clone();
    manifest.limits.push(CaptureLimit {
        code: "future_observation_bound".into(),
        detail: "a required observation is unavailable".into(),
        observations: vec![],
    });
    let capture = fixture.store.put_json(&manifest).unwrap();
    let source = SourceData::read(&fixture.store, &capture).unwrap();
    assert_eq!(
        source.gaps,
        ["future_observation_bound: a required observation is unavailable"]
    );
    let contract = crate::freeze(&fixture.store, &capture).unwrap();
    assert!(
        contract
            .obligations
            .iter()
            .any(|obligation| obligation.id == "gap:0" && obligation.required)
    );
}

impl Fixture {
    fn paginated_references(&mut self) {
        let customers = self.source.tables.get_mut("customers").unwrap();
        for i in 3..=27 {
            customers
                .records
                .insert(format!("C{i}"), SourceRecord::default());
        }
        let targets: Vec<_> = (1..=26)
            .map(|i| record("customers", &format!("C{i}")))
            .collect();
        self.trace.contract = Some(Digest::of(b"authored v1 contract"));
        self.trace.steps = vec![
            TraceStep::Edit {
                edit: Edit::SetReferences {
                    record: record("tasks", "T1"),
                    property: "customer".into(),
                    targets,
                },
            },
            TraceStep::Query {
                query: Query::Reference {
                    record: record("tasks", "T1"),
                    property: "customer".into(),
                },
            },
        ];
        let requested: Vec<_> = (1..=26).map(|i| json!({"id":format!("C{i}")})).collect();
        let first = observed(
            &self.store,
            &self.trace.obligation,
            0,
            "PATCH",
            "/v1/pages/T1",
            Some(json!({"properties":{"customer":{"relation":requested}}})),
            json!({"object":"page","id":"T1","parent":{"data_source_id":"tasks"},"properties":{
                "Customer":{"id":"customer","type":"relation","has_more":true,"relation":&requested[..25]}
            }}),
        );
        self.trace.observations = vec![first];
        for step in [0, 1] {
            for page in 0..2 {
                let values: Vec<_> = (1 + page * 25..=(26.min((page + 1) * 25)))
                    .map(|i| json!({"id":"customer","type":"relation","relation":{"id":format!("C{i}")}})).collect();
                let mut receipt = observed(
                    &self.store,
                    &self.trace.obligation,
                    step,
                    "GET",
                    "/v1/pages/T1/properties/customer",
                    None,
                    json!({"object":"list","results":values,"has_more":page==0,"next_cursor":if page==0 {json!(format!("sha256:{}", Digest::of(b"authored opaque continuation")))} else {Value::Null}}),
                );
                receipt.id = format!("step{step}-page{page}");
                receipt.observed_ms = 4 + self.trace.observations.len() as u64;
                receipt
                    .request
                    .query
                    .insert("page_size".into(), vec!["25".into()]);
                if page == 1 {
                    receipt.request.query.insert(
                        "start_cursor".into(),
                        vec![format!(
                            "sha256:{}",
                            Digest::of(b"authored opaque continuation")
                        )],
                    );
                }
                receipt.enumeration = Some(EnumerationReceipt {
                    series: format!("step{step}"),
                    ordinal: page,
                    has_more: page == 0,
                    next_receipt: (page == 0).then(|| format!("step{step}-page1")),
                });
                self.trace.observations.push(receipt);
            }
        }
    }
}

#[test]
fn v1_native_trace_requires_original_complete_cursor_chains_after_edits_and_queries() {
    let mut fixture = Fixture::new();
    fixture.paginated_references();
    let read = |trace: &SourceTraceEvidence| {
        native_trace_queries_with_profile(
            &fixture.store,
            &fixture.source,
            trace,
            BehaviorProfile::RefListV1,
        )
    };
    let values = read(&fixture.trace).unwrap();
    assert!(matches!(&values[..], [SourceValue::References(targets)] if targets.len() == 26));
    assert!(native_trace_queries(&fixture.store, &fixture.source, &fixture.trace).is_err());
    for corruption in 0..12 {
        let mut trace = fixture.trace.clone();
        match corruption {
            0 => {
                trace.observations.pop();
            }
            1 => {
                trace.observations[4]
                    .request
                    .query
                    .insert("start_cursor".into(), vec!["wrong".into()]);
            }
            2 => {
                trace.observations[1]
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .next_receipt = None;
            }
            3 => {
                trace.observations[2].enumeration.as_mut().unwrap().ordinal = 2;
            }
            4 => {
                trace.observations[3].request.path.push_str("-wrong");
            }
            5 => {
                trace.contract = None;
            }
            6 => {
                let mut body: Value = fixture
                    .store
                    .read_json(&trace.observations[4].response.body)
                    .unwrap();
                body["results"][0]["relation"]["id"] = json!("C1");
                trace.observations[4].response.body = fixture.store.put_json(&body).unwrap();
            }
            7 => {
                trace.observations[0].request.body.as_mut().unwrap()["properties"]["customer"]["relation"]
                    [0]["id"] = json!("C27");
            }
            8 => {
                trace.observations[4].kind = ObservationKind::SourceTrace {
                    trace: trace.obligation.clone(),
                    step: 0,
                };
            }
            9..=11 => {
                let mut body: Value = fixture
                    .store
                    .read_json(&trace.observations[0].response.body)
                    .unwrap();
                match corruption {
                    9 => {
                        body["object"] = json!("error");
                    }
                    10 => {
                        body["in_trash"] = json!(true);
                    }
                    11 => {
                        body["archived"] = json!(true);
                    }
                    _ => unreachable!(),
                }
                trace.observations[0].response.body = fixture.store.put_json(&body).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            read(&trace).is_err(),
            "corruption {corruption} was admitted"
        );
    }
}

#[test]
fn v1_native_trace_accepts_exact_cursor_header_transformation_and_keeps_chain_guards() {
    let mut fixture = Fixture::new();
    fixture.paginated_references();
    // Authored Native-branch inputs, not native service evidence or Capture answers.
    for receipt in &mut fixture.trace.observations[1..] {
        receipt
            .response
            .headers
            .insert("x-request-id".into(), "continuation=[REDACTED]; end".into());
        receipt.transformations = vec![
            "Response JSON re-encoded with named transport redactions; original byte equality is not claimed".into(),
            "Redacted continuation metadata from a response header".into(),
            "Opaque pagination cursors replaced by sha256 commitments; continuation bytes are not retained".into(),
        ];
    }
    let read = |trace: &SourceTraceEvidence| {
        native_trace_queries_with_profile(
            &fixture.store,
            &fixture.source,
            trace,
            BehaviorProfile::RefListV1,
        )
    };
    let expected: Vec<_> = (1..=26)
        .map(|i| record("customers", &format!("C{i}")))
        .collect();
    let values = read(&fixture.trace).unwrap();
    assert!(
        matches!(values.as_slice(), [SourceValue::References(targets)] if targets == &expected)
    );
    // Both the edit-confirmation chain and the declared-query chain stay strict.
    for first in [1, 3] {
        for unknown in [
            "unreviewed metadata transformation",
            "Redacted continuation metadata from a response header and normalized relation targets",
            "Redacted continuation metadata from an error message",
        ] {
            let mut trace = fixture.trace.clone();
            trace.observations[first]
                .transformations
                .push(unknown.into());
            assert!(
                read(&trace)
                    .unwrap_err()
                    .to_string()
                    .contains("unreviewed transformations")
            );
        }
        let mut trace = fixture.trace.clone();
        trace.observations[first + 1].request.query.insert(
            "start_cursor".into(),
            vec![format!("sha256:{}", Digest::of(b"different continuation"))],
        );
        assert!(
            read(&trace)
                .unwrap_err()
                .to_string()
                .contains("cursor request differs")
        );
        let mut trace = fixture.trace.clone();
        trace.observations[first].response.status = 429;
        assert!(read(&trace).is_err());
    }
}
