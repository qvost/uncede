//! Synthetic HTTP protocol tests. The fixture server is not a native Grist oracle.

#[path = "create_tests.rs"]
mod create_tests;

use super::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use uncede_artifact::{
    BehaviorContract, EvidenceOrigin, EvidenceRequirement, Obligation, ObservationInterval,
    ObservationKind, ObservationReceipt, Query, RecordRef, RequestReceipt, ResponseReceipt,
    Scenario, SourceScope,
};

struct Fixture {
    path: PathBuf,
    capture: Digest,
    contract: Digest,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn fixture() -> Fixture {
    let path = std::env::temp_dir().join(format!("uncede-migrate-{}", uuid::Uuid::new_v4()));
    let store = ObjectStore::new(&path);
    let specs = vec![
        (
            ObservationKind::Schema {
                data_source: "customers".into(),
                phase: "before".into(),
            },
            json!({"id":"customers","title":[{"plain_text":"Customers"}],"properties":{
                "Name":{"id":"name","name":"Name","type":"title","title":{}}
            }}),
        ),
        (
            ObservationKind::Schema {
                data_source: "tasks".into(),
                phase: "before".into(),
            },
            json!({"id":"tasks","title":[{"plain_text":"Tasks"}],"properties":{
                "Title":{"id":"title","name":"Title","type":"title","title":{}},
                "Estimate":{"id":"estimate","name":"Estimate","type":"number","number":{}},
                "Double":{"id":"double","name":"Double","type":"formula","formula":{"expression":"prop(\"Estimate\") * 2"}},
                "Customer":{"id":"customer","name":"Customer","type":"relation","relation":{"data_source_id":"customers"}}
            }}),
        ),
        (
            ObservationKind::Rows {
                data_source: "customers".into(),
            },
            json!({"has_more":false,"results":[
                {"id":"c1","parent":{"data_source_id":"customers"},"properties":{"Name":{"id":"name","type":"title","title":[{"plain_text":"Acme"}]}}},
                {"id":"c2","parent":{"data_source_id":"customers"},"properties":{"Name":{"id":"name","type":"title","title":[{"plain_text":"Acme"}]}}}
            ]}),
        ),
        (
            ObservationKind::Rows {
                data_source: "tasks".into(),
            },
            json!({"has_more":false,"results":[
                {"id":"t1","parent":{"data_source_id":"tasks"},"properties":{
                    "Title":{"id":"title","type":"title","title":[{"plain_text":"Task"}]},
                    "Estimate":{"id":"estimate","type":"number","number":3},
                    "Double":{"id":"double","type":"formula","formula":{"type":"number","number":6}},
                    "Customer":{"id":"customer","type":"relation","relation":[{"id":"c2"}],"has_more":false}
                }}
            ]}),
        ),
    ];
    let observations = specs
        .into_iter()
        .enumerate()
        .map(|(index, (kind, body))| ObservationReceipt {
            id: format!("obs{index}"),
            kind,
            observed_ms: index as u64,
            request: RequestReceipt {
                method: "GET".into(),
                path: "synthetic fixture".into(),
                headers: BTreeMap::new(),
                query: BTreeMap::new(),
                body: None,
            },
            response: ResponseReceipt {
                status: 200,
                headers: BTreeMap::new(),
                body: store.put_json(&body).unwrap(),
            },
            enumeration: None,
            transformations: Vec::new(),
        })
        .collect();
    let capture = store
        .put_json(&CaptureManifest {
            format_version: 1,
            origin: EvidenceOrigin::Synthetic,
            api_version: "2026-03-11".into(),
            scope: SourceScope {
                instance: "synthetic-instance".into(),
                data_sources: vec!["customers".into(), "tasks".into()],
            },
            interval: ObservationInterval {
                started_ms: 0,
                finished_ms: 4,
            },
            observations,
            limits: Vec::new(),
            assumptions: Vec::new(),
            parent: None,
        })
        .unwrap();
    let contract = store
        .put_json(&BehaviorContract {
            format_version: 1,
            capture: capture.clone(),
            behavior_profile: Default::default(),
            inputs: Default::default(),
            inventory: Vec::new(),
            obligations: vec![
                Obligation {
                    id: "task-reference".into(),
                    required: true,
                    evidence: EvidenceRequirement::CapturedReads,
                    scenario: Scenario::Snapshot {
                        query: Query::Reference {
                            record: RecordRef {
                                data_source: "tasks".into(),
                                id: "t1".into(),
                            },
                            property: "customer".into(),
                        },
                    },
                },
                Obligation {
                    id: "formula".into(),
                    required: true,
                    evidence: EvidenceRequirement::CapturedReads,
                    scenario: Scenario::Snapshot {
                        query: Query::Field {
                            record: RecordRef {
                                data_source: "tasks".into(),
                                id: "t1".into(),
                            },
                            property: "double".into(),
                        },
                    },
                },
            ],
        })
        .unwrap();
    Fixture {
        path,
        capture,
        contract,
    }
}

fn assessment(fixture: &Fixture) -> Assessment {
    assess(AssessRequest {
        capture_store: fixture.path.clone(),
        capture: fixture.capture.clone(),
        contract: fixture.contract.clone(),
        output: fixture.path.join("run"),
        materialize_unsupported_formulas: false,
    })
    .unwrap()
}

fn seal_capture(fixture: &mut Fixture, capture: &CaptureManifest) {
    let store = ObjectStore::new(&fixture.path);
    fixture.capture = store.put_json(capture).unwrap();
    let mut contract: BehaviorContract = store.read_json(&fixture.contract).unwrap();
    contract.capture = fixture.capture.clone();
    fixture.contract = store.put_json(&contract).unwrap();
}

#[test]
fn recovered_failed_attempts_remain_evidence_without_becoming_enumeration_pages() {
    let mut fixture = fixture();
    let store = ObjectStore::new(&fixture.path);
    let mut capture: CaptureManifest = store.read_json(&fixture.capture).unwrap();
    for observation in &mut capture.observations {
        if matches!(observation.kind, ObservationKind::Rows { .. }) {
            observation.enumeration = Some(uncede_artifact::EnumerationReceipt {
                series: observation.id.clone(),
                ordinal: 0,
                has_more: false,
                next_receipt: None,
            });
        }
    }
    let failed: Vec<_> = capture
        .observations
        .iter()
        .map(|observation| {
            let mut failed = observation.clone();
            failed.id.push_str("-retryable-failure");
            failed.response.status = 429;
            failed.response.body = store
                .put_json(&json!({"object":"error","code":"rate_limited"}))
                .unwrap();
            failed
        })
        .collect();
    capture.observations.splice(0..0, failed);
    seal_capture(&mut fixture, &capture);
    let result = assessment(&fixture);
    assert!(result.ready, "{:?}", result.blockers);
    let retained: CaptureManifest = ObjectStore::new(fixture.path.join("run"))
        .read_json(&fixture.capture)
        .unwrap();
    assert_eq!(
        retained
            .observations
            .iter()
            .filter(|r| r.response.status == 429)
            .count(),
        4
    );
}

#[test]
fn conflicting_complete_relation_observations_block_translation() {
    let mut fixture = fixture();
    let store = ObjectStore::new(&fixture.path);
    let mut capture: CaptureManifest = store.read_json(&fixture.capture).unwrap();
    let mut property = capture.observations[3].clone();
    property.id = "property-recheck".into();
    property.kind = ObservationKind::Property {
        data_source: "tasks".into(),
        page: "t1".into(),
        property: "customer".into(),
    };
    property.response.body = store
        .put_json(&json!({"has_more":false,"results":[{"type":"relation","relation":{"id":"c1"}}]}))
        .unwrap();
    capture.observations.push(property);
    seal_capture(&mut fixture, &capture);
    let result = assessment(&fixture);
    assert!(!result.ready);
    assert!(
        result.blockers.iter().any(|b| b.contains("conflict")),
        "{:?}",
        result.blockers
    );
}

#[test]
fn rounded_fractional_operands_do_not_enter_the_exact_integer_formula_domain() {
    let mut fixture = fixture();
    replace_observation(
        &mut fixture,
        |kind| matches!(kind,ObservationKind::Rows{data_source} if data_source=="tasks"),
        |body| {
            body["results"][0]["properties"]["Estimate"]["number"] =
                serde_json::from_str("3.0000000000000000001").unwrap()
        },
    );
    let result = assessment(&fixture);
    assert!(!result.ready);
    assert!(
        result
            .blockers
            .iter()
            .any(|b| b.contains("exact integer domain"))
    );
}

#[test]
fn frozen_contract_can_be_assessed_without_writing_the_source_store() {
    let fixture = fixture();
    let source = ObjectStore::new(&fixture.path);
    let contract: BehaviorContract = source.read_json(&fixture.contract).unwrap();
    fs::remove_file(
        fixture
            .path
            .join("objects")
            .join(fixture.contract.to_string()),
    )
    .unwrap();
    let before = fs::read_dir(fixture.path.join("objects")).unwrap().count();
    let result = assess_frozen(
        AssessRequest {
            capture_store: fixture.path.clone(),
            capture: fixture.capture.clone(),
            contract: fixture.contract.clone(),
            output: fixture.path.join("run"),
            materialize_unsupported_formulas: false,
        },
        &contract,
    )
    .unwrap();
    assert!(result.ready);
    assert_eq!(
        before,
        fs::read_dir(fixture.path.join("objects")).unwrap().count()
    );
    assert!(
        !fixture
            .path
            .join("objects")
            .join(fixture.contract.to_string())
            .exists()
    );
    assert!(
        ObjectStore::new(fixture.path.join("run"))
            .read_json::<BehaviorContract>(&fixture.contract)
            .is_ok()
    );
}

#[test]
fn portable_export_copies_bound_evidence_and_excludes_unreferenced_objects() {
    let fixture = fixture();
    let assessment = assessment(&fixture);
    let run = fixture.path.join("run");
    let source = ObjectStore::new(&run);
    let unrelated = source.put(b"unrelated retained object").unwrap();
    let document = source.put(b"native backup fixture bytes").unwrap();
    let state = source.put_json(&json!({"state":"observed"})).unwrap();
    let candidate = source
        .put_json(&CandidateManifest {
            format_version: 1,
            capture: fixture.capture.clone(),
            contract: fixture.contract.clone(),
            plan: assessment.plan.clone(),
            run_id: "fixture-run".into(),
            destination: DestinationIdentity {
                base_url: "http://127.0.0.1/".into(),
                document_id: "fixture-document".into(),
            },
            tables: Vec::new(),
            created_ms: 0,
        })
        .unwrap();
    let backup = source
        .put_json(&BackupManifest {
            format_version: 1,
            candidate: candidate.clone(),
            document_blob: document.clone(),
            destination_profile: "synthetic graph test".into(),
            created_ms: 0,
            evidence_roots: vec![
                fixture.capture.clone(),
                fixture.contract.clone(),
                assessment.plan.clone(),
                state.clone(),
            ],
        })
        .unwrap();
    let destination = ObjectStore::new(fixture.path.join("export"));
    let stats = export_backup_evidence(&source, &destination, &backup).unwrap();
    assert!(stats.objects >= 9);
    for digest in [
        &document,
        &state,
        &candidate,
        &backup,
        &fixture.capture,
        &fixture.contract,
        &assessment.plan,
    ] {
        assert!(destination.read(digest).is_ok());
    }
    assert!(destination.read(&unrelated).is_err());
    let capture: CaptureManifest = destination.read_json(&fixture.capture).unwrap();
    capture.validate(&destination).unwrap();
}

fn replace_observation(
    fixture: &mut Fixture,
    matches: impl Fn(&ObservationKind) -> bool,
    change: impl FnOnce(&mut Value),
) {
    let store = ObjectStore::new(&fixture.path);
    let mut capture: CaptureManifest = store.read_json(&fixture.capture).unwrap();
    let receipt = capture
        .observations
        .iter_mut()
        .find(|r| matches(&r.kind))
        .unwrap();
    let mut body: Value = store.read_json(&receipt.response.body).unwrap();
    change(&mut body);
    receipt.response.body = store.put_json(&body).unwrap();
    fixture.capture = store.put_json(&capture).unwrap();
    let mut contract: BehaviorContract = store.read_json(&fixture.contract).unwrap();
    contract.capture = fixture.capture.clone();
    fixture.contract = store.put_json(&contract).unwrap();
}

#[test]
fn unsupported_required_formula_needs_an_explicit_materialization_choice() {
    let mut fixture = fixture();
    replace_observation(
        &mut fixture,
        |kind| matches!(kind,ObservationKind::Schema{data_source,..} if data_source=="tasks"),
        |body| {
            body["properties"]["Double"]["formula"]["expression"] = json!("prop(\"Estimate\") + 2")
        },
    );
    let blocked = assessment(&fixture);
    assert!(!blocked.ready);
    assert!(
        blocked
            .blockers
            .iter()
            .any(|b| b.contains("unsupported formula"))
    );
    let result = assess(AssessRequest {
        capture_store: fixture.path.clone(),
        capture: fixture.capture.clone(),
        contract: fixture.contract.clone(),
        output: fixture.path.join("materialized"),
        materialize_unsupported_formulas: true,
    })
    .unwrap();
    assert!(result.ready);
    let plan = load_plan(&fixture.path.join("materialized"), &result.plan).unwrap();
    let property = plan.tables[1]
        .mapping
        .properties
        .iter()
        .find(|p| p.source_property == "double")
        .unwrap();
    assert!(matches!(
        property.disposition,
        uncede_artifact::Disposition::Materialized { .. }
    ));
    assert!(
        !plan.tables[1]
            .columns
            .iter()
            .any(|c| matches!(c.kind, ColumnKind::Double { .. }))
    );
}

#[test]
fn an_uncaptured_reference_target_blocks_required_identity_preservation() {
    let mut fixture = fixture();
    replace_observation(
        &mut fixture,
        |kind| matches!(kind,ObservationKind::Rows{data_source} if data_source=="tasks"),
        |body| {
            body["results"][0]["properties"]["Customer"]["relation"][0]["id"] =
                json!("missing-customer")
        },
    );
    let blocked = assessment(&fixture);
    assert!(!blocked.ready);
    assert!(
        blocked
            .blockers
            .iter()
            .any(|b| b.contains("unobserved or inaccessible"))
    );
}

#[test]
fn persisted_target_program_cannot_override_reconstructed_evidence() {
    let fixture = fixture();
    let result = assessment(&fixture);
    let mut plan = load_plan(&fixture.path.join("run"), &result.plan).unwrap();
    plan.tables[1]
        .columns
        .iter_mut()
        .find(|c| matches!(c.kind, ColumnKind::Double { .. }))
        .unwrap()
        .kind = ColumnKind::Text;
    let store = ObjectStore::new(fixture.path.join("run"));
    let changed = store.put_json(&plan).unwrap();
    assert!(load_plan(&fixture.path.join("run"), &changed).is_err());
}

#[test]
fn raw_evidence_lowering_keeps_duplicate_identities_and_exact_reference() {
    let fixture = fixture();
    let result = assessment(&fixture);
    assert!(result.ready, "{:?}", result.blockers);
    assert!(
        result
            .disclosures
            .iter()
            .any(|message| message == create::RECOVERY_PREMISE)
    );
    let plan = load_plan(&fixture.path.join("run"), &result.plan).unwrap();
    assert_eq!(plan.disclosures, result.disclosures);
    assert_eq!(plan.tables[0].mapping.rows.len(), 2);
    assert_eq!(plan.tables[0].mapping.rows[0].source_record, "c1");
    assert_eq!(plan.tables[0].mapping.rows[1].source_record, "c2");
    assert_eq!(
        plan.tables[1].rows[0].references.values().next(),
        Some(&json!(2))
    );
    assert!(
        plan.tables[1]
            .columns
            .iter()
            .any(|c| matches!(c.kind, ColumnKind::Double { .. }))
    );
}

#[derive(Clone, Copy)]
enum Fault {
    None,
    LoseCreation,
    LoseRowWrite,
    LoseApplyBeforeEffect,
    ConcurrentAfterRowWrite,
    ConcurrentBeforeReferenceWrite,
    ConcurrentDuringRefListInsert,
    ConcurrentBetweenEffects,
    OversizeNativePrecondition,
    RejectRefListPrecondition,
    ConflictingCreationMarker,
}

#[derive(Default)]
struct State {
    document: bool,
    create_calls: usize,
    apply_calls: usize,
    number: u64,
    tables: BTreeMap<String, FixtureTable>,
    private: bool,
    table_inventory_reads: usize,
    injected_owner_edit: bool,
    requests: usize,
    apply_bodies: Vec<Value>,
    create_body: Value,
    metadata: Value,
    workspace_org: i64,
    document_access: Option<Value>,
    alias_lookups: usize,
    change_head_on_inventory: bool,
    change_head_on_second_primary_read: bool,
    reassign_on_second_alias_lookup: bool,
    primary_reads: usize,
}

type FixtureTable = (
    BTreeMap<String, Value>,
    BTreeMap<i64, BTreeMap<String, Value>>,
);

fn pristine_columns() -> BTreeMap<String, Value> {
    ["A", "B", "C", "manualSort"]
        .into_iter()
        .map(|id| {
            (
                id.into(),
                json!({"label":id,"type":if id == "manualSort" {"ManualSortPos"} else {"Any"},
            "formula":"","isFormula":id != "manualSort"}),
            )
        })
        .collect()
}

struct Server {
    address: String,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn start(fault: Fault, private: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let state = Arc::new(Mutex::new(State {
            number: 1,
            private,
            workspace_org: 11,
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_state, thread_stop) = (state.clone(), stop.clone());
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                if thread_stop.load(Ordering::SeqCst) {
                    break;
                }
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let Some((method, path, body)) = read_request(&mut stream) else {
                    continue;
                };
                let mut state = thread_state.lock().unwrap();
                state.requests += 1;
                let mut status = 200;
                let access = if state.private {
                    json!({"maxInheritedRole":"owners","users":[{"id":7,"email":"owner@example.test","access":"owners","parentAccess":null}]})
                } else {
                    json!({"users":[{"id":7,"access":"owners"},{"id":8,"access":"viewers"}]})
                };
                let value = match (method.as_str(), path.as_str()) {
                    ("GET", "/api/profile/user") => {
                        json!({"id":7,"email":"owner@example.test","anonymous":false})
                    }
                    ("GET", "/api/workspaces/1/access") => access,
                    ("GET", "/api/workspaces/1") => {
                        json!({"id":1,"org":{"id":state.workspace_org}})
                    }
                    ("GET", "/api/docs/doc1/access") => {
                        if matches!(fault, Fault::ConcurrentBetweenEffects)
                            && state.apply_calls == 4
                            && !state.injected_owner_edit
                        {
                            state
                                .tables
                                .get_mut("Customers")
                                .unwrap()
                                .1
                                .get_mut(&1)
                                .unwrap()
                                .insert("P1".into(), json!("Owner edit between effects"));
                            state.number += 1;
                            state.injected_owner_edit = true;
                        }
                        state.document_access.clone().unwrap_or(access)
                    }
                    ("POST", "/api/workspaces/1/docs") => {
                        state.document = true;
                        state.create_calls += 1;
                        state.create_body = body.clone();
                        state.metadata = json!({"id":"doc1","name":body["name"],"urlId":body["urlId"],
                            "options":body["options"],"workspace":{"id":1,"org":{"id":state.workspace_org}}});
                        if matches!(fault, Fault::ConflictingCreationMarker) {
                            state.metadata["options"]["externalId"] = json!("conflicting");
                        }
                        state
                            .tables
                            .insert("Table1".into(), (pristine_columns(), BTreeMap::new()));
                        if matches!(fault, Fault::LoseCreation) {
                            continue;
                        }
                        json!("doc1")
                    }
                    ("GET", "/api/docs/doc1") => {
                        state.primary_reads += 1;
                        if state.change_head_on_second_primary_read && state.primary_reads == 2 {
                            state.number += 1;
                        }
                        state.metadata.clone()
                    }
                    ("GET", "/api/docs/doc1/states") => {
                        json!({"states":[{"n":state.number,"h":format!("hash{}",state.number)}]})
                    }
                    ("GET", "/api/docs/doc1/tables") => {
                        state.table_inventory_reads += 1;
                        if state.change_head_on_inventory {
                            state.number += 1;
                        }
                        json!({"tables":state.tables.keys().map(|id|json!({"id":id})).collect::<Vec<_>>()})
                    }
                    ("POST", "/api/docs/doc1/apply") => {
                        state.apply_calls += 1;
                        state.apply_bodies.push(body.clone());
                        let action = &body[0];
                        let rejected_reflist_precondition =
                            matches!(fault, Fault::RejectRefListPrecondition)
                                && action[0] == "BulkAddOrUpdateRecord"
                                && action[2].as_object().is_some_and(|require| {
                                    require.values().any(|values| {
                                        values.as_array().is_some_and(|rows| {
                                            rows.iter().any(|value| {
                                                value.as_array().is_some_and(|items| {
                                                    items.first().and_then(Value::as_str)
                                                        == Some("L")
                                                })
                                            })
                                        })
                                    })
                                });
                        if rejected_reflist_precondition {
                            status = 500;
                            json!({"error":"authored control: RefList equality predicate rejected"})
                        } else {
                            let is_customer_rows =
                                action[0] == "BulkAddRecord" && action[1] == "Customers";
                            if is_customer_rows && matches!(fault, Fault::LoseApplyBeforeEffect) {
                                let customer_apply_count = state
                                    .apply_bodies
                                    .iter()
                                    .filter(|body| {
                                        body[0][0] == "BulkAddRecord" && body[0][1] == "Customers"
                                    })
                                    .count();
                                if customer_apply_count == 1 {
                                    continue;
                                }
                            }
                            if matches!(fault, Fault::ConcurrentBeforeReferenceWrite)
                                && action[0] == "BulkAddOrUpdateRecord"
                            {
                                state
                                    .tables
                                    .get_mut("Tasks")
                                    .unwrap()
                                    .1
                                    .get_mut(&1)
                                    .unwrap()
                                    .insert("P1".into(), json!(1));
                                state.number += 1;
                            }
                            simulate_protocol_action(&mut state, action);
                            if matches!(fault, Fault::OversizeNativePrecondition)
                                && action[0] == "BulkAddRecord"
                                && action[1] == "Tasks"
                            {
                                state
                                    .tables
                                    .get_mut("Tasks")
                                    .unwrap()
                                    .1
                                    .get_mut(&1)
                                    .unwrap()
                                    .insert("manualSort".into(), json!("x".repeat(1024 * 1024)));
                            }
                            state.number += 1;
                            if matches!(fault, Fault::ConcurrentDuringRefListInsert)
                                && action[0] == "BulkAddRecord"
                                && action[1] == "Tasks"
                            {
                                let id = action[2][0].as_i64().unwrap();
                                state
                                    .tables
                                    .get_mut("Tasks")
                                    .unwrap()
                                    .1
                                    .get_mut(&id)
                                    .unwrap()
                                    .insert("P1".into(), json!(["L", 2]));
                                state.number += 1;
                            }
                            let is_customer_rows =
                                action[0] == "BulkAddRecord" && action[1] == "Customers";
                            if is_customer_rows
                                && matches!(
                                    fault,
                                    Fault::LoseRowWrite | Fault::ConcurrentAfterRowWrite
                                )
                            {
                                if matches!(fault, Fault::ConcurrentAfterRowWrite) {
                                    state
                                        .tables
                                        .get_mut("Customers")
                                        .unwrap()
                                        .1
                                        .get_mut(&1)
                                        .unwrap()
                                        .insert("P1".into(), json!("Owner edit"));
                                    state.number += 1;
                                }
                                continue;
                            }
                            json!({"actionNum":state.number,"actionHash":format!("hash{}",state.number),"retValues":[],"isModification":true})
                        }
                    }
                    _ => {
                        let segments: Vec<_> = path.split('/').collect();
                        if method == "GET"
                            && segments.len() == 4
                            && segments[1] == "api"
                            && segments[2] == "docs"
                            && state.create_body["urlId"].as_str() == Some(segments[3])
                        {
                            state.alias_lookups += 1;
                            if state.reassign_on_second_alias_lookup && state.alias_lookups == 2 {
                                state.metadata["id"] = json!("anotherPrimaryDocument");
                            }
                            if state.document {
                                state.metadata.clone()
                            } else {
                                status = 404;
                                json!({"error":"alias absent"})
                            }
                        } else if method == "GET"
                            && segments.len() == 7
                            && segments[1] == "api"
                            && segments[2] == "docs"
                            && segments[4] == "tables"
                        {
                            let (columns, rows) = state.tables.get(segments[5]).unwrap();
                            match segments[6] {
                                "columns" => {
                                    json!({"columns":columns.iter().map(|(id,fields)|json!({"id":id,"fields":fields})).collect::<Vec<_>>()})
                                }
                                "records" => {
                                    json!({"records":rows.iter().map(|(id,fields)|json!({"id":id,"fields":fields})).collect::<Vec<_>>()})
                                }
                                _ => {
                                    status = 404;
                                    json!({"error":"unknown fixture endpoint"})
                                }
                            }
                        } else {
                            status = 404;
                            json!({"error":"unknown fixture endpoint","path":path})
                        }
                    }
                };
                let bytes = serde_json::to_vec(&value).unwrap();
                write!(stream,"HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
                stream.write_all(&bytes).unwrap();
            }
        });
        Self {
            address,
            state,
            stop,
            thread: Some(thread),
        }
    }
    fn connection(&self) -> GristConnection {
        GristConnection::new(
            &format!("http://{}/", self.address),
            "synthetic-test-token".into(),
        )
        .unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.address);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String, Value)> {
    let mut bytes = Vec::new();
    let mut byte = [0];
    while !bytes.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        bytes.push(byte[0]);
        if bytes.len() > 65536 {
            return None;
        }
    }
    let headers = String::from_utf8(bytes).ok()?;
    let mut line = headers.lines().next()?.split_whitespace();
    let method = line.next()?.to_owned();
    let path = line.next()?.split('?').next()?.to_owned();
    let length = headers
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(str::trim)
                .and_then(|s| s.parse::<usize>().ok())
        })
        .unwrap_or(0);
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes).ok()?;
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).ok()?
    };
    Some((method, path, body))
}

