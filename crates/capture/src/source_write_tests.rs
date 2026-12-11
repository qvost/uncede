//! A loopback protocol simulator, not a native Notion qualification.
use super::*;
use crate::provision::provision;
use crate::{NotionCaptureRequest, ParentPageGrant, ProvisionFixtureRequest, capture_notion};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use uncede_artifact::{EvidenceRequirement, Obligation, SourceScope};

const PARENT: &str = "00000000-0000-4000-8000-000000000001";
const CHILD: &str = "50000000-0000-4000-8000-000000000002";
const CDB: &str = "20000000-0000-4000-8000-000000000001";
const TDB: &str = "20000000-0000-4000-8000-000000000002";
const CUSTOMERS: &str = "10000000-0000-4000-8000-000000000001";
const TASKS: &str = "10000000-0000-4000-8000-000000000002";
const C1: &str = "30000000-0000-4000-8000-000000000001";
const C2: &str = "30000000-0000-4000-8000-000000000002";
const T1: &str = "40000000-0000-4000-8000-000000000001";

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!(
            "uncede-notion-source-protocol-{}",
            uuid::Uuid::new_v4()
        )))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    AmbiguousCreate,
    AmbiguousPatch,
    ConcurrentPatch,
    WrongQueryIdentity,
    RejectSecondCreate,
    MoveDatabaseAfterPatch,
    MoveNativeChildAfterPatch,
}

#[derive(Clone)]
struct Seen {
    method: String,
    path: String,
    body: Value,
}

struct Simulated {
    schemas: BTreeMap<String, Value>,
    pages: BTreeMap<String, Value>,
    databases: Vec<String>,
    containers: BTreeMap<String, Value>,
    children_override: Option<Vec<String>>,
    auxiliary_children: Vec<Value>,
    requests: Vec<Seen>,
    creates: usize,
    patches: usize,
    clock: u32,
    fault: Fault,
    drift_pending: bool,
}

impl Simulated {
    fn new(fault: Fault) -> Self {
        Self {
            schemas: BTreeMap::new(),
            pages: BTreeMap::new(),
            databases: vec![],
            containers: BTreeMap::new(),
            children_override: None,
            auxiliary_children: vec![],
            requests: vec![],
            creates: 0,
            patches: 0,
            clock: 0,
            fault,
            drift_pending: false,
        }
    }

    fn marker(&mut self) -> String {
        self.clock += 1;
        format!("2026-12-06T00:00:{:02}.000Z", self.clock)
    }

