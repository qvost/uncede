//! Controlled HTTP fixtures exercise checker behavior; these are not native Grist runs.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::thread::{self, JoinHandle};
use uncede_artifact::*;
use uncede_check::*;

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    directory: PathBuf,
    store: ObjectStore,
    capture: Digest,
}

impl Fixture {
    fn new(estimate: Value, double: Value, incomplete: bool) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "uncede-independent-check-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let store = ObjectStore::new(&directory);
        let customers = json!({"object":"data_source","id":"customers","properties":{
            "Name":{"id":"title","name":"Name","type":"title","title":{}},
            "Notes":{"id":"note","name":"Notes","type":"rich_text","rich_text":{}},
            "Active":{"id":"active","name":"Active","type":"checkbox","checkbox":{}}
        }});
        let tasks = json!({"object":"data_source","id":"tasks","properties":{
            "Name":{"id":"title","name":"Name","type":"title","title":{}},
            "Customer":{"id":"customer","name":"Customer","type":"relation","relation":{"data_source_id":"customers","type":"single_property","limit":1}},
            "Estimate":{"id":"estimate","name":"Estimate","type":"number","number":{}},
            "Double":{"id":"double","name":"Double","type":"formula","formula":{"expression":"prop(\"Estimate\") * 2"}}
        }});
        let text = |id: &str, kind: &str, content: &str| json!({"id":id,"type":kind,kind:[{"type":"text","text":{"content":content},"plain_text":content}]});
        let customer = |id: &str, notes: &str, active: bool| {
            json!({"object":"page","id":id,"parent":{"data_source_id":"customers"},"properties":{
                "Name":text("title","title","Acme"),"Notes":text("note","rich_text",notes),"Active":{"id":"active","type":"checkbox","checkbox":active}
            }})
        };
        let row = json!({"object":"page","id":"T1","parent":{"data_source_id":"tasks"},"properties":{
            "Name":text("title","title","Prepare estimate"),
            "Customer":{"id":"customer","type":"relation","relation":[{"id":"C2"}],"has_more":false},
            "Estimate":{"id":"estimate","type":"number","number":estimate},
            "Double":{"id":"double","type":"formula","formula":{"type":"number","number":double}}
        }});
        let mut observations = vec![];
        for (id, body) in [("customers", &customers), ("tasks", &tasks)] {
            observations.push(receipt(
                &store,
                &format!("{id}-before"),
                ObservationKind::Schema {
                    data_source: id.into(),
                    phase: "before".into(),
                },
                body.clone(),
                None,
            ));
        }
        observations.push(receipt(&store,"customers-rows",ObservationKind::Rows { data_source:"customers".into() },json!({"object":"list","results":[customer("C1","First customer",false),customer("C2","Second customer",true)],"has_more":false,"request_status":{"type":"complete"}}),Some(EnumerationReceipt { series:"customers".into(),ordinal:0,has_more:false,next_receipt:None })));
        observations.push(receipt(&store,"tasks-rows",ObservationKind::Rows { data_source:"tasks".into() },json!({"object":"list","results":[row],"has_more":false,"request_status":{"type":if incomplete {"incomplete"} else {"complete"}}}),Some(EnumerationReceipt { series:"tasks".into(),ordinal:0,has_more:false,next_receipt:None })));
        for (id, body) in [("customers", customers), ("tasks", tasks)] {
            observations.push(receipt(
                &store,
                &format!("{id}-after"),
                ObservationKind::Schema {
                    data_source: id.into(),
                    phase: "after".into(),
                },
                body,
                None,
            ));
        }
        let manifest = CaptureManifest {
            format_version: FORMAT_VERSION,
            origin: EvidenceOrigin::Synthetic,
            api_version: "2026-12-01".into(),
            scope: SourceScope {
                instance: "controlled-checker-fixture".into(),
                data_sources: vec!["customers".into(), "tasks".into()],
            },
            interval: ObservationInterval {
                started_ms: 1,
                finished_ms: 2,
            },
            observations,
            limits: vec![],
            assumptions: vec!["synthetic fixture, not a native product observation".into()],
            parent: None,
        };
        let capture = store.put_json(&manifest).unwrap();
        Self {
            directory,
            store,
            capture,
        }
    }

    fn candidate(&self, base: &str, contract: &BehaviorContract) -> CandidateManifest {
        let properties = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(source, dest)| PropertyMapping {
                    source_property: (*source).into(),
                    destination_column: (*dest).into(),
                    disposition: Disposition::Native,
                })
                .collect()
        };
        CandidateManifest {
            format_version: FORMAT_VERSION,
            capture: self.capture.clone(),
            contract: Digest::of(&serde_json::to_vec(contract).unwrap()),
            plan: Digest::of(b"independently authored test plan"),
            run_id: "test-run".into(),
            destination: DestinationIdentity {
                base_url: base.into(),
                document_id: "candidate".into(),
            },
            tables: vec![
                TableMapping {
                    source_data_source: "customers".into(),
                    destination_table: "Customers".into(),
                    properties: properties(&[
                        ("title", "Name"),
                        ("note", "Notes"),
                        ("active", "Active"),
                    ]),
                    rows: vec![
                        RowMapping {
                            source_record: "C1".into(),
                            destination_row: 1,
                        },
                        RowMapping {
                            source_record: "C2".into(),
                            destination_row: 2,
                        },
                    ],
                },
                TableMapping {
                    source_data_source: "tasks".into(),
                    destination_table: "Tasks".into(),
                    properties: properties(&[
                        ("title", "Name"),
                        ("customer", "Customer"),
                        ("estimate", "Estimate"),
                        ("double", "Double"),
                    ]),
                    rows: vec![RowMapping {
                        source_record: "T1".into(),
                        destination_row: 11,
                    }],
                },
            ],
            created_ms: 2,
        }
    }

    fn revise_capture(&mut self, mut revise: impl FnMut(&mut ObservationReceipt, &mut Value)) {
        let mut manifest: CaptureManifest = self.store.read_json(&self.capture).unwrap();
        for observation in &mut manifest.observations {
            let mut body: Value = self.store.read_json(&observation.response.body).unwrap();
            revise(observation, &mut body);
            observation.response.body = self.store.put_json(&body).unwrap();
        }
        self.capture = self.store.put_json(&manifest).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn receipt(
    store: &ObjectStore,
    id: &str,
    kind: ObservationKind,
    body: Value,
    enumeration: Option<EnumerationReceipt>,
) -> ObservationReceipt {
    ObservationReceipt {
        id: id.into(),
        kind,
        observed_ms: 1,
        request: RequestReceipt {
            method: "GET".into(),
            path: "/synthetic-unit-control".into(),
            headers: BTreeMap::new(),
            query: BTreeMap::new(),
            body: None,
        },
        response: ResponseReceipt {
            status: 200,
            headers: BTreeMap::new(),
            body: store.put_json(&body).unwrap(),
        },
        enumeration,
        transformations: vec![],
    }
}

#[derive(Clone)]
struct Options {
    reference: i64,
    reference_text: Option<String>,
    formula: bool,
    estimate: Value,
    double: Value,
    stale: bool,
    forbidden_records: bool,
    unexpected_revision: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            reference: 2,
            reference_text: None,
            formula: true,
            estimate: json!(3),
            double: json!(6.0),
            stale: false,
            forbidden_records: false,
            unexpected_revision: false,
        }
    }
}

