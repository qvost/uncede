//! These controlled HTTP replies exercise recovery decisions, not native compatibility.

use super::*;

fn seed_prepared_claim(fixture: &Fixture, plan: &Digest, server: &Server) -> Value {
    let mut journal = journal::Journal::open(&fixture.path.join("run")).unwrap();
    let connection = server.connection();
    let effects = journal::effects(&load_plan(&fixture.path.join("run"), plan).unwrap()).unwrap();
    journal
        .prepare(plan, connection.base_url(), 1, 7, &effects)
        .unwrap();
    let run_id = journal.run_id().unwrap();
    let scope = json!({"base_url":connection.base_url(),"workspace":1,"organization":11,"owner":7});
    let alias = format!("uncede-{}", uuid::Uuid::new_v4().simple());
    let binding = json!({"version":1,"run_id":run_id,"plan":plan,"scope":scope,"alias":alias});
    let mut claim = binding;
    claim["external_marker"] = json!(format!(
        "uncede:create:v1:{}",
        Digest::of(&serde_json::to_vec(&claim).unwrap())
    ));
    journal.set("document_creation_claim_v1", &claim).unwrap();
    claim
}

fn assert_pending_without_admitted_id(fixture: &Fixture) {
    let journal = journal::Journal::open(&fixture.path.join("run")).unwrap();
    assert_eq!(
        journal.get::<bool>("document_creation_intent").unwrap(),
        Some(true)
    );
    assert!(
        journal
            .get::<Value>("document_creation_claim_v1")
            .unwrap()
            .is_some()
    );
    assert!(journal.get::<String>("document_id").unwrap().is_none());
    assert!(journal.get::<Value>("candidate").unwrap().is_none());
    let evidence: Digest = journal
        .get("document_creation_observation_v1")
        .unwrap()
        .unwrap();
    let body: Value = ObjectStore::new(fixture.path.join("run"))
        .read_json(&evidence)
        .unwrap();
    assert_eq!(body["version"], 1);
}

#[test]
fn absent_alias_never_repeats_a_pending_create() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::LoseCreation, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    server.state.lock().unwrap().document = false;
    for _ in 0..2 {
        let error = migrate(&fixture, &plan, &connection)
            .unwrap_err()
            .to_string();
        assert!(error.contains("recovery unresolved"), "{error}");
    }
    assert_pending_without_admitted_id(&fixture);
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.apply_calls, 0);
    assert_eq!(state.alias_lookups, 2);
}

#[test]
fn pending_create_rejects_conflicting_scope_access_identity_and_nonpristine_state() {
    type Mutation = (&'static str, fn(&mut State));
    let mutations: [Mutation; 14] = [
        ("marker", |s| {
            s.metadata["options"]["externalId"] = json!("other-run")
        }),
        ("active alias", |s| {
            s.metadata["urlId"] = json!("other-alias")
        }),
        ("reassigned alias", |s| {
            s.metadata["id"] = json!("anotherPrimaryDocument")
        }),
        ("workspace", |s| s.metadata["workspace"]["id"] = json!(2)),
        ("document organization", |s| {
            s.metadata["workspace"]["org"]["id"] = json!(12)
        }),
        ("workspace organization", |s| s.workspace_org = 12),
        ("owner", |s| {
            s.document_access =
                Some(json!({"users":[{"id":7,"access":"editors"},{"id":8,"access":"owners"}]}))
        }),
        ("history", |s| s.number = 2),
        ("records", |s| {
            s.tables
                .get_mut("Table1")
                .unwrap()
                .1
                .insert(1, BTreeMap::from([("A".into(), json!("owner edit"))]));
        }),
        ("schema", |s| {
            s.tables.get_mut("Table1").unwrap().0.get_mut("A").unwrap()["type"] = json!("Text");
        }),
        ("changed head", |s| s.change_head_on_inventory = true),
        ("changed head after state read", |s| {
            s.change_head_on_second_primary_read = true
        }),
        ("alias reassigned during admission", |s| {
            s.reassign_on_second_alias_lookup = true
        }),
        ("fork", |s| {
            s.metadata["trunkId"] = json!("anotherPrimaryDocument")
        }),
    ];
    for (name, mutate) in mutations {
        let fixture = fixture();
        let plan = assessment(&fixture).plan;
        let server = Server::start(Fault::LoseCreation, true);
        let connection = server.connection();
        assert!(migrate(&fixture, &plan, &connection).is_err());
        mutate(&mut server.state.lock().unwrap());
        assert!(
            migrate(&fixture, &plan, &connection).is_err(),
            "accepted {name}"
        );
        assert_pending_without_admitted_id(&fixture);
        let state = server.state.lock().unwrap();
        assert_eq!(state.create_calls, 1, "{name}");
        assert_eq!(state.apply_calls, 0, "{name}");
    }
}

#[test]
fn successful_create_response_cannot_bypass_claim_acceptance_after_restart() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::ConflictingCreationMarker, true);
    let connection = server.connection();
    for _ in 0..2 {
        assert!(migrate(&fixture, &plan, &connection).is_err());
    }
    assert_pending_without_admitted_id(&fixture);
    let journal = journal::Journal::open(&fixture.path.join("run")).unwrap();
    assert_eq!(
        journal
            .get::<String>("document_creation_response_id_v1")
            .unwrap(),
        Some("doc1".into())
    );
    assert!(
        journal
            .get::<Value>("document_creation_admission_v1")
            .unwrap()
            .is_none()
    );
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.apply_calls, 0);
}