    fn handle(&mut self, method: &str, path: &str, body: Value) -> Option<(u16, Value)> {
        self.requests.push(Seen {
            method: method.into(),
            path: path.into(),
            body: body.clone(),
        });
        let path = path.split('?').next().unwrap();
        if method == "GET" && path == format!("/v1/pages/{PARENT}") {
            return Some((
                200,
                json!({"object":"page","id":PARENT,"in_trash":false,"archived":false}),
            ));
        }
        if method == "GET"
            && [
                format!("/v1/blocks/{PARENT}/children"),
                format!("/v1/blocks/{CHILD}/children"),
            ]
            .contains(&path.to_owned())
        {
            let parent = path.split('/').nth(3).unwrap();
            let children = self.children_override.as_ref().unwrap_or(&self.databases);
            let mut blocks: Vec<Value> = children
                .iter()
                .filter(|id| {
                    self.children_override.is_some()
                        || self.containers[*id]["parent"]["page_id"] == parent
                })
                .map(|id| json!({"object":"block","id":id,"type":"child_database"}))
                .collect();
            if parent == PARENT {
                blocks.extend(self.auxiliary_children.clone());
                if self.pages.contains_key(CHILD) {
                    blocks.push(json!({"object":"block","id":CHILD,"type":"child_page"}));
                }
            }
            return Some((200, list(blocks)));
        }
        if method == "POST" && path == "/v1/databases" {
            let parent = if self.pages.contains_key(CHILD) {
                CHILD
            } else {
                PARENT
            };
            assert_eq!(body["parent"]["page_id"], parent);
            self.creates += 1;
            if self.fault == Fault::RejectSecondCreate && !self.databases.is_empty() {
                return Some((400, json!({"object":"error","code":"validation_error"})));
            }
            let (database, source) = match self.databases.len() {
                0 => (CDB.to_owned(), CUSTOMERS.to_owned()),
                1 => (TDB.to_owned(), TASKS.to_owned()),
                index => (
                    format!("20000000-0000-4000-8000-{:012}", index + 1),
                    format!("10000000-0000-4000-8000-{:012}", index + 1),
                ),
            };
            let mut properties = serde_json::Map::new();
            for (name, value) in body["initial_data_source"]["properties"]
                .as_object()
                .unwrap()
            {
                let (kind, definition) = value.as_object().unwrap().iter().next().unwrap();
                let id = match name.as_str() {
                    "Name" => "title".to_owned(),
                    "Code" => "code".to_owned(),
                    "Active" => "active".to_owned(),
                    "Estimate" => "estM".to_owned(),
                    "Customer" => "cust".to_owned(),
                    "Double" => "f%3ArM".to_owned(),
                    _ if self.pages.contains_key(CHILD) => name.to_ascii_lowercase(),
                    _ => panic!("unexpected legacy schema"),
                };
                properties.insert(
                    name.clone(),
                    json!({"id":id,"name":name,"type":kind,kind:definition}),
                );
            }
            self.schemas.insert(source.clone(),json!({"object":"data_source","id":source,"parent":{"type":"database_id","database_id":database},"properties":properties}));
            self.databases.push(database.clone());
            let container = json!({"object":"database","id":database,"parent":{"type":"page_id","page_id":parent},"data_sources":[{"id":source,"name":"fixture"}]});
            self.containers.insert(database, container.clone());
            if self.fault == Fault::AmbiguousCreate {
                return Some((503, json!({"object":"error","code":"service_unavailable"})));
            }
            return Some((200, container));
        }
        if method == "GET" && path.starts_with("/v1/databases/") {
            return self
                .containers
                .get(path.rsplit('/').next().unwrap())
                .cloned()
                .map(|value| (200, value));
        }
        if method == "GET" && path.starts_with("/v1/data_sources/") {
            return Some((200, self.schemas[path.rsplit('/').next().unwrap()].clone()));
        }
        if method == "POST" && path.ends_with("/query") {
            let source = path.split('/').nth(3).unwrap();
            let rows = self
                .pages
                .values()
                .filter(|page| page["parent"]["data_source_id"] == source)
                .map(wire_page)
                .collect();
            return Some((200, list(rows)));
        }
        if method == "POST" && path == "/v1/pages" {
            self.creates += 1;
            if body["parent"]["type"] == "page_id" {
                assert_eq!(body["parent"]["page_id"], PARENT);
                assert!(!self.pages.contains_key(CHILD));
                let page = json!({"object":"page","id":CHILD,"parent":body["parent"],"properties":body["properties"],"last_edited_time":self.marker(),"in_trash":false});
                self.pages.insert(CHILD.into(), page.clone());
                if self.fault == Fault::AmbiguousCreate {
                    return Some((503, json!({"object":"error","code":"service_unavailable"})));
                }
                return Some((200, page));
            }
            let source = body["parent"]["data_source_id"].as_str().unwrap();
            let id = if self.pages.contains_key(CHILD) {
                format!("60000000-0000-4000-8000-{:012}", self.creates)
            } else if source == TASKS {
                T1.into()
            } else if self.pages.contains_key(C1) {
                C2.into()
            } else {
                C1.into()
            };
            let mut properties = serde_json::Map::new();
            for (name, schema) in self.schemas[source]["properties"].as_object().unwrap() {
                let kind = schema["type"].as_str().unwrap();
                let value = if kind == "formula" {
                    json!({"type":"number","number":6})
                } else {
                    body["properties"][name][kind].clone()
                };
                properties.insert(name.clone(), page_property(schema, value));
            }
            let marker = self.marker();
            let page = json!({"object":"page","id":id,"parent":{"type":"data_source_id","data_source_id":source},"last_edited_time":marker,"properties":properties,"in_trash":false,"archived":false});
            self.pages.insert(id, page.clone());
            return Some((200, page));
        }
        if path.starts_with("/v1/pages/") {
            let parts: Vec<_> = path.split('/').collect();
            let id = parts[3];
            if method == "PATCH" {
                self.patches += 1;
                let source = self.pages[id]["parent"]["data_source_id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                for (property, value) in body["properties"].as_object().unwrap() {
                    let (name, schema) = self.schemas[&source]["properties"]
                        .as_object()
                        .unwrap()
                        .iter()
                        .find(|(_, schema)| schema["id"] == property.as_str())
                        .unwrap();
                    let kind = schema["type"].as_str().unwrap();
                    self.pages.get_mut(id).unwrap()["properties"][name] =
                        page_property(schema, value[kind].clone());
                }
                // These literal simulated answers test transport only. They are not native evidence.
                if source == TASKS {
                    let estimate = self.pages[id]["properties"]["Estimate"]["number"].as_i64();
                    let result = match estimate {
                        Some(3) => json!(6),
                        Some(7) => json!(14),
                        Some(11) => json!(22),
                        _ => Value::Null,
                    };
                    self.pages.get_mut(id).unwrap()["properties"]["Double"]["formula"]["number"] =
                        result;
                }
                let marker = self.marker();
                self.pages.get_mut(id).unwrap()["last_edited_time"] = json!(marker);
                if self.fault == Fault::AmbiguousPatch {
                    return None;
                }
                if self.fault == Fault::ConcurrentPatch {
                    self.drift_pending = true;
                }
                if self.fault == Fault::MoveDatabaseAfterPatch {
                    self.containers.get_mut(TDB).unwrap()["parent"]["page_id"] =
                        json!(PARENT.replace("0001", "0099"));
                }
                if self.fault == Fault::MoveNativeChildAfterPatch {
                    self.pages.get_mut(CHILD).unwrap()["parent"]["page_id"] = json!(C1);
                }
                return Some((200, wire_page(&self.pages[id])));
            }
            if method == "GET" && parts.len() == 4 {
                if self.drift_pending {
                    self.drift_pending = false;
                    let marker = self.marker();
                    self.pages.get_mut(id).unwrap()["last_edited_time"] = json!(marker);
                }
                return Some((200, wire_page(&self.pages[id])));
            }
            if method == "GET" && parts.get(4) == Some(&"properties") {
                let property = parts[5];
                let value = self.pages[id]["properties"]
                    .as_object()
                    .unwrap()
                    .values()
                    .find(|v| v["id"] == property)
                    .unwrap();
                let kind = value["type"].as_str().unwrap();
                let returned_id = if self.fault == Fault::WrongQueryIdentity {
                    "wrong-property"
                } else {
                    property
                };
                if kind == "relation"
                    && path_query(&self.requests.last().unwrap().path)
                        .get("page_size")
                        .map(String::as_str)
                        == Some("25")
                {
                    let query = path_query(&self.requests.last().unwrap().path);
                    let offset = match query.get("start_cursor").map(String::as_str) {
                        None => 0,
                        Some("fixture-private-continuation") => 25,
                        _ => return Some((400, json!({"object":"error"}))),
                    };
                    let values = value[kind].as_array().unwrap();
                    let more = values.len() > offset + 25;
                    let items: Vec<_> = values.iter().skip(offset).take(25)
                        .map(|item| json!({"object":"property_item","id":returned_id,"type":kind,kind:item})).collect();
                    let mut response = list(items);
                    response["has_more"] = json!(more);
                    response["next_cursor"] = if more {
                        json!("fixture-private-continuation")
                    } else {
                        Value::Null
                    };
                    response["property_item"] = json!({"next_url":null});
                    return Some((200, response));
                }
                return Some((
                    200,
                    if matches!(kind, "title" | "rich_text" | "relation") {
                        list(value[kind].as_array().unwrap().iter().map(|item|json!({"object":"property_item","id":returned_id,"type":kind,kind:item})).collect())
                    } else {
                        json!({"object":"property_item","id":returned_id,"type":kind,kind:value[kind]})
                    },
                ));
            }
        }
        Some((404, json!({"object":"error","code":"object_not_found"})))
    }
}