struct HttpControl {
    base: String,
    stop: Arc<AtomicBool>,
    writes: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl HttpControl {
    fn new(options: Options) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let writes = Arc::new(AtomicU64::new(0));
        let thread_stop = stop.clone();
        let thread_writes = writes.clone();
        let thread = thread::spawn(move || {
            let mut state_reads = 0;
            let mut documents: BTreeMap<String, Value> = BTreeMap::new();
            let mut revisions: BTreeMap<String, u64> = BTreeMap::new();
            for stream in listener.incoming() {
                if thread_stop.load(Ordering::Relaxed) {
                    break;
                }
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = vec![];
                let mut chunk = [0u8; 4096];
                while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut chunk).unwrap();
                    if read == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&chunk[..read]);
                }
                let header_end = bytes
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .unwrap()
                    + 4;
                let header = String::from_utf8_lossy(&bytes[..header_end]);
                let content_length = header
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                let line: Vec<_> = header
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                let method = line.first().map(String::as_str).unwrap_or_default();
                let path = line.get(1).map(String::as_str).unwrap_or_default();
                while bytes.len() < header_end + content_length {
                    let read = stream.read(&mut chunk).unwrap();
                    if read == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&chunk[..read]);
                }
                let document = path.split('/').nth(3).unwrap_or_default().to_owned();
                let records = documents.entry(document.clone()).or_insert_with(|| json!({
                    "Customers":[{"id":1,"fields":{"Name":"Acme","Notes":"First customer","Active":false}},{"id":2,"fields":{"Name":"Acme","Notes":"Second customer","Active":true}}],
                    "Tasks":[{"id":11,"fields":{"Name":"Prepare estimate","Customer":options.reference_text.as_ref().map_or(json!(options.reference), |text| json!(text)),"Estimate":options.estimate,"Double":options.double}}]
                }));
                let revision = revisions.entry(document).or_insert(1);
                if method != "GET" {
                    thread_writes.fetch_add(1, Ordering::Relaxed);
                }
                let mut status = 200;
                let body = if method == "PATCH" && path.ends_with("/records") {
                    let table = path.split('/').nth(5).unwrap();
                    let payload: Value =
                        serde_json::from_slice(&bytes[header_end..header_end + content_length])
                            .unwrap();
                    let mut changed = false;
                    for update in payload["records"].as_array().unwrap() {
                        let row = records[table]
                            .as_array_mut()
                            .unwrap()
                            .iter_mut()
                            .find(|r| r["id"] == update["id"])
                            .unwrap();
                        for (key, value) in update["fields"].as_object().unwrap() {
                            changed |= row["fields"][key] != *value;
                            row["fields"][key] = value.clone();
                            if key == "Estimate" && options.formula {
                                row["fields"]["Double"] = json!(value.as_f64().unwrap() * 2.0);
                            }
                        }
                    }
                    if changed {
                        *revision += if options.unexpected_revision { 2 } else { 1 };
                    }
                    json!({"records":[]})
                } else if path == "/api/profile/user" {
                    json!({"id":1,"email":"owner@example.invalid"})
                } else if path.ends_with("/access") {
                    json!({"maxInheritedRole":null,"users":[{"id":1,"access":"owners","parentAccess":null}]})
                } else if path.ends_with("/states") {
                    state_reads += 1;
                    json!({"states":[{"n":if options.stale {state_reads} else {*revision},"h":if options.stale && state_reads > 1 {"changed"} else {"stable"}}]})
                } else if path.ends_with("/tables") {
                    json!({"tables":[{"id":"Customers"},{"id":"Tasks"}]})
                } else if path.ends_with("/Customers/columns") {
                    json!({"columns":[col("Name","Text",false,""),col("Notes","Text",false,""),col("Active","Bool",false,"")]})
                } else if path.ends_with("/Tasks/columns") {
                    json!({"columns":[col("Name","Text",false,""),col("Customer",if options.reference_text.is_some() {"Text"} else {"Ref:Customers"},false,""),col("Estimate","Int",false,""),col("Double","Numeric",options.formula,if options.formula {"$Estimate * 2"} else {""})]})
                } else if path.ends_with("/Customers/records") {
                    json!({"records":records["Customers"]})
                } else if path.ends_with("/Tasks/records") {
                    if options.forbidden_records {
                        status = 403;
                        json!({"error":"forbidden"})
                    } else {
                        json!({"records":records["Tasks"]})
                    }
                } else {
                    status = 404;
                    json!({"error":"not found"})
                };
                let body = serde_json::to_vec(&body).unwrap();
                write!(stream,"HTTP/1.1 {status} Control\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        Self {
            base: format!("http://{address}"),
            stop,
            writes,
            thread: Some(thread),
        }
    }
}