fn simulate_protocol_action(state: &mut State, action: &Value) {
    let table = action[1].as_str().unwrap();
    match action[0].as_str().unwrap() {
        "BulkAddOrUpdateRecord" => {
            assert_eq!(action[4]["add"], false);
            assert_eq!(action[4]["on_many"], "none");
            let (_, rows) = state.tables.get_mut(table).unwrap();
            for (index, id) in action[2]["id"].as_array().unwrap().iter().enumerate() {
                let row = rows.get_mut(&id.as_i64().unwrap()).unwrap();
                let matches = action[2]
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(column, values)| {
                        column == "id" || row.get(column).is_some_and(|v| v == &values[index])
                    });
                if matches {
                    for (column, values) in action[3].as_object().unwrap() {
                        row.insert(column.clone(), values[index].clone());
                    }
                }
            }
        }
        "AddTable" => {
            let columns = action[2]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| (c["id"].as_str().unwrap().to_owned(), c.clone()))
                .collect();
            state
                .tables
                .insert(table.into(), (columns, BTreeMap::new()));
        }
        "AddColumn" => {
            state
                .tables
                .get_mut(table)
                .unwrap()
                .0
                .insert(action[2].as_str().unwrap().into(), action[3].clone());
        }
        "BulkAddRecord" | "BulkUpdateRecord" => {
            let (columns, rows) = state.tables.get_mut(table).unwrap();
            for (index, id) in action[2].as_array().unwrap().iter().enumerate() {
                let row = rows.entry(id.as_i64().unwrap()).or_default();
                for (column, values) in action[3].as_object().unwrap() {
                    row.insert(column.clone(), values[index].clone());
                }
                for (column, definition) in columns.iter() {
                    if definition["isFormula"] == true {
                        let operand = definition["formula"]
                            .as_str()
                            .unwrap()
                            .strip_prefix('$')
                            .unwrap()
                            .split_whitespace()
                            .next()
                            .unwrap();
                        row.insert(column.clone(), json!(row[operand].as_f64().unwrap() * 2.0));
                    }
                }
            }
        }
        other => panic!("unsupported synthetic protocol action {other}"),
    }
}