fn page_property(schema: &Value, mut value: Value) -> Value {
    let kind = schema["type"].as_str().unwrap();
    if matches!(kind, "title" | "rich_text") {
        for segment in value.as_array_mut().unwrap() {
            segment["plain_text"] = segment["text"]["content"].clone();
            segment["href"] = Value::Null;
            segment["annotations"] = json!({"bold":false,"italic":false,"strikethrough":false,"underline":false,"code":false,"color":"default"});
        }
    }
    let mut result = json!({"id":schema["id"],"type":kind,kind:value});
    if kind == "relation" {
        result["has_more"] = json!(false);
    }
    result
}

fn path_query(path: &str) -> BTreeMap<String, String> {
    url::form_urlencoded::parse(
        path.split_once('?')
            .map(|(_, query)| query)
            .unwrap_or("")
            .as_bytes(),
    )
    .into_owned()
    .collect()
}

fn wire_page(page: &Value) -> Value {
    let mut page = page.clone();
    for property in page["properties"].as_object_mut().unwrap().values_mut() {
        if property["type"] == "relation" {
            let values = property["relation"].as_array_mut().unwrap();
            let more = values.len() > 25;
            values.truncate(25);
            property["has_more"] = json!(more);
        }
    }
    page
}

fn list(results: Vec<Value>) -> Value {
    json!({"object":"list","results":results,"has_more":false,"next_cursor":null,"request_status":{"type":"complete"}})
}

struct Server {
    base: url::Url,
    state: Arc<Mutex<Simulated>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn new(fault: Fault) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let state = Arc::new(Mutex::new(Simulated::new(fault)));
        let data = state.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !stopped.load(Ordering::Relaxed) && Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(_) => return,
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                loop {
                    let mut byte = [0u8; 1];
                    if stream.read_exact(&mut byte).is_err() {
                        return;
                    }
                    request.push(byte[0]);
                    if request.ends_with(b"\r\n\r\n") {
                        break;
                    }
                    assert!(request.len() < 64 * 1024);
                }
                let header = String::from_utf8(request).unwrap();
                assert!(header.lines().any(|line| {
                    line.eq_ignore_ascii_case(&format!("Notion-Version: {NOTION_API_VERSION}"))
                }));
                let mut first = header.lines().next().unwrap().split_whitespace();
                let method = first.next().unwrap();
                let path = first.next().unwrap();
                let length: usize = header
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, value)| value.trim().parse().ok())
                    .unwrap_or(0);
                assert!(length < 1024 * 1024);
                let mut bytes = vec![0; length];
                if stream.read_exact(&mut bytes).is_err() {
                    return;
                }
                let body = if bytes.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&bytes).unwrap()
                };
                let response = data.lock().unwrap().handle(method, path, body);
                if let Some((status, value)) = response {
                    let body = serde_json::to_vec(&value).unwrap();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                }
            }
        });
        Self {
            base,
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn connection(&self) -> NotionConnection {
        NotionConnection::local_test(self.base.clone())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            handle.join().unwrap();
        }
    }
}

fn bounds() -> CaptureBounds {
    CaptureBounds {
        max_elapsed: Duration::from_secs(10),
        request_timeout: Duration::from_secs(2),
        ..CaptureBounds::default()
    }
}

