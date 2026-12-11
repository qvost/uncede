//! Authored HTTP controls use the same authorization/recording implementation with
//! synthetic-only loopback transport. They do not bypass the public native-origin guard.

use super::*;

#[derive(Clone)]
struct Paging {
    pages: usize,
    fault: &'static str,
    minimum_patches: usize,
}

struct PagedServer {
    base: url::Url,
    settings: Arc<Mutex<Paging>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl PagedServer {
    fn new(server: &Server, pages: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let backend = server.base.clone();
        let state = server.state.clone();
        let settings = Arc::new(Mutex::new(Paging {
            pages,
            fault: "none",
            minimum_patches: 0,
        }));
        let configuration = settings.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let handle = std::thread::spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap();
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
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    header.push(byte[0]);
                    assert!(header.len() < 64 * 1024);
                }
                let header = String::from_utf8(header).unwrap();
                assert!(header.lines().any(|line| {
                    line.eq_ignore_ascii_case(&format!("Notion-Version: {NOTION_API_VERSION}"))
                }));
                let mut first = header.lines().next().unwrap().split_whitespace();
                let method = first.next().unwrap();
                let path = first.next().unwrap();
                let length = header
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                    .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                    .unwrap_or(0);
                assert!(length < 1024 * 1024);
                let mut raw = vec![0; length];
                stream.read_exact(&mut raw).unwrap();
                let body: Value = if raw.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&raw).unwrap()
                };
                let mut request = client
                    .request(
                        reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
                        backend.join(path).unwrap(),
                    )
                    .header("Notion-Version", NOTION_API_VERSION);
                if !raw.is_empty() {
                    request = request.json(&body);
                }
                let response = request.send().unwrap();
                let mut status = response.status().as_u16();
                let mut response: Value = response.json().unwrap();
                let mut cursor_header = String::new();
                let config = configuration.lock().unwrap().clone();
                let fault = if state.lock().unwrap().patches >= config.minimum_patches {
                    config.fault
                } else {
                    "none"
                };
                if method == "POST"
                    && path.split('?').next().unwrap().ends_with("/query")
                    && status == 200
                {
                    let rows = response["results"].as_array().unwrap().clone();
                    let offset = body
                        .get("start_cursor")
                        .map(|cursor| {
                            cursor
                                .as_str()
                                .unwrap()
                                .strip_prefix("fixture-row-offset:")
                                .unwrap()
                                .parse::<usize>()
                                .unwrap()
                        })
                        .unwrap_or(0);
                    let count = rows
                        .len()
                        .div_ceil(config.pages)
                        .max(1)
                        .min(body["page_size"].as_u64().unwrap() as usize);
                    let end = (offset + count).min(rows.len());
                    let more = end < rows.len();
                    let mut selected = rows[offset..end].to_vec();
                    if fault == "duplicate" && offset > 0 {
                        selected[0] = rows[0].clone();
                    }
                    if fault == "misplaced" && !selected.is_empty() {
                        selected[0]["parent"]["data_source_id"] =
                            json!("90000000-0000-4000-8000-000000000001");
                    }
                    if fault == "ungranted" && !selected.is_empty() {
                        selected[0]["id"] = json!("90000000-0000-4000-8000-000000000001");
                    }
                    if fault == "marker" && !selected.is_empty() {
                        selected[0]["last_edited_time"] = json!("outside-change");
                    }
                    if fault == "missing_row" && !more {
                        selected.pop();
                    }
                    response["results"] = json!(selected);
                    response["has_more"] = json!(more);
                    response["next_cursor"] = if more {
                        json!(format!("fixture-row-offset:{end}"))
                    } else {
                        Value::Null
                    };
                    if fault == "repeat" && offset > 0 && more {
                        response["next_cursor"] = body["start_cursor"].clone();
                    }
                    if fault == "missing_cursor" && more {
                        response["next_cursor"] = Value::Null;
                    }
                    if fault == "malformed_cursor" && more {
                        response["next_cursor"] = json!(7);
                    }
                    if fault == "terminal_cursor" && !more {
                        response["next_cursor"] = json!("fixture-row-offset:unexpected");
                    }
                    if fault == "incomplete" {
                        response["request_status"] = json!({"type":"incomplete"});
                    }
                    if fault == "status" {
                        status = 503;
                        response = json!({"object":"error"});
                    }
                    if fault == "continuation_error" && offset > 0 {
                        status = 503;
                        response = json!({"object":"error","message":format!("Rejected continuation {}", body["start_cursor"].as_str().unwrap())});
                    }
                    if fault == "cursor_header"
                        && let Some(cursor) = response
                            .get("next_cursor")
                            .and_then(Value::as_str)
                            .or_else(|| body.get("start_cursor").and_then(Value::as_str))
                    {
                        cursor_header = format!("x-request-id: continuation={cursor}; end\r\n");
                    }
                }
                if method == "GET"
                    && path.contains("/properties/")
                    && matches!(fault, "cursor_header" | "property_error")
                {
                    let request_cursor = backend
                        .join(path)
                        .unwrap()
                        .query_pairs()
                        .find(|(key, _)| key == "start_cursor")
                        .map(|(_, value)| value.into_owned());
                    if let Some(cursor) = request_cursor
                        .as_deref()
                        .or_else(|| response.get("next_cursor").and_then(Value::as_str))
                    {
                        cursor_header = format!("x-request-id: continuation={cursor}; end\r\n");
                    }
                    if fault == "property_error"
                        && let Some(cursor) = request_cursor
                    {
                        status = 400;
                        response = json!({"object":"error","message":format!("Rejected continuation={cursor}; end")});
                    }
                }
                let body = serde_json::to_vec(&response).unwrap();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\n{cursor_header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            }
        });
        Self {
            base,
            settings,
            stop,
            handle: Some(handle),
        }
    }

    fn connection(&self) -> NotionConnection {
        NotionConnection::local_test(self.base.clone())
    }

    fn set(&self, pages: usize, fault: &'static str, after_patch: bool) {
        self.set_after_patches(pages, fault, usize::from(after_patch));
    }

    fn set_after_patches(&self, pages: usize, fault: &'static str, minimum_patches: usize) {
        *self.settings.lock().unwrap() = Paging {
            pages,
            fault,
            minimum_patches,
        };
    }

    fn capture(&self, fixture: &ProvisionedNativeFixture, directory: &Path) -> SealedCapture {
        let capture = crate::capture_notion_with_profile(
            NotionCaptureRequest {
                scope: fixture.scope.clone(),
                output: directory.into(),
                bounds: CaptureBounds {
                    property_page_size: 25,
                    ..bounds()
                },
            },
            &self.connection(),
            fixture.behavior_profile,
        )
        .unwrap();
        assert!(
            capture.manifest.limits.is_empty(),
            "{:?}",
            capture.manifest.limits
        );
        capture
    }
}