fn migrate(
    fixture: &Fixture,
    plan: &Digest,
    connection: &GristConnection,
) -> Result<CandidateResult> {
    migrate_candidate(MigrateRequest {
        run_dir: &fixture.path.join("run"),
        plan: plan.clone(),
        connection,
        workspace_id: 1,
    })
}

#[test]
fn only_current_process_verified_states_can_skip_a_redundant_full_scan() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::None, true);
    let connection = server.connection();
    let count = journal::effects(&load_plan(&fixture.path.join("run"), &plan).unwrap())
        .unwrap()
        .len();
    migrate(&fixture, &plan, &connection).unwrap();
    let reads = server.state.lock().unwrap().table_inventory_reads;
    assert_eq!(reads, count + 3);
    migrate(&fixture, &plan, &connection).unwrap();
    assert_eq!(
        server.state.lock().unwrap().table_inventory_reads,
        reads + 1
    );
}

#[test]
fn lost_request_before_apply_restarts_without_full_reobserve() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::LoseApplyBeforeEffect, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let reads_after_failure = server.state.lock().unwrap().table_inventory_reads;
    let candidate = migrate(&fixture, &plan, &connection).unwrap();
    let state = server.state.lock().unwrap();
    assert_eq!(candidate.candidate.tables[0].rows.len(), 2);
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.tables["Customers"].1.len(), 2);
    let customer_row_applies = state
        .apply_bodies
        .iter()
        .filter(|body| body[0][0] == "BulkAddRecord" && body[0][1] == "Customers")
        .count();
    assert_eq!(customer_row_applies, 2);
    // Stored before_state + unchanged head means restart skips the full observe
    // for the interrupted effect and only does head checks / post-apply observes.
    assert_eq!(state.table_inventory_reads, reads_after_failure + 3);
}