fn many_reference_model(server: &Server, root: &Path) -> CapturedFixture {
    let fixture = setup(server, &root.join("setup"));
    {
        let mut state = server.state.lock().unwrap();
        for index in 3..=27 {
            let id = format!("30000000-0000-4000-8000-{index:012}");
            let mut page = state.pages[C1].clone();
            page["id"] = json!(id);
            page["properties"]["Code"]["rich_text"][0]["plain_text"] =
                json!(format!("person-{index}"));
            page["properties"]["Code"]["rich_text"][0]["text"]["content"] =
                json!(format!("person-{index}"));
            state.pages.insert(id, page);
        }
        state.pages.get_mut(T1).unwrap()["properties"]["Customer"]["relation"] = json!(
            (1..=26)
                .map(|index| json!({"id":format!("30000000-0000-4000-8000-{index:012}")}))
                .collect::<Vec<_>>()
        );
    }
    let capture = captured(server, &fixture, &root.join("capture"));
    let mut model =
        CapturedFixture::read_with_profile(&capture, BehaviorProfile::RefListV1).unwrap();
    // Lower-level protocol test only. Public grants separately require every created page.
    model.fixture = Some(FixtureAuthority::Legacy(fixture));
    model
}

#[test]
fn paginated_relation_write_and_restoration_preserve_all_targets_without_cursor_bytes() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let model = many_reference_model(&server, &root.0);
    assert_eq!(
        model.complete_relations[&(T1.into(), "cust".into())]["relation"]
            .as_array()
            .unwrap()
            .len(),
        26
    );
    let directory = root.0.join("trace");
    let journal = SourceJournal::open(&directory).unwrap();
    let store = ObjectStore::new(&directory);
    let connection = server.connection();
    let mut http = WriteTransport::new(
        &connection,
        bounds(),
        store.clone(),
        &EvidenceOrigin::Synthetic,
    )
    .unwrap();
    let mut active = ActiveTrace {
        obligation: "membership".into(),
        pending_patch: false,
        originals: BTreeMap::new(),
        expected: model.pages.clone(),
        relations: model.relations(),
    };
    let before =
        server.state.lock().unwrap().pages[T1]["properties"]["Customer"]["relation"].clone();
    let changed = json!({"relation":before.as_array().unwrap()[..25].to_vec()});
    let receipts = patch(
        &model,
        &mut http,
        &journal,
        &mut active,
        &task(),
        "cust",
        changed,
    )
    .unwrap();
    assert_eq!(receipts.len(), 2);
    restore_trace(&model, &mut http, &journal, &mut active).unwrap();
    assert_eq!(
        server.state.lock().unwrap().pages[T1]["properties"]["Customer"]["relation"],
        before
    );
    assert!(!active.pending_patch);
    let receipts =
        crate::source_property::query(&mut http, &journal, &task(), "cust", true).unwrap();
    assert_eq!(receipts.len(), 2);
    assert_eq!(
        receipts[0]
            .enumeration
            .as_ref()
            .unwrap()
            .next_receipt
            .as_deref(),
        Some(receipts[1].id.as_str())
    );
    assert!(receipts[1].request.query["start_cursor"][0].starts_with("sha256:"));
    assert!(
        server
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|r| r.path.contains("start_cursor=fixture-private-continuation"))
    );
    for entry in std::fs::read_dir(directory.join("objects")).unwrap() {
        let raw = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(
            !raw.windows(b"fixture-private-continuation".len())
                .any(|w| w == b"fixture-private-continuation")
        );
    }
}

#[test]
fn complete_relation_guard_rejects_hidden_twenty_sixth_target_drift_before_patch() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let model = many_reference_model(&server, &root.0);
    let directory = root.0.join("trace");
    let journal = SourceJournal::open(&directory).unwrap();
    let connection = server.connection();
    let mut http = WriteTransport::new(
        &connection,
        bounds(),
        ObjectStore::new(&directory),
        &EvidenceOrigin::Synthetic,
    )
    .unwrap();
    let mut active = ActiveTrace {
        obligation: "membership".into(),
        pending_patch: false,
        originals: BTreeMap::new(),
        expected: model.pages.clone(),
        relations: model.relations(),
    };
    server.state.lock().unwrap().pages.get_mut(T1).unwrap()["properties"]["Customer"]["relation"]
        [25]["id"] = json!("30000000-0000-4000-8000-000000000027");
    let error = patch(
        &model,
        &mut http,
        &journal,
        &mut active,
        &task(),
        "cust",
        json!({"relation":[]}),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("complete relation changed"),
        "{error:#}"
    );
    assert_eq!(server.state.lock().unwrap().patches, 0);
    assert!(!active.pending_patch);
}