impl Drop for PagedServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.handle.take().unwrap().join().unwrap();
    }
}

fn authorize(root: &Temp, capture: &SealedCapture) -> Result<DisposableSourceSession> {
    DisposableSourceSession::authorize(
        &root.0.join("setup"),
        capture,
        true,
        EvidenceOrigin::Synthetic,
    )
}

fn no_raw_cursor(directory: &Path) {
    let mut paths: Vec<_> = std::fs::read_dir(directory.join("objects"))
        .unwrap()
        .map(|path| path.unwrap().path())
        .collect();
    let journal = directory.join("source-write.sqlite");
    if journal.exists() {
        paths.push(journal);
    }
    for path in paths {
        let bytes = std::fs::read(path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("fixture-row-offset:"));
        assert!(!String::from_utf8_lossy(&bytes).contains("fixture-private-continuation"));
    }
}

#[test]
fn v1_property_cursor_errors_retain_redacted_receipts_and_block_unverified_restoration_replay() {
    for phase in ["preflight", "edit", "restoration"] {
        let root = Temp::new();
        let server = Server::new(Fault::None);
        let fixture = setup_native(
            &server,
            &root.0.join("setup"),
            NativeFixtureSchema::ProjectsPeople,
        )
        .unwrap();
        let proxy = PagedServer::new(&server, 2);
        let capture = proxy.capture(&fixture, &root.0.join("capture"));
        let session = authorize(&root, &capture).unwrap();
        let contract = membership_contract(&capture, &fixture);
        let output = root.0.join("trace");
        let Scenario::EditTrace { steps } = &contract.obligations[0].scenario else {
            unreachable!()
        };
        let edits = steps
            .iter()
            .filter(|step| matches!(step, TraceStep::Edit { .. }))
            .count();
        let minimum_patches = match phase {
            "preflight" => 0,
            "edit" => 1,
            "restoration" => edits + 1,
            _ => unreachable!(),
        };
        proxy.set_after_patches(2, "property_error", minimum_patches);
        let result = record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &contract,
                session: &session,
                output: output.clone(),
                bounds: bounds(),
            },
            &proxy.connection(),
            EvidenceOrigin::Synthetic,
        );
        let patches = server.state.lock().unwrap().patches;
        if minimum_patches > 0 {
            let result = result.unwrap();
            assert!(!result.complete && !result.restoration_verified && result.traces.is_empty());
            assert_eq!(result.attempts.len(), 1);
            let attempt: SourceAttempt = ObjectStore::new(&output)
                .read_json(&result.attempts[0])
                .unwrap();
            assert_eq!(attempt.execution_complete, phase == "restoration");
            assert!(!attempt.restoration_verified);
            assert!(patches >= minimum_patches);
            proxy.set(2, "none", false);
            assert!(
                record(
                    RecordSourceTracesRequest {
                        capture: &capture,
                        contract: &contract,
                        session: &session,
                        output: output.clone(),
                        bounds: bounds(),
                    },
                    &proxy.connection(),
                    EvidenceOrigin::Synthetic
                )
                .is_err()
            );
            assert_eq!(server.state.lock().unwrap().patches, patches);
        } else {
            assert!(result.is_err());
            assert_eq!(patches, 0);
        }
        let journal = SourceJournal::open(&output).unwrap();
        let store = ObjectStore::new(&output);
        let receipts: Vec<crate::write_transport::ApiReceipt> = journal
            .receipts_since(0)
            .unwrap()
            .iter()
            .map(|root| store.read_json(root).unwrap())
            .collect();
        let errors: Vec<_> = receipts
            .iter()
            .filter(|r| r.request.method == "GET" && r.response.status == 400)
            .collect();
        assert!(!errors.is_empty());
        for receipt in errors {
            assert!(receipt.request.path.ends_with("/properties/people"));
            assert!(receipt.request.query["start_cursor"][0].starts_with("sha256:"));
            let body: Value = store.read_json(&receipt.response.body).unwrap();
            assert_eq!(body["message"], "Rejected continuation=[REDACTED]; end");
            assert_eq!(
                receipt.response.headers["x-request-id"],
                "continuation=[REDACTED]; end"
            );
            assert!(
                receipt
                    .transformations
                    .iter()
                    .any(|t| t.contains("continuation metadata from an error message"))
            );
        }
        no_raw_cursor(&output);
    }
}