fn col(id: &str, kind: &str, formula: bool, expression: &str) -> Value {
    json!({"id":id,"fields":{"type":kind,"isFormula":formula,"formula":expression}})
}
impl Drop for HttpControl {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.base.trim_start_matches("http://"));
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn evaluate_fixture(fixture: &Fixture, server: &HttpControl) -> EvaluatedCandidate {
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let candidate = fixture.candidate(&server.base, &contract);
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    })
    .unwrap()
}

fn finding<'a>(evaluation: &'a EvaluatedCandidate, id: &str) -> &'a Finding {
    evaluation
        .findings()
        .iter()
        .find(|f| f.obligation == id)
        .unwrap()
}

#[test]
fn destination_observation_factors_receipts_without_dropping_direct_extras() {
    let mut fixture = Fixture::new(json!(3), json!(6), false);
    fixture.revise_capture(|observation, _| {
        if observation.id == "tasks-rows" {
            observation
                .transformations
                .push("Authored byte-equality control".into());
        }
    });
    let server = HttpControl::new(Options {
        reference: 1,
        ..Default::default()
    });
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let evaluation = evaluate_fixture(&fixture, &server);
    validate_finding_inventory(
        &contract,
        evaluation
            .findings()
            .iter()
            .map(|finding| finding.obligation.as_str()),
    )
    .unwrap();
    let shared = evaluation.findings()[0]
        .evidence
        .first()
        .expect("every finding has a shared destination observation")
        .clone();
    let artifact: Value = fixture.store.read_json(&shared).unwrap();
    assert_eq!(artifact["format_version"], 1);
    assert_eq!(artifact["kind"], "destination_observation");
    assert_eq!(artifact.as_object().unwrap().len(), 3);
    let receipts: Vec<Digest> = serde_json::from_value(artifact["receipts"].clone()).unwrap();
    let paths = receipts
        .iter()
        .map(|digest| {
            let receipt: Value = fixture.store.read_json(digest).unwrap();
            let body: Digest = serde_json::from_value(receipt["body"].clone()).unwrap();
            assert!(!fixture.store.read(&body).unwrap().is_empty());
            receipt["path"].as_str().unwrap().to_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        vec![
            "/api/docs/candidate/states",
            "/api/docs/candidate/access",
            "/api/profile/user",
            "/api/docs/candidate/tables",
            "/api/docs/candidate/tables/Customers/columns",
            "/api/docs/candidate/tables/Customers/records",
            "/api/docs/candidate/tables/Tasks/columns",
            "/api/docs/candidate/tables/Tasks/records",
            "/api/docs/candidate/access",
            "/api/docs/candidate/states",
        ]
    );
    for finding in evaluation.findings() {
        assert_eq!(finding.evidence.first(), Some(&shared));
    }
    let disclosure = finding(&evaluation, "source:native_channel_byte_equality");
    assert_eq!(
        disclosure.evidence,
        vec![shared.clone(), fixture.capture.clone()]
    );
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:customer").status,
        FindingStatus::Changed
    );
    let report: EvaluatedCandidate = fixture
        .store
        .read_json(&evaluation.persist(&fixture.store).unwrap())
        .unwrap();
    assert_eq!(report.findings().len(), contract.obligations.len());
    assert!(
        report
            .findings()
            .iter()
            .all(|item| item.evidence[0] == shared)
    );
    let persisted = fixture
        .store
        .read(&evaluation.persist(&fixture.store).unwrap())
        .unwrap();
    let persisted: Value = serde_json::from_slice(&persisted).unwrap();
    assert_eq!(persisted["evaluation_encoding"], "finding_dictionary_v1");
    assert!(persisted["finding_results"].as_array().unwrap().len() < report.findings().len());
}

#[test]
fn correct_snapshots_match_but_synthetic_source_cannot_mint_native_edit_evidence() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options::default());
    let evaluation = evaluate_fixture(&fixture, &server);
    assert_eq!(
        finding(&evaluation, "identity:customers").status,
        FindingStatus::Matched
    );
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:customer").status,
        FindingStatus::Matched
    );
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:double").status,
        FindingStatus::Matched
    );
    assert_eq!(
        finding(&evaluation, "edits:tasks:T1:double").status,
        FindingStatus::Unresolved
    );
    assert_eq!(evaluation.verdict(), Verdict::Partial);
    assert_eq!(server.writes.load(Ordering::Relaxed), 0);
    assert_eq!(
        evaluation.findings().len(),
        freeze(&fixture.store, &fixture.capture)
            .unwrap()
            .obligations
            .len()
    );
}

#[test]
fn wrong_same_name_target_is_detected_from_actual_reference_identity() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options {
        reference: 1,
        ..Default::default()
    });
    let evaluation = evaluate_fixture(&fixture, &server);
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:customer").status,
        FindingStatus::Changed
    );
    assert_eq!(
        finding(&evaluation, "rename:tasks:T1:customer").status,
        FindingStatus::Unresolved
    );
}