fn setup(server: &Server, output: &Path) -> ProvisionedFixture {
    provision(
        ProvisionFixtureRequest {
            grant: ParentPageGrant::authorize(PARENT, true).unwrap(),
            output: output.into(),
            bounds: bounds(),
        },
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap()
}

fn captured(server: &Server, fixture: &ProvisionedFixture, output: &Path) -> SealedCapture {
    let capture = capture_notion(
        NotionCaptureRequest {
            scope: SourceScope {
                instance: fixture.scope.instance.clone(),
                data_sources: fixture.scope.data_sources.clone(),
            },
            output: output.into(),
            bounds: bounds(),
        },
        &server.connection(),
    )
    .unwrap();
    assert_eq!(capture.manifest.origin, EvidenceOrigin::Synthetic);
    assert!(
        capture.manifest.limits.is_empty(),
        "{:?}",
        capture.manifest.limits
    );
    capture
}

fn task() -> RecordRef {
    RecordRef {
        data_source: TASKS.into(),
        id: T1.into(),
    }
}
fn customer(id: &str) -> RecordRef {
    RecordRef {
        data_source: CUSTOMERS.into(),
        id: id.into(),
    }
}

fn contract(capture: &SealedCapture) -> BehaviorContract {
    BehaviorContract {
        format_version: FORMAT_VERSION,
        capture: capture.root.clone(),
        behavior_profile: Default::default(),
        inventory: vec![],
        inputs: Default::default(),
        obligations: vec![
            Obligation {
                id: "formula-actual-native-replies".into(),
                required: true,
                evidence: EvidenceRequirement::NativeTrace,
                scenario: Scenario::EditTrace {
                    steps: vec![
                        TraceStep::Edit {
                            edit: Edit::SetField {
                                record: task(),
                                property: "estM".into(),
                                value: json!(7),
                            },
                        },
                        TraceStep::Query {
                            query: Query::Field {
                                record: task(),
                                property: "f%3ArM".into(),
                            },
                        },
                        TraceStep::Edit {
                            edit: Edit::SetField {
                                record: task(),
                                property: "estM".into(),
                                value: json!(11),
                            },
                        },
                        TraceStep::Query {
                            query: Query::Field {
                                record: task(),
                                property: "f%3ArM".into(),
                            },
                        },
                    ],
                },
            },
            Obligation {
                id: "identity-after-rename".into(),
                required: true,
                evidence: EvidenceRequirement::NativeTrace,
                scenario: Scenario::EditTrace {
                    steps: vec![
                        TraceStep::Query {
                            query: Query::Reference {
                                record: task(),
                                property: "cust".into(),
                            },
                        },
                        TraceStep::Edit {
                            edit: Edit::SetField {
                                record: customer(C2),
                                property: "title".into(),
                                value: json!("Renamed Acme"),
                            },
                        },
                        TraceStep::Query {
                            query: Query::Reference {
                                record: task(),
                                property: "cust".into(),
                            },
                        },
                        TraceStep::Query {
                            query: Query::Field {
                                record: customer(C2),
                                property: "title".into(),
                            },
                        },
                        TraceStep::Edit {
                            edit: Edit::SetReference {
                                record: task(),
                                property: "cust".into(),
                                target: Some(customer(C1)),
                            },
                        },
                        TraceStep::Query {
                            query: Query::Reference {
                                record: task(),
                                property: "cust".into(),
                            },
                        },
                    ],
                },
            },
        ],
    }
}

#[test]
fn disposable_grant_rejects_unsafe_parent_urls_and_missing_authority() {
    assert!(ParentPageGrant::authorize(PARENT, false).is_err());
    assert!(
        ParentPageGrant::authorize(
            "https://evil.invalid/00000000000040008000000000000001",
            true
        )
        .is_err()
    );
    assert!(
        ParentPageGrant::authorize(
            "https://user:secret@notion.so/00000000000040008000000000000001",
            true
        )
        .is_err()
    );
    assert!(ParentPageGrant::authorize("https://notion.so/éééééééééééééééééééé", true).is_err());
    assert_eq!(
        ParentPageGrant::authorize(
            &format!("https://www.notion.so/Test-{}", PARENT.replace('-', "")),
            true
        )
        .unwrap()
        .parent_page(),
        PARENT
    );
    assert_eq!(
        ParentPageGrant::authorize(&format!("https://notion.so/{PARENT}"), true)
            .unwrap()
            .parent_page(),
        PARENT
    );
    assert_eq!(
        ParentPageGrant::authorize(
            "https://app.notion.com/p/42ea751bc12b801385d8f29e27e0c40e?source=copy_link",
            true
        )
        .unwrap()
        .parent_page(),
        "42ea751b-c12b-8013-85d8-f29e27e0c40e"
    );
    assert!(
        ParentPageGrant::authorize(
            "https://app.notion.com.evil.invalid/p/42ea751bc12b801385d8f29e27e0c40e",
            true
        )
        .is_err()
    );
}

#[test]
fn synthetic_protocol_provisioning_is_scoped_durable_and_reuses_recorded_ids() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let first = setup(&server, &root.0);
    let second = setup(&server, &root.0);
    assert_eq!(first.run_id, second.run_id);
    assert_eq!(first.pages, second.pages);
    assert_eq!(first.origin, EvidenceOrigin::Synthetic);
    let state = server.state.lock().unwrap();
    assert_eq!(state.creates, 5);
    assert_eq!(
        state.pages[C1]["properties"]["Name"]["title"][0]["plain_text"],
        "Acme"
    );
    assert_eq!(
        state.pages[C2]["properties"]["Name"]["title"][0]["plain_text"],
        "Acme"
    );
    assert_eq!(
        state.pages[T1]["properties"]["Customer"]["relation"][0]["id"],
        C2
    );
    let post = state
        .requests
        .iter()
        .find(|r| r.method == "POST" && r.path == "/v1/databases")
        .unwrap();
    assert_eq!(post.body["parent"]["page_id"], PARENT);
    let journal = SourceJournal::open(&root.0).unwrap();
    assert_eq!(
        journal
            .get::<String>("customers_data_source")
            .unwrap()
            .as_deref(),
        Some(CUSTOMERS)
    );
    assert_eq!(journal.get::<String>("T1").unwrap().as_deref(), Some(T1));
}