#[test]
fn v1_authority_and_traces_admit_independently_paginated_captured_live_and_restored_inventories() {
    for (captured_pages, live_pages) in [(2, 3), (3, 2)] {
        let root = Temp::new();
        let server = Server::new(Fault::None);
        let fixture = setup_native(
            &server,
            &root.0.join("setup"),
            NativeFixtureSchema::ProjectsPeople,
        )
        .unwrap();
        let proxy = PagedServer::new(&server, captured_pages);
        proxy.set(captured_pages, "cursor_header", false);
        let capture = proxy.capture(&fixture, &root.0.join("capture"));
        assert_eq!(capture.manifest.observations.iter().filter(|r| matches!(&r.kind,
            ObservationKind::Rows { data_source } if data_source == &fixture.sources["People"].data_source)).count(), captured_pages);
        let session = authorize(&root, &capture).unwrap();
        let before = server.state.lock().unwrap().pages.clone();
        let contract = membership_contract(&capture, &fixture);
        proxy.set(live_pages, "cursor_header", false);
        let result = record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &contract,
                session: &session,
                output: root.0.join("trace"),
                bounds: bounds(),
            },
            &proxy.connection(),
            EvidenceOrigin::Synthetic,
        )
        .unwrap();
        assert!(
            result.complete && result.restoration_verified,
            "{:?}",
            result.failures
        );
        assert_eq!(result.traces.len(), 1);
        assert_eq!(result.attempts.len(), 1);
        let attempt: SourceAttempt = ObjectStore::new(root.0.join("trace"))
            .read_json(&result.attempts[0])
            .unwrap();
        assert!(attempt.execution_complete && attempt.restoration_verified);
        assert!(
            attempt
                .observations
                .iter()
                .any(|r| r.request.path.ends_with("/query")
                    && r.request.body.as_ref().is_some_and(|b| b
                        .get("start_cursor")
                        .is_some_and(|c| c.as_str().unwrap().starts_with("sha256:"))))
        );
        let state = server.state.lock().unwrap();
        for (id, page) in &before {
            assert_eq!(page["properties"], state.pages[id]["properties"]);
        }
        assert!(state.patches > 0);
        let patches = state.patches;
        drop(state);
        no_raw_cursor(&root.0.join("capture"));
        no_raw_cursor(&root.0.join("trace"));
        let resumed = record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &contract,
                session: &session,
                output: root.0.join("trace"),
                bounds: bounds(),
            },
            &proxy.connection(),
            EvidenceOrigin::Synthetic,
        )
        .unwrap();
        assert_eq!(resumed.traces, result.traces);
        assert_eq!(resumed.attempts, result.attempts);
        assert_eq!(server.state.lock().unwrap().patches, patches);
    }
}