#[test]
fn history_change_between_effects_invalidates_current_process_state_reuse() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::ConcurrentBetweenEffects, true);
    let connection = server.connection();
    for _ in 0..2 {
        let error = migrate(&fixture, &plan, &connection)
            .unwrap_err()
            .to_string();
        assert!(error.contains("changed outside migration"), "{error}");
    }
    let state = server.state.lock().unwrap();
    assert_eq!(state.apply_calls, 4);
    assert_eq!(
        state.tables["Customers"].1[&1]["P1"],
        "Owner edit between effects"
    );
}

#[test]
fn lost_row_response_reconciles_without_duplicate_writes_after_restart() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::LoseRowWrite, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let candidate = migrate(&fixture, &plan, &connection).unwrap();
    assert_eq!(candidate.candidate.tables[0].rows.len(), 2);
    let repeated = migrate(&fixture, &plan, &connection).unwrap();
    assert_eq!(candidate.candidate_ref, repeated.candidate_ref);
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.apply_calls, 6);
    assert_eq!(state.tables["Customers"].1.len(), 2);
}

#[test]
fn lost_document_creation_response_recovers_the_same_document_without_another_post() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::LoseCreation, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let result = migrate(&fixture, &plan, &connection).unwrap();
    assert_eq!(result.candidate.destination.document_id, "doc1");
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.apply_calls, 6);
    assert!(state.alias_lookups >= 2);
}