#[test]
fn ambiguous_create_never_retries_the_post_or_recreates_it_on_resume() {
    let root = Temp::new();
    let server = Server::new(Fault::AmbiguousCreate);
    let attempt = || {
        provision(
            ProvisionFixtureRequest {
                grant: ParentPageGrant::authorize(PARENT, true).unwrap(),
                output: root.0.clone(),
                bounds: bounds(),
            },
            &server.connection(),
            EvidenceOrigin::Synthetic,
        )
    };
    assert!(attempt().is_err());
    assert!(attempt().is_err());
    assert_eq!(server.state.lock().unwrap().creates, 1);
    let journal = SourceJournal::open(&root.0).unwrap();
    assert_eq!(
        journal
            .get::<bool>("pending_create:customers_database")
            .unwrap(),
        Some(true)
    );
}

#[test]
fn native_public_write_api_rejects_loopback_and_synthetic_evidence() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    assert!(
        crate::provision_customers_tasks(
            ProvisionFixtureRequest {
                grant: ParentPageGrant::authorize(PARENT, true).unwrap(),
                output: root.0.join("blocked"),
                bounds: bounds()
            },
            &server.connection()
        )
        .is_err()
    );
    assert!(server.state.lock().unwrap().requests.is_empty());
    let fixture = setup(&server, &root.0.join("setup"));
    let capture = captured(&server, &fixture, &root.0.join("capture"));
    assert!(
        DisposableSourceSession::authorize_fixture(root.0.join("setup"), &capture, true).is_err()
    );
}

#[test]
fn actual_step_receipts_stay_synthetic_in_protocol_tests_and_restore_all_edits() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let fixture = setup(&server, &root.0.join("setup"));
    let capture = captured(&server, &fixture, &root.0.join("capture"));
    let frozen = contract(&capture);
    let session = DisposableSourceSession::authorize(
        &root.0.join("setup"),
        &capture,
        true,
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    let output = root.0.join("traces");
    let result = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &frozen,
            session: &session,
            output: output.clone(),
            bounds: bounds(),
        },
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    assert!(result.complete && result.restoration_verified);
    assert_eq!(result.traces.len(), 2);
    let store = ObjectStore::new(&output);
    for (index, digest) in result.traces.iter().enumerate() {
        let trace: SourceTraceEvidence = store.read_json(digest).unwrap();
        assert_eq!(trace.origin, EvidenceOrigin::Synthetic);
        assert_eq!(trace.capture, capture.root);
        let Scenario::EditTrace { steps } = &frozen.obligations[index].scenario else {
            panic!()
        };
        assert_eq!(&trace.steps, steps);
        assert_eq!(trace.observations.len(), steps.len());
        for (step, receipt) in trace.observations.iter().enumerate() {
            assert!(
                matches!(&receipt.kind,ObservationKind::SourceTrace{trace:id,step:index} if id==&trace.obligation && step==*index)
            );
            assert!(receipt.observed_ms >= capture.manifest.interval.finished_ms);
            assert!(receipt.request.query.is_empty());
            assert_eq!(receipt.request.headers.len(), 1);
            assert_eq!(
                receipt.request.headers["Notion-Version"],
                NOTION_API_VERSION
            );
        }
    }
    let state = server.state.lock().unwrap();
    assert_eq!(state.pages[T1]["properties"]["Estimate"]["number"], 3);
    assert_eq!(
        state.pages[T1]["properties"]["Double"]["formula"]["number"],
        6
    );
    assert_eq!(
        state.pages[C2]["properties"]["Name"]["title"][0]["plain_text"],
        "Acme"
    );
    assert_eq!(
        state.pages[T1]["properties"]["Customer"]["relation"][0]["id"],
        C2
    );
    let patches = state.patches;
    drop(state);
    // Replay reuses the immutable completed traces and verifies the restored live state.
    let resumed = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &frozen,
            session: &session,
            output,
            bounds: bounds(),
        },
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    assert_eq!(resumed.traces, result.traces);
    assert_eq!(server.state.lock().unwrap().patches, patches);
}