fn response(capture: &mut SealedCapture, index: usize, change: impl FnOnce(&mut Value)) {
    let mut body: Value = capture
        .store
        .read_json(&capture.manifest.observations[index].response.body)
        .unwrap();
    change(&mut body);
    capture.manifest.observations[index].response.body = capture.store.put_json(&body).unwrap();
}

#[test]
fn v1_authority_refuses_corrupt_captured_chains_before_any_source_edit() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let fixture = setup_native(
        &server,
        &root.0.join("setup"),
        NativeFixtureSchema::ProjectsPeople,
    )
    .unwrap();
    let proxy = PagedServer::new(&server, 3);
    let capture = proxy.capture(&fixture, &root.0.join("capture"));
    assert!(authorize(&root, &capture).is_ok());
    let indices: Vec<_> = capture.manifest.observations.iter().enumerate().filter_map(|(i, r)| matches!(&r.kind,
        ObservationKind::Rows { data_source } if data_source == &fixture.sources["People"].data_source).then_some(i)).collect();
    let [first, middle, last] = indices.as_slice() else {
        panic!("three-page authored inventory absent")
    };
    let initial: Value = capture
        .store
        .read_json(&capture.manifest.observations[*first].response.body)
        .unwrap();
    for corruption in [
        "missing_tail",
        "cursor",
        "repeat",
        "first_cursor",
        "terminal_cursor",
        "terminal_missing",
        "method",
        "path",
        "version",
        "projection",
        "series",
        "ordinal",
        "link",
        "duplicate",
        "misplaced",
        "ungranted",
        "incomplete",
        "missing_row",
    ] {
        let mut bad = capture.clone();
        match corruption {
            "missing_tail" => {
                bad.manifest.observations[*middle]
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .next_receipt = None;
                bad.manifest.observations.remove(*last);
            }
            "cursor" => {
                bad.manifest.observations[*middle]
                    .request
                    .body
                    .as_mut()
                    .unwrap()["start_cursor"] = json!(format!("sha256:{}", Digest::of(b"wrong")))
            }
            "repeat" => {
                response(&mut bad, *middle, |b| {
                    b["next_cursor"] = initial["next_cursor"].clone()
                });
                bad.manifest.observations[*last]
                    .request
                    .body
                    .as_mut()
                    .unwrap()["start_cursor"] = initial["next_cursor"].clone();
            }
            "first_cursor" => {
                bad.manifest.observations[*first]
                    .request
                    .body
                    .as_mut()
                    .unwrap()["start_cursor"] = initial["next_cursor"].clone()
            }
            "terminal_cursor" => response(&mut bad, *last, |b| {
                b["next_cursor"] = initial["next_cursor"].clone()
            }),
            "terminal_missing" => response(&mut bad, *last, |b| {
                b.as_object_mut().unwrap().remove("next_cursor");
            }),
            "method" => bad.manifest.observations[*middle].request.method = "GET".into(),
            "path" => {
                bad.manifest.observations[*middle].request.path =
                    format!("/v1/data_sources/{TASKS}/query")
            }
            "version" => {
                bad.manifest.observations[*middle]
                    .request
                    .headers
                    .insert("Notion-Version".into(), "old".into());
            }
            "projection" => {
                bad.manifest.observations[*middle]
                    .request
                    .query
                    .get_mut("filter_properties")
                    .unwrap()
                    .pop();
            }
            "series" => {
                bad.manifest.observations[*middle]
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .series = "rows:other".into()
            }
            "ordinal" => {
                bad.manifest.observations[*middle]
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .ordinal = 7
            }
            "link" => {
                bad.manifest.observations[*middle]
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .next_receipt = None
            }
            "duplicate" => response(&mut bad, *middle, |b| {
                b["results"][0] = initial["results"][0].clone()
            }),
            "misplaced" => response(&mut bad, *middle, |b| {
                b["results"][0]["parent"]["data_source_id"] = json!(TASKS)
            }),
            "ungranted" => response(&mut bad, *middle, |b| {
                b["results"][0]["id"] = json!("90000000-0000-4000-8000-000000000001")
            }),
            "incomplete" => response(&mut bad, *middle, |b| {
                b["request_status"] = json!({"type":"incomplete"})
            }),
            "missing_row" => response(&mut bad, *last, |b| {
                b["results"].as_array_mut().unwrap().pop();
            }),
            _ => unreachable!(),
        }
        bad.root = bad.store.put_json(&bad.manifest).unwrap();
        assert!(authorize(&root, &bad).is_err(), "{corruption}");
        assert_eq!(server.state.lock().unwrap().patches, 0);
    }
}

