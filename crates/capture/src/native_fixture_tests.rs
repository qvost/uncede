//! Loopback ownership and recovery tests. None of these receipts qualify as native.

use super::*;
use crate::native_fixture::{NativeFixtureSchema, ProvisionedNativeFixture};

#[path = "source_inventory_tests.rs"]
mod inventory;

fn setup_native(
    server: &Server,
    directory: &Path,
    schema: NativeFixtureSchema,
) -> Result<ProvisionedNativeFixture> {
    crate::native_fixture::provision(
        ProvisionFixtureRequest {
            grant: ParentPageGrant::authorize(PARENT, true)?,
            output: directory.into(),
            bounds: bounds(),
        },
        schema,
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
}

fn capture_native(
    server: &Server,
    fixture: &ProvisionedNativeFixture,
    directory: &Path,
) -> SealedCapture {
    let capture = crate::capture_notion_with_profile(
        NotionCaptureRequest {
            scope: fixture.scope.clone(),
            output: directory.into(),
            bounds: CaptureBounds {
                property_page_size: 25,
                ..bounds()
            },
        },
        &server.connection(),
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

fn populated_parent(server: &Server) -> Value {
    let existing = json!({"object":"block","id":"70000000-0000-4000-8000-000000000001", "type":"paragraph",
        "paragraph":{"rich_text":[{"type":"text","text":{"content":"Existing content owned by someone else"}}]}});
    server
        .state
        .lock()
        .unwrap()
        .auxiliary_children
        .push(existing.clone());
    existing
}

#[test]
fn two_fixed_native_schema_protocols_create_only_owned_children_and_resume_without_recreation() {
    for (schema, tables, rows) in [
        (NativeFixtureSchema::ProjectsPeople, 2, 31),
        (NativeFixtureSchema::CatalogOrdersLines, 3, 8),
    ] {
        let root = Temp::new();
        let server = Server::new(Fault::None);
        let existing = populated_parent(&server);
        let fixture = setup_native(&server, &root.0.join("setup"), schema).unwrap();
        assert_eq!(fixture.origin, EvidenceOrigin::Synthetic);
        assert_eq!(fixture.behavior_profile, BehaviorProfile::RefListV1);
        assert_eq!(fixture.scope.data_sources.len(), tables);
        assert_eq!(fixture.pages.len(), rows);
        assert_eq!(fixture.container_page, CHILD);
        assert_eq!(fixture.authorized_parent, PARENT);
        assert!(!fixture.observations.is_empty());
        let creates = server.state.lock().unwrap().creates;
        assert_eq!(creates, 1 + tables + rows);
        let resumed = setup_native(&server, &root.0.join("setup"), schema).unwrap();
        assert_eq!(fixture.pages, resumed.pages);
        assert_eq!(fixture.run_id, resumed.run_id);
        assert_eq!(server.state.lock().unwrap().creates, creates);
        let capture = capture_native(&server, &fixture, &root.0.join("capture"));
        let _session = DisposableSourceSession::authorize(
            &root.0.join("setup"),
            &capture,
            true,
            EvidenceOrigin::Synthetic,
        )
        .unwrap();
        assert!(
            DisposableSourceSession::authorize_fixture(root.0.join("setup"), &capture, true)
                .is_err()
        );
        let state = server.state.lock().unwrap();
        assert_eq!(state.auxiliary_children, vec![existing]);
        assert!(
            state
                .requests
                .iter()
                .filter(|r| r.method == "POST" && r.path == "/v1/databases")
                .all(|r| r.body["parent"]["page_id"] == CHILD)
        );
        assert!(
            state
                .requests
                .iter()
                .filter(|r| r.method == "POST" && r.path == "/v1/pages")
                .all(|r| r.body["parent"]["page_id"] == PARENT
                    || fixture
                        .scope
                        .data_sources
                        .iter()
                        .any(|source| r.body["parent"]["data_source_id"] == *source))
        );
        if schema == NativeFixtureSchema::ProjectsPeople {
            let page = &fixture.pages["project_26"];
            let property: Vec<_> = capture.manifest.observations.iter().filter(|r| matches!(&r.kind,
                ObservationKind::Property { page: id, property, .. } if id == &page.id && property == "people")).collect();
            assert_eq!(property.len(), 2);
            assert!(property[0].enumeration.as_ref().unwrap().has_more);
            assert!(!property[1].enumeration.as_ref().unwrap().has_more);
        } else {
            assert_eq!(
                state.schemas[&fixture.sources["Orders"].data_source]["properties"]["Status"]["type"],
                "select"
            );
        }
    }
}

fn membership_contract(
    capture: &SealedCapture,
    fixture: &ProvisionedNativeFixture,
) -> BehaviorContract {
    let record = fixture.pages["project_26"].clone();
    let targets = |range: std::ops::Range<usize>| {
        range
            .map(|index| fixture.pages[&format!("person_{index:02}")].clone())
            .collect()
    };
    let query = || TraceStep::Query {
        query: Query::Reference {
            record: record.clone(),
            property: "people".into(),
        },
    };
    BehaviorContract {
        format_version: FORMAT_VERSION,
        capture: capture.root.clone(),
        behavior_profile: BehaviorProfile::RefListV1,
        inventory: vec![],
        inputs: Default::default(),
        obligations: vec![Obligation {
            id: "membership-and-title-identity".into(),
            required: true,
            evidence: EvidenceRequirement::NativeTrace,
            scenario: Scenario::EditTrace {
                steps: vec![
                    query(),
                    TraceStep::Edit {
                        edit: Edit::SetReferences {
                            record: record.clone(),
                            property: "people".into(),
                            targets: targets(0..25),
                        },
                    },
                    query(),
                    TraceStep::Edit {
                        edit: Edit::SetReferences {
                            record: record.clone(),
                            property: "people".into(),
                            targets: targets(1..27),
                        },
                    },
                    query(),
                    TraceStep::Edit {
                        edit: Edit::SetField {
                            record: fixture.pages["person_26"].clone(),
                            property: "title".into(),
                            value: json!("Renamed contributor"),
                        },
                    },
                    TraceStep::Query {
                        query: Query::Field {
                            record: fixture.pages["person_26"].clone(),
                            property: "title".into(),
                        },
                    },
                    query(),
                    TraceStep::Edit {
                        edit: Edit::SetReferences {
                            record: record.clone(),
                            property: "people".into(),
                            targets: vec![],
                        },
                    },
                    query(),
                ],
            },
        }],
    }
}

#[test]
fn native_profile_protocol_records_full_pagination_contract_binding_and_actual_restore_receipts() {
    let root = Temp::new();
    let server = Server::new(Fault::None);
    let existing = populated_parent(&server);
    let fixture = setup_native(
        &server,
        &root.0.join("setup"),
        NativeFixtureSchema::ProjectsPeople,
    )
    .unwrap();
    let capture = capture_native(&server, &fixture, &root.0.join("capture"));
    let contract = membership_contract(&capture, &fixture);
    let session = DisposableSourceSession::authorize(
        &root.0.join("setup"),
        &capture,
        true,
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    let before = server.state.lock().unwrap().pages.clone();
    let result = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &contract,
            session: &session,
            output: root.0.join("trace"),
            bounds: bounds(),
        },
        &server.connection(),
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
    let store = ObjectStore::new(root.0.join("trace"));
    let trace: SourceTraceEvidence = store.read_json(&result.traces[0]).unwrap();
    assert_eq!(trace.contract, Some(result.contract.clone()));
    assert_eq!(trace.origin, EvidenceOrigin::Synthetic);
    assert_eq!(
        trace.steps,
        match &contract.obligations[0].scenario {
            Scenario::EditTrace { steps } => steps.clone(),
            _ => unreachable!(),
        }
    );
    assert!(
        trace
            .observations
            .iter()
            .any(|r| r.enumeration.as_ref().is_some_and(|e| e.ordinal == 1))
    );
    let attempt: SourceAttempt = store.read_json(&result.attempts[0]).unwrap();
    assert!(attempt.execution_complete && attempt.restoration_verified);
    assert!(
        attempt
            .observations
            .iter()
            .any(|r| r.request.method == "PATCH")
    );
    assert!(
        attempt
            .observations
            .iter()
            .any(|r| r.request.path.ends_with("/query"))
    );
    assert_eq!(attempt.contract, result.contract);
    let state = server.state.lock().unwrap();
    for (id, page) in &before {
        assert_eq!(page["properties"], state.pages[id]["properties"]);
    }
    assert_eq!(state.auxiliary_children, vec![existing]);
    drop(state);
    let again = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &contract,
            session: &session,
            output: root.0.join("trace"),
            bounds: bounds(),
        },
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    assert_eq!(again.traces, result.traces);
    assert_eq!(again.attempts, result.attempts);
    let mut wrong_profile = contract;
    wrong_profile.behavior_profile = BehaviorProfile::LegacyV0;
    assert!(
        record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &wrong_profile,
                session: &session,
                output: root.0.join("wrong-profile"),
                bounds: bounds()
            },
            &server.connection(),
            EvidenceOrigin::Synthetic
        )
        .is_err()
    );
}