#[test]
fn interrupted_claim_preparation_reuses_the_durable_alias_for_its_one_post() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::None, true);
    let claim = seed_prepared_claim(&fixture, &plan, &server);
    let candidate = migrate(&fixture, &plan, &server.connection()).unwrap();
    assert_eq!(candidate.candidate.destination.document_id, "doc1");
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(
        state.create_body,
        json!({"name":format!("Uncede {}",claim["run_id"].as_str().unwrap()),
        "urlId":claim["alias"],"options":{"externalId":claim["external_marker"]}})
    );
    drop(state);
    let journal = journal::Journal::open(&fixture.path.join("run")).unwrap();
    assert_eq!(
        journal.get::<Value>("document_creation_claim_v1").unwrap(),
        Some(claim)
    );
    assert!(
        journal
            .get::<Value>("document_creation_admission_v1")
            .unwrap()
            .is_some()
    );
}

#[test]
fn interruption_after_intent_before_request_stops_when_positive_lookup_is_unavailable() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::None, true);
    let claim = seed_prepared_claim(&fixture, &plan, &server);
    {
        let journal = journal::Journal::open(&fixture.path.join("run")).unwrap();
        let request = ObjectStore::new(fixture.path.join("run"))
            .put_json(&json!({
                "name":format!("Uncede {}",claim["run_id"].as_str().unwrap()),
                "urlId":claim["alias"],"options":{"externalId":claim["external_marker"]}
            }))
            .unwrap();
        journal
            .set("document_creation_request_v1", &request)
            .unwrap();
        journal.set("document_creation_intent", &true).unwrap();
    }
    assert!(migrate(&fixture, &plan, &server.connection()).is_err());
    assert_pending_without_admitted_id(&fixture);
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 0);
    assert_eq!(state.apply_calls, 0);
}

#[test]
fn legacy_pending_intent_without_claim_stays_ambiguous_without_a_post() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::None, true);
    journal::Journal::open(&fixture.path.join("run"))
        .unwrap()
        .set("document_creation_intent", &true)
        .unwrap();
    let error = migrate(&fixture, &plan, &server.connection())
        .unwrap_err()
        .to_string();
    assert!(error.contains("legacy journal"), "{error}");
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 0);
    assert_eq!(state.apply_calls, 0);
}

#[test]
fn a_saved_unverified_id_cannot_skip_virgin_state_admission() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::LoseCreation, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    // Model an older or interrupted writer which recorded an ID without admission.
    journal::Journal::open(&fixture.path.join("run"))
        .unwrap()
        .set("document_id", &"doc1")
        .unwrap();
    server.state.lock().unwrap().number = 2;
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.apply_calls, 0);
}

#[test]
fn corrupt_retained_creation_observations_fail_closed_before_any_further_write() {
    let fixture = fixture();
    let plan = assessment(&fixture).plan;
    let server = Server::start(Fault::LoseCreation, true);
    let connection = server.connection();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let observation: Digest = journal::Journal::open(&fixture.path.join("run"))
        .unwrap()
        .get("document_creation_observation_v1")
        .unwrap()
        .unwrap();
    fs::write(
        fixture
            .path
            .join("run/objects")
            .join(observation.to_string()),
        b"corrupt",
    )
    .unwrap();
    assert!(migrate(&fixture, &plan, &connection).is_err());
    let state = server.state.lock().unwrap();
    assert_eq!(state.create_calls, 1);
    assert_eq!(state.apply_calls, 0);
}