#[test]
fn ambiguous_patch_retains_intent_without_blind_restore_or_trace_admission() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let fixture = setup(&server, &root.0.join("setup"));
    let capture = captured(&server, &fixture, &root.0.join("capture"));
    server.state.lock().unwrap().fault = Fault::AmbiguousPatch;
    let frozen = contract(&capture);
    let session = DisposableSourceSession::authorize(
        &root.0.join("setup"),
        &capture,
        true,
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    let output = root.0.join("traces");
    let run = || {
        record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &frozen,
                session: &session,
                output: output.clone(),
                bounds: bounds(),
            },
            &server.connection(),
            EvidenceOrigin::Synthetic,
        )
    };
    let result = run().unwrap();
    assert!(!result.complete && !result.restoration_verified);
    assert!(result.traces.is_empty());
    assert_eq!(server.state.lock().unwrap().patches, 1);
    assert!(run().is_err());
    assert_eq!(server.state.lock().unwrap().patches, 1);
    let journal = SourceJournal::open(&output).unwrap();
    let pending = journal
        .get::<Option<ActiveTrace>>("active_trace")
        .unwrap()
        .flatten()
        .unwrap();
    assert!(pending.pending_patch);
    assert!(journal.count().unwrap() > 0);
}

#[test]
fn concurrent_edit_marker_change_blocks_restoration_and_unscoped_edits_block_before_writes() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let fixture = setup(&server, &root.0.join("setup"));
    let capture = captured(&server, &fixture, &root.0.join("capture"));
    let mut frozen = contract(&capture);
    let session = DisposableSourceSession::authorize(
        &root.0.join("setup"),
        &capture,
        true,
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    if let Scenario::EditTrace { steps } = &mut frozen.obligations[0].scenario {
        steps.insert(
            0,
            TraceStep::Edit {
                edit: Edit::SetField {
                    record: RecordRef {
                        data_source: TASKS.into(),
                        id: PARENT.into(),
                    },
                    property: "estM".into(),
                    value: json!(7),
                },
            },
        );
    }
    assert!(
        record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &frozen,
                session: &session,
                output: root.0.join("outside"),
                bounds: bounds()
            },
            &server.connection(),
            EvidenceOrigin::Synthetic
        )
        .is_err()
    );
    assert_eq!(server.state.lock().unwrap().patches, 0);
    server.state.lock().unwrap().fault = Fault::ConcurrentPatch;
    let frozen = contract(&capture);
    let result = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &frozen,
            session: &session,
            output: root.0.join("traces"),
            bounds: bounds(),
        },
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    assert!(!result.complete && !result.restoration_verified);
    assert!(result.traces.is_empty());
    assert_eq!(server.state.lock().unwrap().patches, 1);
}

#[test]
fn wrong_property_reply_is_not_admitted_but_confirmed_edits_are_restored() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let fixture = setup(&server, &root.0.join("setup"));
    let capture = captured(&server, &fixture, &root.0.join("capture"));
    let frozen = contract(&capture);
    let session = DisposableSourceSession::authorize(
        &root.0.join("setup"),
        &capture,
        true,
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    server.state.lock().unwrap().fault = Fault::WrongQueryIdentity;
    let result = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &frozen,
            session: &session,
            output: root.0.join("traces"),
            bounds: bounds(),
        },
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    assert!(!result.complete && result.restoration_verified);
    assert!(result.traces.is_empty());
    assert_eq!(
        server.state.lock().unwrap().pages[T1]["properties"]["Estimate"]["number"],
        3
    );
}

#[test]
fn moved_database_after_partial_setup_blocks_resume_before_another_create() {
    for stale_listing in [false, true] {
        let root = Temp::new();
        let server = Server::new(Fault::RejectSecondCreate);
        let attempt = || {
            provision(
                ProvisionFixtureRequest {
                    grant: ParentPageGrant::authorize(PARENT, true).unwrap(),
                    output: root.0.clone(),
                    bounds: bounds(),
                },
                &server.connection(),
                EvidenceOrigin::Synthetic,
            )
        };
        assert!(attempt().is_err());
        let mut state = server.state.lock().unwrap();
        assert_eq!(state.databases, vec![CDB]);
        assert!(state.pages.is_empty());
        let creates = state.creates;
        state.fault = Fault::None;
        state.containers.get_mut(CDB).unwrap()["parent"]["page_id"] =
            json!(PARENT.replace("0001", "0099"));
        if stale_listing {
            state.children_override = Some(vec![CDB.into()]);
        }
        drop(state);
        let error = attempt().unwrap_err().to_string();
        assert!(error.contains("parent"), "{error}");
        assert_eq!(server.state.lock().unwrap().creates, creates);
        let journal = SourceJournal::open(&root.0).unwrap();
        assert_eq!(
            journal
                .get::<String>("customers_database")
                .unwrap()
                .as_deref(),
            Some(CDB)
        );
        assert_eq!(
            journal
                .get::<bool>("pending_create:tasks_database")
                .unwrap(),
            Some(false)
        );
    }
}