#[test]
fn concurrent_edits_after_ambiguous_write_are_preserved_and_block_resume() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::ConcurrentAfterRowWrite, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let state = server.state.lock().unwrap();
    assert_eq!(state.apply_calls, 4);
    assert_eq!(state.tables["Customers"].1[&1]["P1"], "Owner edit");
}

#[test]
fn inherited_or_public_access_blocks_before_document_or_sensitive_writes() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::None, false);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 0);
    assert_eq!(state.apply_calls, 0);
}

#[test]
fn reference_preconditions_preserve_an_edit_between_observation_and_write() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::ConcurrentBeforeReferenceWrite, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let state = server.state.lock().unwrap();
    assert_eq!(state.tables["Tasks"].1[&1]["P1"], 1);
    assert_eq!(state.apply_calls, 6);
}

#[test]
fn native_backup_output_is_atomic_and_never_overwrites() {
    let directory = std::env::temp_dir().join(format!("uncede-publish-{}", uuid::Uuid::new_v4()));
    let path = directory.join("backup.grist");
    publish_new_file(&path, b"first").unwrap();
    assert!(publish_new_file(&path, b"second").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"first");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn destination_requests_respect_row_and_serialized_envelope_caps_with_restart() {
    for (count, width, expected_batches) in [(10_000, 1, 1), (10_001, 1, 2), (4, 350_000, 2)] {
        let mut fixture = fixture();
        let name = "x".repeat(width);
        replace_observation(
            &mut fixture,
            |kind| matches!(kind, ObservationKind::Rows { data_source } if data_source == "customers"),
            |body| {
                let template = body["results"][0].clone();
                body["results"] = Value::Array(
                    (1..=count)
                        .map(|index| {
                            let mut row = template.clone();
                            row["id"] = json!(format!("c{index}"));
                            row["properties"]["Name"]["title"][0]["plain_text"] = json!(name);
                            row
                        })
                        .collect(),
                );
            },
        );
        let assessed = assessment(&fixture);
        assert!(assessed.ready, "{:?}", assessed.blockers);
        let lose_response = count == 10_000;
        let server = Server::start(
            if lose_response {
                Fault::LoseRowWrite
            } else {
                Fault::None
            },
            true,
        );
        let connection = server.connection();
        if lose_response {
            assert!(migrate(&fixture, &assessed.plan, &connection).is_err());
        }
        migrate(&fixture, &assessed.plan, &connection).unwrap();
        let state = server.state.lock().unwrap();
        let inserts: Vec<_> = state
            .apply_bodies
            .iter()
            .filter(|body| body[0][0] == "BulkAddRecord" && body[0][1] == "Customers")
            .collect();
        assert_eq!(inserts.len(), expected_batches);
        let mut ids = BTreeSet::new();
        for body in &state.apply_bodies {
            assert!(serde_json::to_vec(body).unwrap().len() <= 1024 * 1024);
            if body[0][0] == "BulkAddRecord" {
                assert!(body[0][2].as_array().unwrap().len() <= 10_000);
            }
        }
        for body in inserts {
            for id in body[0][2].as_array().unwrap() {
                assert!(ids.insert(id.as_i64().unwrap()), "record was written twice");
            }
        }
        assert_eq!(ids.len(), count);
        assert_eq!(state.tables["Customers"].1.len(), count);
        assert!(
            state.tables["Customers"]
                .1
                .values()
                .all(|fields| fields["P1"] == name)
        );
    }
}

#[test]
fn conditional_reference_batches_keep_all_stable_targets_within_request_caps() {
    let mut fixture = fixture();
    replace_observation(
        &mut fixture,
        |kind| matches!(kind, ObservationKind::Rows { data_source } if data_source == "tasks"),
        |body| {
            let template = body["results"][0].clone();
            body["results"] = Value::Array(
                (1..=10_001)
                    .map(|index| {
                        let mut row = template.clone();
                        row["id"] = json!(format!("t{index}"));
                        row
                    })
                    .collect(),
            );
        },
    );
    let assessed = assessment(&fixture);
    assert!(assessed.ready, "{:?}", assessed.blockers);
    let server = Server::start(Fault::None, true);
    migrate(&fixture, &assessed.plan, &server.connection()).unwrap();
    let state = server.state.lock().unwrap();
    let mut ids = BTreeSet::new();
    let mut batches = 0;
    for body in &state.apply_bodies {
        assert!(serde_json::to_vec(body).unwrap().len() <= 1024 * 1024);
        if body[0][0] == "BulkAddOrUpdateRecord" {
            batches += 1;
            let rows = body[0][2]["id"].as_array().unwrap();
            assert!(rows.len() <= 10_000);
            assert_eq!(
                body[0][4],
                json!({"add": false, "update": true, "on_many": "none"})
            );
            for row in rows {
                assert!(ids.insert(row.as_i64().unwrap()));
            }
        }
    }
    assert!(batches >= 2);
    assert_eq!(ids.len(), 10_001);
    assert_eq!(state.tables["Tasks"].1.len(), 10_001);
    assert!(
        state.tables["Tasks"]
            .1
            .values()
            .all(|fields| fields["P1"] == 2)
    );
}

#[test]
fn oversized_single_row_or_schema_is_rejected_before_any_native_request() {
    for schema in [false, true] {
        let mut fixture = fixture();
        if schema {
            replace_observation(
                &mut fixture,
                |kind| matches!(kind, ObservationKind::Schema { data_source, .. } if data_source == "customers"),
                |body| body["properties"]["Name"]["name"] = json!("x".repeat(1024 * 1024)),
            );
        } else {
            replace_observation(
                &mut fixture,
                |kind| matches!(kind, ObservationKind::Rows { data_source } if data_source == "customers"),
                |body| {
                    body["results"][0]["properties"]["Name"]["title"][0]["plain_text"] =
                        json!("x".repeat(1024 * 1024))
                },
            );
        }
        let assessed = assessment(&fixture);
        assert!(assessed.ready, "{:?}", assessed.blockers);
        let server = Server::start(Fault::None, true);
        let error = migrate(&fixture, &assessed.plan, &server.connection())
            .unwrap_err()
            .to_string();
        assert!(error.contains("1 MiB"), "{error}");
        assert_eq!(server.state.lock().unwrap().requests, 0);
    }
}

#[test]
fn unexpectedly_large_native_precondition_is_refused_before_reference_write() {
    let fixture = fixture();
    let assessed = assessment(&fixture);
    let server = Server::start(Fault::OversizeNativePrecondition, true);
    let connection = server.connection();
    for _ in 0..2 {
        let error = migrate(&fixture, &assessed.plan, &connection)
            .unwrap_err()
            .to_string();
        assert!(error.contains("1 MiB"), "{error}");
    }
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.apply_calls, 5);
    assert!(
        state
            .apply_bodies
            .iter()
            .all(|body| body[0][0] != "BulkAddOrUpdateRecord")
    );
    assert_eq!(state.tables["Tasks"].1[&1]["P1"], 0);
}