#[test]
fn missing_or_corrupt_creation_request_and_nested_evidence_never_repeats_a_post() {
    for damage in [
        "missing request reference",
        "conflicting request reference",
        "missing request body",
        "corrupt request body",
        "corrupt nested observation body",
    ] {
        let fixture = fixture();
        let plan = assessment(&fixture).plan;
        let server = Server::start(Fault::LoseCreation, true);
        let connection = server.connection();
        assert!(migrate(&fixture, &plan, &connection).is_err());
        let store = ObjectStore::new(fixture.path.join("run"));
        let (request, observation): (Digest, Digest) = {
            let journal = journal::Journal::open(&fixture.path.join("run")).unwrap();
            (
                journal
                    .get("document_creation_request_v1")
                    .unwrap()
                    .unwrap(),
                journal
                    .get("document_creation_observation_v1")
                    .unwrap()
                    .unwrap(),
            )
        };
        match damage {
            "missing request reference" => {
                let db = rusqlite::Connection::open(fixture.path.join("run/run.sqlite")).unwrap();
                db.execute(
                    "DELETE FROM metadata WHERE key='document_creation_request_v1'",
                    [],
                )
                .unwrap();
            }
            "conflicting request reference" => {
                let other = store
                    .put_json(&json!({"name":"a different request"}))
                    .unwrap();
                journal::Journal::open(&fixture.path.join("run"))
                    .unwrap()
                    .set("document_creation_request_v1", &other)
                    .unwrap();
            }
            "missing request body" => {
                fs::remove_file(fixture.path.join("run/objects").join(request.to_string()))
                    .unwrap();
            }
            "corrupt request body" => {
                fs::write(
                    fixture.path.join("run/objects").join(request.to_string()),
                    b"corrupt",
                )
                .unwrap();
            }
            "corrupt nested observation body" => {
                let mut cursor = Some(observation);
                let mut damaged = false;
                while let Some(digest) = cursor {
                    let value: Value = store.read_json(&digest).unwrap();
                    if value["result"]["type"] == "successful_json" {
                        let body: Digest =
                            serde_json::from_value(value["result"]["body"].clone()).unwrap();
                        assert_ne!(body, request);
                        fs::write(
                            fixture.path.join("run/objects").join(body.to_string()),
                            b"corrupt",
                        )
                        .unwrap();
                        damaged = true;
                        break;
                    }
                    cursor = serde_json::from_value(value["previous"].clone()).unwrap();
                }
                assert!(damaged, "no nested successful response body was exercised");
            }
            _ => unreachable!(),
        }
        for _ in 0..2 {
            assert!(
                migrate(&fixture, &plan, &connection).is_err(),
                "accepted {damage}"
            );
        }
        assert_pending_without_admitted_id(&fixture);
        let state = server.state.lock().unwrap();
        assert_eq!(state.create_calls, 1, "{damage}");
        assert_eq!(state.apply_calls, 0, "{damage}");
    }
}

#[test]
fn interruption_after_admission_before_id_resumes_only_the_same_pristine_document() {
    for changed_history in [false, true] {
        let fixture = fixture();
        let plan = assessment(&fixture).plan;
        let server = Server::start(Fault::None, true);
        let connection = server.connection();
        let claim = seed_prepared_claim(&fixture, &plan, &server);
        {
            let mut journal = journal::Journal::open(&fixture.path.join("run")).unwrap();
            create::obtain_document(
                &mut journal,
                &ObjectStore::new(fixture.path.join("run")),
                &connection,
                1,
                7,
                claim["run_id"].as_str().unwrap(),
                &plan,
            )
            .unwrap();
        }
        // Reproduce the durable state immediately before document_id is committed.
        let db = rusqlite::Connection::open(fixture.path.join("run/run.sqlite")).unwrap();
        db.execute("DELETE FROM metadata WHERE key='document_id'", [])
            .unwrap();
        drop(db);
        if changed_history {
            // No data or schema change is needed to invalidate the admission.
            server.state.lock().unwrap().number += 1;
            assert!(migrate(&fixture, &plan, &connection).is_err());
            assert_pending_without_admitted_id(&fixture);
        } else {
            let candidate = migrate(&fixture, &plan, &connection).unwrap();
            assert_eq!(candidate.candidate.destination.document_id, "doc1");
        }
        let state = server.state.lock().unwrap();
        assert_eq!(state.create_calls, 1);
        assert_eq!(
            state.apply_calls,
            if changed_history { 0 } else { 6 },
            "changed history: {changed_history}"
        );
    }
}