#[test]
fn moved_database_or_reparented_source_after_capture_blocks_probe_before_patch() {
    for corruption in 0..4 {
        let root = Temp::new();
        let server = Server::new(Fault::None);
        let fixture = setup(&server, &root.0.join("setup"));
        let capture = captured(&server, &fixture, &root.0.join("capture"));
        let frozen = contract(&capture);
        let session = DisposableSourceSession::authorize(
            &root.0.join("setup"),
            &capture,
            true,
            EvidenceOrigin::Synthetic,
        )
        .unwrap();
        let mut state = server.state.lock().unwrap();
        match corruption {
            0 | 1 => {
                state.containers.get_mut(TDB).unwrap()["parent"]["page_id"] =
                    json!(PARENT.replace("0001", "0099"));
                if corruption == 1 {
                    state.children_override = Some(vec![CDB.into(), TDB.into()]);
                }
            }
            2 => {
                state.schemas.get_mut(TASKS).unwrap()["parent"]["database_id"] = json!(CDB);
            }
            3 => {
                state.containers.get_mut(TDB).unwrap()["data_sources"] =
                    json!([{"id":CUSTOMERS,"name":"other"}]);
            }
            _ => unreachable!(),
        }
        drop(state);
        let result = record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &frozen,
                session: &session,
                output: root.0.join("traces"),
                bounds: bounds(),
            },
            &server.connection(),
            EvidenceOrigin::Synthetic,
        );
        assert!(result.is_err());
        assert_eq!(server.state.lock().unwrap().patches, 0);
    }
}

#[test]
fn moving_database_during_trace_blocks_later_edit_and_restoration_writes() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let fixture = setup(&server, &root.0.join("setup"));
    let capture = captured(&server, &fixture, &root.0.join("capture"));
    let frozen = contract(&capture);
    let session = DisposableSourceSession::authorize(
        &root.0.join("setup"),
        &capture,
        true,
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    server.state.lock().unwrap().fault = Fault::MoveDatabaseAfterPatch;
    let result = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &frozen,
            session: &session,
            output: root.0.join("traces"),
            bounds: bounds(),
        },
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    assert!(!result.complete && !result.restoration_verified);
    assert!(result.traces.is_empty());
    assert_eq!(server.state.lock().unwrap().patches, 1);
}

#[test]
fn capture_keeps_precise_numeric_lexemes_without_a_checker_dependency() {
    let literal = "9007199254740993.0000000000000001";
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let fixture = setup(&server, &root.0.join("setup"));
    server.state.lock().unwrap().pages.get_mut(T1).unwrap()["vendor_extension"] =
        serde_json::from_str(literal).unwrap();
    let capture = captured(&server, &fixture, &root.0.join("capture"));
    let mut retained = None;
    for observation in &capture.manifest.observations {
        if matches!(&observation.kind, ObservationKind::Rows {data_source} if data_source == TASKS)
        {
            let body: Value = capture.store.read_json(&observation.response.body).unwrap();
            retained = Some(body["results"][0]["vendor_extension"].to_string());
        }
    }
    assert_eq!(retained.as_deref(), Some(literal));
}

fn empty_paragraph() -> Value {
    json!({"object":"block","id":"50000000-0000-4000-8000-000000000001",
        "type":"paragraph","parent":{"type":"page_id","page_id":PARENT},
        "has_children":false,"in_trash":false,"paragraph":{"rich_text":[],"color":"default","icon":null}})
}

#[test]
fn default_empty_parent_paragraph_remains_intact_through_setup_and_resume() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let placeholder = empty_paragraph();
    server
        .state
        .lock()
        .unwrap()
        .auxiliary_children
        .push(placeholder.clone());
    let first = setup(&server, &root.0);
    let resumed = setup(&server, &root.0);
    assert_eq!(first.pages, resumed.pages);
    let state = server.state.lock().unwrap();
    assert_eq!(state.auxiliary_children, vec![placeholder]);
    assert_eq!(state.creates, 5);
    assert!(state.requests.iter().all(|request| {
        !request
            .path
            .contains("50000000-0000-4000-8000-000000000001")
    }));
}

#[test]
fn meaningful_nested_or_unknown_parent_paragraphs_block_before_creates() {
    for corruption in 0..9 {
        let root = Temp::new();
        let server = Server::new(Fault::None);
        let mut block = empty_paragraph();
        match corruption {
            0 => {
                block["paragraph"]["rich_text"] =
                    json!([{"type":"text","text":{"content":"Existing content"}}]);
            }
            1 => {
                block["has_children"] = json!(true);
            }
            2 => {
                block["paragraph"]["children"] = json!([]);
            }
            3 => {
                block["paragraph"]["color"] = json!("red");
            }
            4 => {
                block["paragraph"]["icon"] = json!({"type":"emoji","emoji":"x"});
            }
            5 => {
                block["paragraph"]["unknown_payload"] = json!({"kept":true});
            }
            6 => {
                block["children"] = json!([]);
            }
            7 => {
                block["parent"]["page_id"] = json!(C1);
            }
            8 => {
                block.as_object_mut().unwrap().remove("has_children");
            }
            _ => unreachable!(),
        }
        server.state.lock().unwrap().auxiliary_children.push(block);
        let result = provision(
            ProvisionFixtureRequest {
                grant: ParentPageGrant::authorize(PARENT, true).unwrap(),
                output: root.0.clone(),
                bounds: bounds(),
            },
            &server.connection(),
            EvidenceOrigin::Synthetic,
        );
        assert!(
            result.is_err(),
            "corruption {corruption} unexpectedly passed"
        );
        let state = server.state.lock().unwrap();
        assert_eq!(state.creates, 0);
        assert!(state.requests.iter().all(|request| request.method == "GET"));
    }
}

#[path = "native_fixture_tests.rs"]
mod native_fixture_tests;