#[test]
fn display_text_reference_rename_executes_only_with_a_disposable_copy() {
    for grant_disposable_copy in [false, true] {
        let fixture = Fixture::new(json!(3), json!(6), false);
        let server = HttpControl::new(Options {
            reference_text: Some("Acme".into()),
            ..Default::default()
        });
        let contract = freeze(&fixture.store, &fixture.capture).unwrap();
        let candidate = fixture.candidate(&server.base, &contract);
        let connection = GristReadConnection::new(&server.base, None).unwrap();
        let probe = grant_disposable_copy.then(|| {
            DisposableDestinationSession::authorize_copy(
                &fixture.store,
                connection.clone(),
                &candidate,
                "explicit-copy",
            )
            .unwrap()
        });
        let evaluation = evaluate(EvaluateRequest {
            store: &fixture.store,
            capture: &fixture.capture,
            contract: &contract,
            candidate: &candidate,
            connection: &connection,
            source_traces: &[],
            destination_probe: probe.as_ref(),
        })
        .unwrap();
        assert_eq!(
            finding(&evaluation, "snapshot:tasks:T1:customer").status,
            FindingStatus::Changed
        );
        for id in ["rename:tasks:T1:customer", "reassign:tasks:T1:customer"] {
            let finding = finding(&evaluation, id);
            assert_eq!(finding.status, FindingStatus::Changed);
            let executed = grant_disposable_copy && id.starts_with("rename:");
            assert!(finding.detail.contains(if executed {
                "executed disposable rename"
            } else {
                "no edit sequence executed"
            }));
            let artifact = finding.evidence.iter().find_map(|key| {
                let value: Value = fixture.store.read_json(key).unwrap();
                (value["kind"] == "reference_representation_counterexample").then_some(value)
            }).expect("structural counterexamples must retain their exact source and destination evidence");
            assert_eq!(artifact["capture"], json!(fixture.capture));
            assert_eq!(artifact["obligation"], id);
            assert_eq!(artifact["execution"], "no_edit_sequence_executed");
            assert_eq!(artifact["source_origin"], "synthetic");
            assert_eq!(
                artifact["source_reference"]["target"],
                json!({"data_source":"customers","id":"C2"})
            );
            assert_eq!(artifact["destination_cell"]["column_type"], "Text");
            assert_eq!(artifact["destination_cell"]["value"], "Acme");
            assert_eq!(artifact["state_before"], artifact["state_after"]);
            assert!(!artifact["receipts"].as_array().unwrap().is_empty());
            let trace = finding.evidence.iter().find_map(|key| {
                let value: Value = fixture.store.read_json(key).unwrap();
                (value["kind"] == "destination_probe_trace").then_some(value)
            });
            if executed {
                let trace = trace.expect(
                    "the negative rename must retain actual query and restoration evidence",
                );
                assert_eq!(
                    trace["comparison"],
                    "reference_representation_counterexample"
                );
                assert_eq!(trace["forward_writes"], 1);
                assert_eq!(trace["restoration_writes"], 1);
                assert_eq!(
                    trace["edit_observations"][0]["actual"],
                    "Uncede reference rename probe"
                );
                assert_eq!(trace["queries"][0]["actual"], "Acme");
                assert!(trace["validation_error"].is_null());
                assert!(trace["run_error"].is_null());
            } else {
                assert!(trace.is_none());
            }
        }
        assert_eq!(
            finding(&evaluation, "edits:tasks:T1:double").status,
            FindingStatus::Unresolved,
            "global identity validation must still prevent unrelated edit probes"
        );
        assert_eq!(evaluation.verdict(), Verdict::Partial);
        assert_eq!(
            server.writes.load(Ordering::Relaxed),
            if grant_disposable_copy { 2 } else { 0 }
        );
    }
}