#[test]
fn native_fixture_ambiguous_child_create_preserves_failure_and_never_repeats_it() {
    let root = Temp::new();
    let server = Server::new(Fault::AmbiguousCreate);
    assert!(setup_native(&server, &root.0, NativeFixtureSchema::ProjectsPeople).is_err());
    assert_eq!(server.state.lock().unwrap().creates, 1);
    assert!(setup_native(&server, &root.0, NativeFixtureSchema::ProjectsPeople).is_err());
    assert_eq!(server.state.lock().unwrap().creates, 1);
    let store = ObjectStore::new(&root.0);
    let digest = uncede_artifact::read_reference(
        &root.0.join("native-attempt.ref"),
        "notion_native_fixture_attempt",
    )
    .unwrap();
    let attempt: Value = store.read_json(&digest).unwrap();
    assert_eq!(attempt["complete"], false);
    assert!(
        attempt["observations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["response"]["status"] == 503)
    );
    assert!(!root.0.join("native-fixture.ref").exists());
}

#[test]
fn published_native_fixture_repairs_completion_only_after_full_immutable_revalidation() {
    for fault in ["none", "moved", "ambiguous", "published_drift"] {
        let root = Temp::new();
        let server = Server::new(Fault::None);
        let fixture =
            setup_native(&server, &root.0, NativeFixtureSchema::CatalogOrdersLines).unwrap();
        let creates = server.state.lock().unwrap().creates;
        let journal = crate::source_journal::SourceJournal::open(&root.0).unwrap();
        // Model interruption after immutable publication and before the final marker.
        journal.set("complete", &false).unwrap();
        match fault {
            "moved" => {
                server.state.lock().unwrap().pages.get_mut(CHILD).unwrap()["parent"]["page_id"] =
                    json!(PARENT.replace('1', "9"))
            }
            "ambiguous" => journal.set("pending_create:container_page", &true).unwrap(),
            "published_drift" => {
                let mut changed = fixture.clone();
                changed
                    .limitations
                    .push("Unexpected published fixture drift".into());
                let digest = ObjectStore::new(&root.0).put_json(&changed).unwrap();
                let reference = json!({"format_version":FORMAT_VERSION,"kind":"notion_native_fixture","digest":digest});
                std::fs::write(
                    root.0.join("native-fixture.ref"),
                    serde_json::to_vec(&reference).unwrap(),
                )
                .unwrap();
            }
            _ => {}
        }
        drop(journal);
        let published = std::fs::read(root.0.join("native-fixture.ref")).unwrap();
        let result = setup_native(&server, &root.0, NativeFixtureSchema::CatalogOrdersLines);
        assert_eq!(result.is_ok(), fault == "none", "{fault}: {result:?}");
        let journal = crate::source_journal::SourceJournal::open(&root.0).unwrap();
        assert_eq!(
            journal.get::<bool>("complete").unwrap(),
            Some(fault == "none"),
            "{fault}"
        );
        assert_eq!(
            std::fs::read(root.0.join("native-fixture.ref")).unwrap(),
            published
        );
        assert_eq!(server.state.lock().unwrap().creates, creates);
    }
}

#[test]
fn moved_native_child_during_trace_stops_later_writes_and_keeps_failed_attempt() {
    let root = Temp::new();
    let server = Server::new(Fault::MoveNativeChildAfterPatch);
    let fixture = setup_native(
        &server,
        &root.0.join("setup"),
        NativeFixtureSchema::ProjectsPeople,
    )
    .unwrap();
    let capture = capture_native(&server, &fixture, &root.0.join("capture"));
    let contract = membership_contract(&capture, &fixture);
    let session = DisposableSourceSession::authorize(
        &root.0.join("setup"),
        &capture,
        true,
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    let result = record(
        RecordSourceTracesRequest {
            capture: &capture,
            contract: &contract,
            session: &session,
            output: root.0.join("trace"),
            bounds: bounds(),
        },
        &server.connection(),
        EvidenceOrigin::Synthetic,
    )
    .unwrap();
    assert!(!result.complete && !result.restoration_verified);
    assert!(result.traces.is_empty());
    assert_eq!(result.attempts.len(), 1);
    assert_eq!(server.state.lock().unwrap().patches, 1);
    let attempt: SourceAttempt = ObjectStore::new(root.0.join("trace"))
        .read_json(&result.attempts[0])
        .unwrap();
    assert!(!attempt.restoration_verified);
    assert!(
        record(
            RecordSourceTracesRequest {
                capture: &capture,
                contract: &contract,
                session: &session,
                output: root.0.join("trace"),
                bounds: bounds()
            },
            &server.connection(),
            EvidenceOrigin::Synthetic
        )
        .is_err()
    );
    assert_eq!(server.state.lock().unwrap().patches, 1);
}