fn reflist_fixture() -> Fixture {
    let mut fixture = fixture();
    replace_observation(
        &mut fixture,
        |kind| matches!(kind, ObservationKind::Rows { data_source } if data_source == "customers"),
        |body| {
            let template = body["results"][0].clone();
            body["results"] = Value::Array(
                (1..=27)
                    .map(|i| {
                        let mut row = template.clone();
                        row["id"] = json!(format!("c{i:02}"));
                        row
                    })
                    .collect(),
            );
        },
    );
    replace_observation(
        &mut fixture,
        |kind| matches!(kind, ObservationKind::Rows { data_source } if data_source == "tasks"),
        |body| {
            let template = body["results"][0].clone();
            body["results"] = Value::Array(
                [0, 1, 2, 26]
                    .into_iter()
                    .map(|count| {
                        let mut row = template.clone();
                        row["id"] = json!(format!("t{count:02}"));
                        row["properties"]["Customer"]["relation"] = json!(
                            (1..=count)
                                .map(|i| json!({"id":format!("c{i:02}")}))
                                .collect::<Vec<_>>()
                        );
                        row
                    })
                    .collect(),
            );
        },
    );
    let store = ObjectStore::new(&fixture.path);
    let mut contract: BehaviorContract = store.read_json(&fixture.contract).unwrap();
    contract.behavior_profile = uncede_artifact::BehaviorProfile::RefListV1;
    fixture.contract = store.put_json(&contract).unwrap();
    fixture
}