#[test]
fn incomplete_or_mismatched_correspondence_cannot_mint_structural_reference_evidence() {
    for case in [
        "missing_property_mapping",
        "unknown_source_mapping",
        "duplicate_row_mapping",
        "swapped_property_mapping",
        "missing_actual_column",
        "materialized_mapping",
        "target_identity_mismatch",
        "incomplete_source",
        "incomplete_relation",
        "unstable_destination",
        "unreadable_destination",
    ] {
        let mut fixture = Fixture::new(json!(3), json!(6), case == "incomplete_source");
        if case == "incomplete_relation" {
            fixture.revise_capture(|observation, body| {
                if matches!(&observation.kind, ObservationKind::Rows { data_source } if data_source == "tasks") {
                    body["results"][0]["properties"]["Customer"]["has_more"] = json!(true);
                }
            });
        }
        let server = HttpControl::new(Options {
            reference_text: Some("Acme".into()),
            stale: case == "unstable_destination",
            forbidden_records: case == "unreadable_destination",
            ..Default::default()
        });
        let contract = freeze(&fixture.store, &fixture.capture).unwrap();
        let mut candidate = fixture.candidate(&server.base, &contract);
        match case {
            "missing_property_mapping" => candidate.tables[1]
                .properties
                .retain(|mapping| mapping.source_property != "customer"),
            "unknown_source_mapping" => candidate.tables[1].source_data_source = "unknown".into(),
            "duplicate_row_mapping" => candidate.tables[0].rows[1].destination_row = 1,
            "swapped_property_mapping" => {
                for mapping in &mut candidate.tables[1].properties {
                    match mapping.source_property.as_str() {
                        "title" => mapping.destination_column = "Customer".into(),
                        "customer" => mapping.destination_column = "Name".into(),
                        _ => {}
                    }
                }
            }
            "missing_actual_column" => {
                candidate.tables[1]
                    .properties
                    .iter_mut()
                    .find(|mapping| mapping.source_property == "customer")
                    .unwrap()
                    .destination_column = "Missing".into()
            }
            "materialized_mapping" => {
                candidate.tables[1]
                    .properties
                    .iter_mut()
                    .find(|mapping| mapping.source_property == "customer")
                    .unwrap()
                    .disposition = Disposition::Materialized {
                    reason: "explicitly declared snapshot-only relation".into(),
                };
            }
            "target_identity_mismatch" => {
                candidate.tables[0].rows[0].destination_row = 2;
                candidate.tables[0].rows[1].destination_row = 1;
            }
            _ => {}
        }
        let connection = GristReadConnection::new(&server.base, None).unwrap();
        let probe = DisposableDestinationSession::authorize_copy(
            &fixture.store,
            connection.clone(),
            &candidate,
            "explicit-negative-copy",
        )
        .ok();
        let evaluation = evaluate(EvaluateRequest {
            store: &fixture.store,
            capture: &fixture.capture,
            contract: &contract,
            candidate: &candidate,
            connection: &connection,
            source_traces: &[],
            destination_probe: probe.as_ref(),
        })
        .unwrap();
        let reference_findings: Vec<_> = evaluation
            .findings()
            .iter()
            .filter(|finding| {
                finding.obligation.starts_with("rename:")
                    || finding.obligation.starts_with("reassign:")
            })
            .collect();
        assert_eq!(
            reference_findings.len(),
            if case == "incomplete_relation" { 0 } else { 2 },
            "{case}"
        );
        for finding in reference_findings {
            assert_eq!(finding.status, FindingStatus::Unresolved, "{case}");
            assert!(
                finding.evidence.iter().all(|key| {
                    let value: Value = fixture.store.read_json(key).unwrap();
                    value["kind"] != "reference_representation_counterexample"
                }),
                "{case}"
            );
        }
        assert_eq!(evaluation.verdict(), Verdict::Partial);
        assert_eq!(server.writes.load(Ordering::Relaxed), 0);
    }
}

#[test]
fn materialized_formula_is_disproved_even_when_snapshot_agrees() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options {
        formula: false,
        ..Default::default()
    });
    let evaluation = evaluate_fixture(&fixture, &server);
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:double").status,
        FindingStatus::Matched
    );
    assert_eq!(
        finding(&evaluation, "formula:tasks:T1:double").status,
        FindingStatus::Changed
    );
    assert_eq!(
        finding(&evaluation, "edits:tasks:T1:double").status,
        FindingStatus::Changed
    );
}

#[test]
fn unsupported_materialized_formula_keeps_an_explicit_unresolved_edit_sequence() {
    let mut fixture = Fixture::new(json!(3), json!(6), false);
    fixture.revise_capture(|observation, body| {
        if matches!(&observation.kind, ObservationKind::Schema { data_source, .. } if data_source == "tasks") {
            body["properties"]["Double"]["formula"]["expression"] = json!("prop(\"Estimate\") + 3");
        }
    });
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let edits = contract
        .obligations
        .iter()
        .find(|obligation| obligation.id == "edits:tasks:T1:double")
        .expect("unsupported formula edit behavior must remain in the frozen contract");
    assert!(edits.required);
    assert_eq!(edits.evidence, EvidenceRequirement::NativeTrace);
    let Scenario::EditTrace { steps } = &edits.scenario else {
        panic!("a generic unsupported capability cannot replace an edit sequence");
    };
    assert!(steps.iter().any(|step| matches!(step, TraceStep::Edit { edit: Edit::SetField { record, property, value } } if record.id == "T1" && property == "estimate" && value == &json!(7))));
    assert!(steps.iter().any(|step| matches!(step, TraceStep::Query { query: Query::Field { record, property } } if record.id == "T1" && property == "double")));
    let server = HttpControl::new(Options {
        formula: false,
        ..Default::default()
    });
    let mut candidate = fixture.candidate(&server.base, &contract);
    candidate.tables[1]
        .properties
        .iter_mut()
        .find(|mapping| mapping.source_property == "double")
        .unwrap()
        .disposition = Disposition::Materialized {
        reason: "Explicit unsupported-formula snapshot materialization".into(),
    };
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    let evaluation = evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    })
    .unwrap();
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:double").status,
        FindingStatus::Matched
    );
    assert_eq!(
        finding(&evaluation, "edits:tasks:T1:double").status,
        FindingStatus::Unresolved
    );
    assert_eq!(evaluation.verdict(), Verdict::Partial);
    assert_eq!(server.writes.load(Ordering::Relaxed), 0);
}

#[test]
fn observed_relation_multiplicity_is_explicitly_inventoried_and_stays_unresolved() {
    for case in ["complete", "truncated", "target_unreadable"] {
        let mut fixture = Fixture::new(json!(3), json!(6), false);
        assert!(
            freeze(&fixture.store, &fixture.capture)
                .unwrap()
                .inventory
                .iter()
                .all(|item| item.feature != "multi_target_relation")
        );
        fixture.revise_capture(|observation, body| {
            if matches!(&observation.kind, ObservationKind::Rows { data_source } if data_source == "tasks") {
                body["results"][0]["properties"]["Customer"]["relation"] = json!([{"id":"C1"},{"id":"C2"}]);
                body["results"][0]["properties"]["Customer"]["has_more"] = json!(case == "truncated");
            }
            if case == "target_unreadable" && matches!(&observation.kind, ObservationKind::Schema { data_source, .. } if data_source == "customers") {
                observation.response.status = 403;
            }
        });
        let contract = freeze(&fixture.store, &fixture.capture).unwrap();
        let inventory = contract
            .inventory
            .iter()
            .find(|item| {
                item.data_source == "tasks"
                    && item.property.as_deref() == Some("customer")
                    && item.feature == "multi_target_relation"
            })
            .expect("observed multiplicity needs its own feature inventory entry");
        assert_eq!(inventory.observations, ["tasks-rows"], "{case}");
        let server = HttpControl::new(Options::default());
        let evaluation = evaluate_fixture(&fixture, &server);
        assert_eq!(
            finding(&evaluation, "snapshot:tasks:T1:customer").status,
            FindingStatus::Unresolved,
            "{case}"
        );
        assert_eq!(evaluation.verdict(), Verdict::Partial);
    }
}