#[test]
fn v1_live_inventory_corruption_and_limits_stop_before_edits_with_retained_receipts() {
    for fault in [
        "repeat",
        "missing_cursor",
        "malformed_cursor",
        "terminal_cursor",
        "duplicate",
        "misplaced",
        "ungranted",
        "missing_row",
        "incomplete",
        "marker",
        "status",
        "continuation_error",
        "page_limit",
        "row_limit",
        "request_limit",
        "byte_limit",
    ] {
        let root = Temp::new();
        let server = Server::new(Fault::None);
        let fixture = setup_native(
            &server,
            &root.0.join("setup"),
            NativeFixtureSchema::ProjectsPeople,
        )
        .unwrap();
        let proxy = PagedServer::new(&server, 2);
        let capture = proxy.capture(&fixture, &root.0.join("capture"));
        let session = authorize(&root, &capture).unwrap();
        let contract = membership_contract(&capture, &fixture);
        proxy.set(3, fault, false);
        let mut limits = bounds();
        match fault {
            "page_limit" => limits.max_pages_per_enumeration = 2,
            "row_limit" => limits.max_rows = 30,
            "request_limit" => limits.max_requests = 1,
            "byte_limit" => {
                limits.max_response_bytes = 1;
                limits.max_total_response_bytes = 1;
            }
            _ => {}
        }
        let row_requests = || {
            server
                .state
                .lock()
                .unwrap()
                .requests
                .iter()
                .filter(|r| {
                    r.method == "POST" && r.path.split('?').next().unwrap().ends_with("/query")
                })
                .count()
        };
        let requests_before = row_requests();
        let result = record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &contract,
                session: &session,
                output: root.0.join("trace"),
                bounds: limits.clone(),
            },
            &proxy.connection(),
            EvidenceOrigin::Synthetic,
        );
        assert!(result.is_err(), "{fault}");
        if matches!(fault, "status" | "continuation_error") {
            assert_eq!(
                row_requests() - requests_before,
                if fault == "status" { 1 } else { 2 },
                "failed source row POST must not be blindly retried: {fault}"
            );
        }
        assert_eq!(server.state.lock().unwrap().patches, 0, "{fault}");
        let journal = SourceJournal::open(&root.0.join("trace")).unwrap();
        assert!(journal.count().unwrap() > 0, "{fault}");
        assert!(
            journal.count().unwrap() <= limits.max_requests as u64,
            "{fault}"
        );
        assert!(
            journal
                .get::<Option<ActiveTrace>>("active_trace")
                .unwrap()
                .flatten()
                .is_none(),
            "{fault}"
        );
        no_raw_cursor(&root.0.join("trace"));
    }
}