#[test]
fn reflist_profile_lowers_all_cardinalities_and_recovers_guarded_writes() {
    let fixture = reflist_fixture();
    let assessed = assessment(&fixture);
    assert!(assessed.ready, "{:?}", assessed.blockers);
    let plan = load_plan(&fixture.path.join("run"), &assessed.plan).unwrap();
    assert_eq!(
        plan.behavior_profile,
        uncede_artifact::BehaviorProfile::RefListV1
    );
    assert_eq!(
        plan.tables[1]
            .columns
            .iter()
            .find(|c| c.id == "P1")
            .unwrap()
            .grist_definition()["type"],
        "RefList:Customers"
    );
    for (row, count) in plan.tables[1].rows.iter().zip([0, 1, 2, 26]) {
        let expected = if count == 0 {
            Value::Null
        } else {
            let mut encoded = vec![json!("L")];
            encoded.extend((1..=count).map(Value::from));
            Value::Array(encoded)
        };
        assert_eq!(row.references["P1"], expected);
    }
    let server = Server::start(Fault::LoseRowWrite, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &assessed.plan, &connection).is_err());
    let candidate = migrate(&fixture, &assessed.plan, &connection).unwrap();
    assert_eq!(candidate.candidate.tables[1].rows.len(), 4);
    migrate(&fixture, &assessed.plan, &connection).unwrap();
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.tables["Tasks"].1[&1]["P1"], Value::Null);
    assert_eq!(state.tables["Tasks"].1[&2]["P1"], json!(["L", 1]));
    assert_eq!(state.tables["Tasks"].1[&3]["P1"], json!(["L", 1, 2]));
    let large = state.tables["Tasks"].1[&4]["P1"].as_array().unwrap();
    assert_eq!(large.len(), 27);
    assert_eq!(large.last(), Some(&json!(26)));
}