#[test]
fn unfinished_property_pagination_retains_only_observed_distinct_relation_members() {
    for case in [
        "two_distinct",
        "one_member",
        "duplicate_member",
        "wrong_property",
        "wrong_type",
        "unrelated_single_target_pages",
    ] {
        let mut fixture = Fixture::new(json!(3), json!(6), false);
        let mut manifest: CaptureManifest = fixture.store.read_json(&fixture.capture).unwrap();
        let members = match case {
            "one_member" | "unrelated_single_target_pages" => vec!["C2"],
            "duplicate_member" => vec!["C2", "C2"],
            _ => vec!["C1", "C2"],
        };
        let mut property_receipt = receipt(
            &fixture.store,
            "tasks-customer-property-incomplete",
            ObservationKind::Property {
                data_source: "tasks".into(),
                page: "T1".into(),
                property: "customer".into(),
            },
            json!({
                "object":"list",
                "results":members.iter().map(|id| json!({
                    "id":if case == "wrong_property" { "other" } else { "customer" },
                    "type":if case == "wrong_type" { "number" } else { "relation" },
                    "relation":{"id":id}
                })).collect::<Vec<_>>(),
                "has_more":true,
                "next_cursor":"unfinished-test-page"
            }),
            Some(EnumerationReceipt {
                series: "tasks-customer-property".into(),
                ordinal: 0,
                has_more: true,
                next_receipt: None,
            }),
        );
        property_receipt.request.path = "/v1/pages/T1/properties/customer".into();
        manifest.observations.push(property_receipt);
        if case == "unrelated_single_target_pages" {
            manifest.observations.push(receipt(
                &fixture.store,
                "unrelated-property-observation",
                ObservationKind::Property {
                    data_source: "tasks".into(),
                    page: "T1".into(),
                    property: "customer".into(),
                },
                json!({"object":"list","results":[{"id":"customer","type":"relation","relation":{"id":"C1"}}],"has_more":true}),
                Some(EnumerationReceipt {
                    series: "a-different-observation-series".into(),
                    ordinal: 0,
                    has_more: true,
                    next_receipt: None,
                }),
            ));
        }
        fixture.capture = fixture.store.put_json(&manifest).unwrap();
        let contract = freeze(&fixture.store, &fixture.capture).unwrap();
        let inventory = contract.inventory.iter().find(|item| {
            item.data_source == "tasks"
                && item.property.as_deref() == Some("customer")
                && item.feature == "multi_target_relation"
        });
        assert_eq!(inventory.is_some(), case == "two_distinct", "{case}");
        if let Some(inventory) = inventory {
            assert_eq!(
                inventory.observations,
                ["tasks-customer-property-incomplete"]
            );
        }
        let server = HttpControl::new(Options::default());
        let evaluation = evaluate_fixture(&fixture, &server);
        assert_eq!(
            finding(&evaluation, "snapshot:tasks:T1:customer").status,
            FindingStatus::Unresolved,
            "{case}"
        );
        assert_eq!(evaluation.verdict(), Verdict::Partial);
        assert_eq!(server.writes.load(Ordering::Relaxed), 0);
    }
}

#[test]
fn declared_transformation_discloses_unresolved_original_byte_equality() {
    let mut fixture = Fixture::new(json!(3), json!(6), false);
    fixture.revise_capture(|observation, _| {
        if observation.id == "tasks-rows" {
            observation
                .transformations
                .push("Redacted opaque continuation metadata and re-encoded JSON".into());
        }
    });
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let obligation = contract
        .obligations
        .iter()
        .find(|obligation| obligation.id == "source:native_channel_byte_equality")
        .expect("transformed source bytes need an explicit disclosure finding");
    assert!(
        !obligation.required,
        "byte equality must not block independently checkable typed values"
    );
    let server = HttpControl::new(Options::default());
    let evaluation = evaluate_fixture(&fixture, &server);
    let disclosure = finding(&evaluation, "source:native_channel_byte_equality");
    assert_eq!(disclosure.status, FindingStatus::Unresolved);
    assert!(disclosure.evidence.contains(&fixture.capture));
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:double").status,
        FindingStatus::Matched
    );
    assert_eq!(evaluation.verdict(), Verdict::Partial);
}

#[test]
fn transformed_capture_rejects_a_legacy_contract_without_its_disclosure() {
    let mut fixture = Fixture::new(json!(3), json!(6), false);
    let mut legacy_contract = freeze(&fixture.store, &fixture.capture).unwrap();
    fixture.revise_capture(|observation, _| {
        observation
            .transformations
            .push("Response JSON re-encoded".into());
    });
    legacy_contract.capture = fixture.capture.clone();
    let candidate = fixture.candidate("http://127.0.0.1:9", &legacy_contract);
    let connection = GristReadConnection::new("http://127.0.0.1:9", None).unwrap();
    let error = evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &legacy_contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    })
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("complete independently frozen obligation inventory")
    );
}