#[test]
fn v1_paginated_restoration_failure_keeps_attempt_and_blocks_replay_without_later_edits() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let fixture = setup_native(
        &server,
        &root.0.join("setup"),
        NativeFixtureSchema::ProjectsPeople,
    )
    .unwrap();
    let proxy = PagedServer::new(&server, 2);
    let capture = proxy.capture(&fixture, &root.0.join("capture"));
    let session = authorize(&root, &capture).unwrap();
    let contract = membership_contract(&capture, &fixture);
    let before = server.state.lock().unwrap().pages.clone();
    proxy.set(3, "repeat", true);
    let result = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &contract,
            session: &session,
            output: root.0.join("trace"),
            bounds: bounds(),
        },
        &proxy.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    assert!(!result.complete && !result.restoration_verified && result.traces.is_empty());
    assert_eq!(result.attempts.len(), 1);
    let store = ObjectStore::new(root.0.join("trace"));
    let attempt: SourceAttempt = store.read_json(&result.attempts[0]).unwrap();
    assert!(attempt.execution_complete && !attempt.restoration_verified);
    assert!(
        attempt
            .observations
            .iter()
            .any(|r| r.request.path.ends_with("/query"))
    );
    let state = server.state.lock().unwrap();
    let patches = state.patches;
    assert!(patches > 0);
    for (id, page) in before {
        assert_eq!(page["properties"], state.pages[&id]["properties"]);
    }
    drop(state);
    proxy.set(2, "none", false);
    assert!(
        record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &contract,
                session: &session,
                output: root.0.join("trace"),
                bounds: bounds()
            },
            &proxy.connection(),
            EvidenceOrigin::Synthetic
        )
        .is_err()
    );
    assert_eq!(server.state.lock().unwrap().patches, patches);
    assert!(
        !store
            .read_json::<SourceAttempt>(&result.attempts[0])
            .unwrap()
            .restoration_verified
    );
    no_raw_cursor(&root.0.join("trace"));
}