#[test]
fn reflist_row_write_detects_and_retains_a_concurrent_owner_edit() {
    let fixture = reflist_fixture();
    let assessed = assessment(&fixture);
    assert!(assessed.ready);
    let server = Server::start(Fault::ConcurrentDuringRefListInsert, true);
    let connection = server.connection();
    for _ in 0..2 {
        assert!(migrate(&fixture, &assessed.plan, &connection).is_err());
    }
    let state = server.state.lock().unwrap();
    assert_eq!(state.tables["Tasks"].1[&1]["P1"], json!(["L", 2]));
    assert_eq!(state.apply_calls, 5);
}

#[test]
fn reflist_migration_never_matches_on_ref_list_and_writes_after_target_rows() {
    let fixture = reflist_fixture();
    let assessed = assessment(&fixture);
    assert!(assessed.ready, "{:?}", assessed.blockers);
    let rejected_server = Server::start(Fault::RejectRefListPrecondition, true);
    let old_request = json!([
        "BulkAddOrUpdateRecord",
        "Projects",
        {"id":[1],"P3":[["L",1,25]]},
        {"P3":[["L",1,25]]},
        {"add":false,"update":true,"on_many":"none"}
    ]);
    let error = rejected_server
        .connection()
        .apply("doc1", &old_request)
        .unwrap_err()
        .to_string();
    assert!(error.contains("HTTP 500"), "{error}");

    let server = Server::start(Fault::RejectRefListPrecondition, true);
    let connection = server.connection();
    migrate(&fixture, &assessed.plan, &connection).unwrap();

    let state = server.state.lock().unwrap();
    let actions: Vec<_> = state
        .apply_bodies
        .iter()
        .map(|body| body[0].clone())
        .collect();
    let people_rows = actions
        .iter()
        .position(|action| action[0] == "BulkAddRecord" && action[1] == "Customers")
        .unwrap();
    let task_rows = actions
        .iter()
        .position(|action| action[0] == "BulkAddRecord" && action[1] == "Tasks")
        .unwrap();
    assert!(people_rows < task_rows);
    assert!(actions.iter().all(|action| {
        !(action[0] == "BulkAddOrUpdateRecord"
            && action[2].as_object().is_some_and(|require| {
                require.values().any(|values| {
                    values.as_array().is_some_and(|rows| {
                        rows.iter().any(|value| {
                            value.as_array().is_some_and(|items| {
                                items.first().and_then(Value::as_str) == Some("L")
                            })
                        })
                    })
                })
            }))
    }));
    let task_rows = &state.tables["Tasks"].1;
    assert_eq!(task_rows[&1]["P1"], Value::Null);
    assert_eq!(task_rows[&2]["P1"], json!(["L", 1]));
    assert_eq!(task_rows[&3]["P1"], json!(["L", 1, 2]));
    let largest = task_rows
        .values()
        .find(|row| row["P1"].as_array().is_some_and(|v| v.len() == 27))
        .unwrap();
    assert_eq!(largest["P1"][26], json!(26));
}

#[test]
fn reflist_plan_rejects_profile_or_compiler_changes_and_preserves_legacy_json() {
    let fixture = reflist_fixture();
    let assessed = assessment(&fixture);
    let run = fixture.path.join("run");
    let store = ObjectStore::new(&run);
    let plan = load_plan(&run, &assessed.plan).unwrap();
    let mut changed = plan.clone();
    changed.behavior_profile = Default::default();
    assert!(load_plan(&run, &store.put_json(&changed).unwrap()).is_err());
    let mut changed = plan;
    changed.compiler.push_str("different executable");
    assert!(load_plan(&run, &store.put_json(&changed).unwrap()).is_err());
    let legacy = self::fixture();
    let assessed = assessment(&legacy);
    let legacy = load_plan(&legacy.path.join("run"), &assessed.plan).unwrap();
    let serialized = serde_json::to_value(&legacy).unwrap();
    assert!(serialized.get("behavior_profile").is_none());
    let round_trip: Plan = serde_json::from_value(serialized.clone()).unwrap();
    assert_eq!(serde_json::to_value(round_trip).unwrap(), serialized);
}