#[test]
fn unsupported_formula_without_scalar_inputs_does_not_invent_an_edit_sequence() {
    let mut fixture = Fixture::new(json!(3), json!(6), false);
    fixture.revise_capture(|observation, body| {
        if matches!(&observation.kind, ObservationKind::Schema { data_source, .. } if data_source == "tasks") {
            body["properties"] = json!({"Double":{"id":"double","name":"Double","type":"formula","formula":{"expression":"6"}}});
        }
    });
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let edits = contract
        .obligations
        .iter()
        .find(|obligation| obligation.id == "edits:tasks:T1:double")
        .unwrap();
    assert!(edits.required);
    assert_eq!(edits.evidence, EvidenceRequirement::NativeTrace);
    assert!(
        matches!(&edits.scenario, Scenario::Capability { feature, .. } if feature == "unsupported_formula_edit_sequence")
    );
    let server = HttpControl::new(Options::default());
    let mut candidate = fixture.candidate(&server.base, &contract);
    candidate.tables[1]
        .properties
        .retain(|mapping| mapping.source_property == "double");
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    let evaluation = evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    })
    .unwrap();
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:double").status,
        FindingStatus::Matched
    );
    assert_eq!(
        finding(&evaluation, "edits:tasks:T1:double").status,
        FindingStatus::Unresolved
    );
    assert_eq!(evaluation.verdict(), Verdict::Partial);
    assert_eq!(server.writes.load(Ordering::Relaxed), 0);
}

#[test]
fn numeric_looking_boundary_text_is_not_a_number() {
    let fixture = Fixture::new(json!(-2147483648i64), json!(-4294967296i64), false);
    let server = HttpControl::new(Options {
        estimate: json!(-2147483648i64),
        double: json!("-4294967296"),
        ..Default::default()
    });
    assert_eq!(
        finding(
            &evaluate_fixture(&fixture, &server),
            "snapshot:tasks:T1:double"
        )
        .status,
        FindingStatus::Changed
    );
}

#[test]
fn terminal_incomplete_flag_does_not_become_complete_enumeration() {
    let fixture = Fixture::new(json!(3), json!(6), true);
    let server = HttpControl::new(Options::default());
    let evaluation = evaluate_fixture(&fixture, &server);
    assert_eq!(
        finding(&evaluation, "capture:scope").status,
        FindingStatus::Unresolved
    );
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:double").status,
        FindingStatus::Unresolved
    );
}

#[test]
fn unreadable_destination_is_unresolved_instead_of_a_fabricated_mismatch() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options {
        forbidden_records: true,
        ..Default::default()
    });
    let evaluation = evaluate_fixture(&fixture, &server);
    assert_eq!(
        finding(&evaluation, "snapshot:tasks:T1:double").status,
        FindingStatus::Unresolved
    );
    assert_eq!(
        finding(&evaluation, "record:tasks:T1").status,
        FindingStatus::Unresolved
    );
}

#[test]
fn mixed_destination_states_cannot_produce_checked_verdict() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options {
        stale: true,
        ..Default::default()
    });
    let evaluation = evaluate_fixture(&fixture, &server);
    assert_eq!(
        finding(&evaluation, "destination:consistent_state").status,
        FindingStatus::Unresolved
    );
    assert_eq!(evaluation.verdict(), Verdict::Partial);
}

#[test]
fn caller_cannot_drop_a_frozen_obligation() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options::default());
    let mut contract = freeze(&fixture.store, &fixture.capture).unwrap();
    contract
        .obligations
        .retain(|o| o.id != "edits:tasks:T1:double");
    let candidate = fixture.candidate(&server.base, &contract);
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    assert!(
        evaluate(EvaluateRequest {
            store: &fixture.store,
            capture: &fixture.capture,
            contract: &contract,
            candidate: &candidate,
            connection: &connection,
            source_traces: &[],
            destination_probe: None
        })
        .is_err()
    );
}

#[test]
fn duplicate_mapping_and_swapped_identity_claims_do_not_certify_themselves() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options::default());
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    let mut candidate = fixture.candidate(&server.base, &contract);
    candidate.tables[0].rows[0].destination_row = 2;
    candidate.tables[0].rows[1].destination_row = 1;
    let evaluation = evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    })
    .unwrap();
    assert_eq!(
        finding(&evaluation, "identity:customers").status,
        FindingStatus::Changed
    );
    candidate.tables[0].rows[1].destination_row = 2;
    let evaluation = evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    })
    .unwrap();
    assert_eq!(
        finding(&evaluation, "identity:customers").status,
        FindingStatus::Changed
    );
}

#[test]
fn probe_grant_cannot_target_the_original_candidate() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options::default());
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let candidate = fixture.candidate(&server.base, &contract);
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    assert!(
        DisposableDestinationSession::authorize_copy(
            &fixture.store,
            connection,
            &candidate,
            "candidate"
        )
        .is_err()
    );
    assert_eq!(server.writes.load(Ordering::Relaxed), 0);
}

#[test]
fn extra_unknown_source_mapping_cannot_escape_the_frozen_inventory() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options::default());
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    let mut candidate = fixture.candidate(&server.base, &contract);
    let mut unknown = candidate.tables[0].clone();
    unknown.source_data_source = "uncaptured-source".into();
    unknown.destination_table = "uncaptured-destination".into();
    candidate.tables.push(unknown);
    let evaluation = evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: None,
    })
    .unwrap();
    assert_eq!(
        finding(&evaluation, "identity:customers").status,
        FindingStatus::Changed
    );
    assert_eq!(
        finding(&evaluation, "identity:tasks").status,
        FindingStatus::Changed
    );
}

#[test]
fn authorized_destination_only_probes_write_restore_and_never_certify_source_behavior() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options::default());
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let candidate = fixture.candidate(&server.base, &contract);
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    let probe = DisposableDestinationSession::authorize_copy(
        &fixture.store,
        connection.clone(),
        &candidate,
        "explicit-disposable-copy",
    )
    .unwrap();
    let evaluation = evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: Some(&probe),
    })
    .unwrap();
    assert_eq!(evaluation.verdict(), Verdict::Partial);
    assert!(server.writes.load(Ordering::Relaxed) >= 10);
    for obligation in &contract.obligations {
        if !matches!(obligation.scenario, Scenario::EditTrace { .. }) {
            continue;
        }
        let finding = finding(&evaluation, &obligation.id);
        assert_eq!(finding.status, FindingStatus::Unresolved);
        assert!(
            finding
                .detail
                .contains("destination observation only, source comparison unavailable")
        );
        assert!(
            finding.detail.contains("restoration receipts are retained"),
            "{}: {}",
            obligation.id,
            finding.detail
        );
        let trace = finding
            .evidence
            .iter()
            .find_map(|digest| {
                let value: Value = fixture.store.read_json(digest).unwrap();
                (value["kind"] == "destination_probe_trace").then_some(value)
            })
            .expect("destination probe trace must be linked by the unresolved finding");
        assert_eq!(trace["comparison"], "destination_observation_only");
        assert!(trace["run_error"].is_null());
        assert!(trace["validation_error"].is_null());
        assert!(trace["restoration_error"].is_null());
        assert!(trace["counterexample"].is_null());
        assert!(!trace["queries"].as_array().unwrap().is_empty());
        assert!(!trace["receipts"].as_array().unwrap().is_empty());
        if obligation.id == "edits:tasks:T1:double" {
            let observed: Vec<_> = trace["queries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|q| q["actual"].clone())
                .collect();
            assert_eq!(
                observed,
                vec![
                    json!(14.0),
                    json!(-14.0),
                    json!(0.0),
                    json!(-4294967296.0),
                    json!(4294967294.0)
                ]
            );
        }
    }
    let after = evaluate_fixture(&fixture, &server);
    assert_eq!(
        finding(&after, "snapshot:tasks:T1:double").status,
        FindingStatus::Matched
    );
    assert_eq!(
        finding(&after, "snapshot:tasks:T1:customer").status,
        FindingStatus::Matched
    );
}

fn probe_fixture(fixture: &Fixture, server: &HttpControl) -> EvaluatedCandidate {
    let contract = freeze(&fixture.store, &fixture.capture).unwrap();
    let candidate = fixture.candidate(&server.base, &contract);
    let connection = GristReadConnection::new(&server.base, None).unwrap();
    let probe = DisposableDestinationSession::authorize_copy(
        &fixture.store,
        connection.clone(),
        &candidate,
        "explicit-copy",
    )
    .unwrap();
    evaluate(EvaluateRequest {
        store: &fixture.store,
        capture: &fixture.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &[],
        destination_probe: Some(&probe),
    })
    .unwrap()
}

fn retained_probe(fixture: &Fixture, finding: &Finding) -> Value {
    finding
        .evidence
        .iter()
        .find_map(|digest| {
            let value: Value = fixture.store.read_json(digest).unwrap();
            (value["kind"] == "destination_probe_trace").then_some(value)
        })
        .expect("probe receipt must be linked to the finding")
}

#[test]
fn controlled_no_op_inputs_skip_patch_and_undo() {
    let fixture = Fixture::new(json!(7), json!(14), false);
    let server = HttpControl::new(Options {
        estimate: json!(7),
        double: json!(14.0),
        ..Default::default()
    });
    let evaluation = probe_fixture(&fixture, &server);
    let finding = finding(&evaluation, "edits:tasks:T1:double");
    let trace = retained_probe(&fixture, finding);
    assert_eq!(finding.status, FindingStatus::Unresolved);
    assert_eq!(trace["forward_writes"], 4);
    assert_eq!(trace["restoration_writes"], 4);
    assert_eq!(trace["skipped_edits"].as_array().unwrap().len(), 1);
    assert_eq!(trace["skipped_edits"][0]["kind"], "declared_no_op");
    assert!(
        trace["validation_error"].is_null(),
        "{}",
        trace["validation_error"]
    );
    assert!(trace["run_error"].is_null());
    assert_eq!(trace["queries"].as_array().unwrap().len(), 5);
    assert_eq!(server.writes.load(Ordering::Relaxed), 12);
}

#[test]
fn unexplained_native_revision_changes_still_block_probe_assurance() {
    let fixture = Fixture::new(json!(3), json!(6), false);
    let server = HttpControl::new(Options {
        unexpected_revision: true,
        ..Default::default()
    });
    let evaluation = probe_fixture(&fixture, &server);
    let finding = finding(&evaluation, "edits:tasks:T1:double");
    let trace = retained_probe(&fixture, finding);
    assert_eq!(finding.status, FindingStatus::Unresolved);
    assert!(
        trace["validation_error"]
            .as_str()
            .unwrap()
            .contains("action history does not match")
    );
    assert!(!trace["queries"].as_array().unwrap().is_empty());
    assert_eq!(evaluation.verdict(), Verdict::Partial);
}

#[test]
fn different_large_native_integers_do_not_match_captured_values() {
    let fixture = Fixture::new(json!(9007199254740992u64), json!(0), false);
    let server = HttpControl::new(Options {
        estimate: json!(9007199254740993u64),
        double: json!(0),
        ..Default::default()
    });
    assert_eq!(
        finding(
            &evaluate_fixture(&fixture, &server),
            "snapshot:tasks:T1:estimate"
        )
        .status,
        FindingStatus::Changed
    );
}
