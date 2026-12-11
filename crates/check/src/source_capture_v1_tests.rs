//! Authored retained capture controls. None of these labels assert native provenance.

use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Captured {
    path: std::path::PathBuf,
    store: ObjectStore,
    manifest: CaptureManifest,
}

fn commitment(raw: &str) -> String {
    format!("sha256:{}", Digest::of(raw.as_bytes()))
}

impl Captured {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "uncede-captured-v1-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let store = ObjectStore::new(&path);
        let manifest = serde_json::from_value(json!({"format_version":1,"origin":"synthetic","api_version":"2026-12-01",
            "scope":{"instance":"authored capture chain","data_sources":["people","projects"]},
            "interval":{"started_ms":0,"finished_ms":100},"observations":[],"limits":[],"assumptions":[],"parent":null})).unwrap();
        let mut capture = Self {
            path,
            store,
            manifest,
        };
        for phase in ["before", "after"] {
            for source in ["people", "projects"] {
                let properties = if source == "people" {
                    json!({"Code":{"id":"code","type":"number"}})
                } else {
                    json!({"Members":{"id":"members","type":"relation","relation":{"data_source_id":"people"}}})
                };
                capture.add(
                    json!({"type":"schema","data_source":source,"phase":phase}),
                    &format!("{source}-{phase}"),
                    "GET",
                    &format!("/v1/data_sources/{source}"),
                    json!({}),
                    None,
                    json!({"object":"data_source","id":source,"properties":properties}),
                    None,
                );
            }
        }
        for (index, id) in ["C1", "C2"].into_iter().enumerate() {
            let mut body = json!({"page_size":100,"result_type":"page","archive_status":"active"});
            if index == 1 {
                body["start_cursor"] = json!(commitment("rows"));
            }
            capture.add(json!({"type":"rows","data_source":"people"}),
                if index == 0 {"people-first"} else {"people-tail"}, "POST", "/v1/data_sources/people/query",
                json!({"filter_properties":["code"]}), Some(body),
                json!({"object":"list","has_more":index==0,"next_cursor":if index==0 {json!(commitment("rows"))} else {Value::Null},
                    "request_status":{"type":"complete"},"results":[{"object":"page","id":id,"parent":{"data_source_id":"people"},
                        "properties":{"Code":{"id":"code","type":"number","number":index+1}}}]}),
                Some(json!({"series":"rows:people","ordinal":index,"has_more":index==0,"next_receipt":if index==0 {json!("people-tail")} else {Value::Null}})));
        }
        capture.add(json!({"type":"rows","data_source":"projects"}), "projects-rows", "POST", "/v1/data_sources/projects/query",
            json!({"filter_properties":["members"]}), Some(json!({"page_size":100,"result_type":"page","archive_status":"active"})),
            json!({"object":"list","has_more":false,"next_cursor":null,"request_status":{"type":"complete"},
                "results":[{"object":"page","id":"P1","parent":{"data_source_id":"projects"},"properties":{
                    "Members":{"id":"members","type":"relation","has_more":true,"relation":[{"id":"C1"}]}}}]}),
            Some(json!({"series":"rows:projects","ordinal":0,"has_more":false,"next_receipt":null})));
        for (index, target) in ["C1", "C2"].into_iter().enumerate() {
            let mut query = json!({"page_size":["25"]});
            if index == 1 {
                query["start_cursor"] = json!([commitment("members")]);
            }
            capture.add(json!({"type":"property","data_source":"projects","page":"P1","property":"members"}),
                if index == 0 {"members-first"} else {"members-tail"}, "GET", "/v1/pages/P1/properties/members", query, None,
                json!({"object":"list","has_more":index==0,"next_cursor":if index==0 {json!(commitment("members"))} else {Value::Null},
                    "results":[{"object":"property_item","id":"members","type":"relation","relation":{"id":target}}]}),
                Some(json!({"series":"property:projects:P1:members","ordinal":index,"has_more":index==0,"next_receipt":if index==0 {json!("members-tail")} else {Value::Null}})));
        }
        capture
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        kind: Value,
        id: &str,
        method: &str,
        path: &str,
        query: Value,
        body: Option<Value>,
        response: Value,
        enumeration: Option<Value>,
    ) {
        let digest = self.store.put_json(&response).unwrap();
        self.manifest.observations.push(serde_json::from_value(json!({"id":id,"kind":kind,"observed_ms":2,
            "request":{"method":method,"path":path,"headers":{"Notion-Version":"2026-12-01"},"query":query,"body":body},
            "response":{"status":200,"headers":{},"body":digest},"enumeration":enumeration,"transformations":[]})).unwrap());
    }

    fn receipt(&mut self, id: &str) -> &mut ObservationReceipt {
        self.manifest
            .observations
            .iter_mut()
            .find(|r| r.id == id)
            .unwrap()
    }

    fn body(&mut self, id: &str, mutate: impl FnOnce(&mut Value)) {
        let digest = self.receipt(id).response.body.clone();
        let mut body: Value = self.store.read_json(&digest).unwrap();
        mutate(&mut body);
        let digest = self.store.put_json(&body).unwrap();
        self.receipt(id).response.body = digest;
    }

    fn read(&self, profile: BehaviorProfile) -> SourceData {
        let root = self.store.put_json(&self.manifest).unwrap();
        SourceData::read_with_profile(&self.store, &root, profile).unwrap()
    }

    fn extend_chain(&mut self, property: bool) {
        let (tail_id, last_id, cursor) = if property {
            ("members-tail", "members-last", commitment("members-last"))
        } else {
            ("people-tail", "people-last", commitment("rows-last"))
        };
        let mut last = self.receipt(tail_id).clone();
        last.id = last_id.into();
        last.enumeration.as_mut().unwrap().ordinal = 2;
        if property {
            last.request
                .query
                .insert("start_cursor".into(), vec![cursor.clone()]);
        } else {
            last.request.body.as_mut().unwrap()["start_cursor"] = json!(cursor);
        }
        let mut body: Value = self.store.read_json(&last.response.body).unwrap();
        body["results"] = json!([]);
        last.response.body = self.store.put_json(&body).unwrap();
        self.body(tail_id, |b| {
            b["has_more"] = json!(true);
            b["next_cursor"] = json!(cursor);
        });
        let enumeration = self.receipt(tail_id).enumeration.as_mut().unwrap();
        enumeration.has_more = true;
        enumeration.next_receipt = Some(last_id.into());
        self.manifest.observations.push(last);
    }
}

impl Drop for Captured {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn v1_capture_independently_admits_complete_two_page_rows_and_properties() {
    let mut fixture = Captured::new();
    fixture.manifest.observations.reverse();
    let source = fixture.read(BehaviorProfile::RefListV1);
    assert!(source.all_gaps().is_empty(), "{:?}", source.all_gaps());
    assert!(source.tables["people"].enumeration_complete);
    assert!(
        matches!(&source.tables["projects"].records["P1"].fields["members"].value, Some(SourceValue::References(targets)) if targets.len() == 2)
    );
}

#[test]
fn v1_capture_rejects_three_page_cursor_cycles_with_other_chain_metadata_valid() {
    for property in [false, true] {
        let mut fixture = Captured::new();
        fixture.extend_chain(property);
        let healthy = fixture.read(BehaviorProfile::RefListV1);
        assert!(healthy.all_gaps().is_empty(), "{:?}", healthy.all_gaps());
        let (tail_id, last_id, repeated) = if property {
            ("members-tail", "members-last", commitment("members"))
        } else {
            ("people-tail", "people-last", commitment("rows"))
        };
        fixture.body(tail_id, |b| b["next_cursor"] = json!(repeated));
        if property {
            fixture
                .receipt(last_id)
                .request
                .query
                .insert("start_cursor".into(), vec![repeated]);
            assert!(fixture.read(BehaviorProfile::RefListV1).tables["projects"].records["P1"].fields["members"].value.is_none());
        } else {
            fixture.receipt(last_id).request.body.as_mut().unwrap()["start_cursor"] =
                json!(repeated);
            assert!(
                !fixture.read(BehaviorProfile::RefListV1).tables["people"].enumeration_complete
            );
        }
    }
}

#[test]
fn v1_capture_rejects_wrong_row_request_and_continuation_even_with_intact_manifest_hashes() {
    for corruption in [
        "method",
        "path",
        "cursor",
        "redacted",
        "first_cursor",
        "terminal_cursor",
        "missing_tail",
        "series",
        "ordinal",
        "link",
        "version",
        "manifest_version",
        "projection",
        "incomplete",
    ] {
        let mut fixture = Captured::new();
        match corruption {
            "method" => fixture.receipt("people-tail").request.method = "GET".into(),
            "path" => {
                fixture.receipt("people-tail").request.path = "/v1/data_sources/other/query".into()
            }
            "cursor" | "redacted" => {
                fixture
                    .receipt("people-tail")
                    .request
                    .body
                    .as_mut()
                    .unwrap()["start_cursor"] = json!(if corruption == "redacted" {
                    "[REDACTED]".into()
                } else {
                    commitment("wrong")
                })
            }
            "first_cursor" => {
                fixture
                    .receipt("people-first")
                    .request
                    .body
                    .as_mut()
                    .unwrap()["start_cursor"] = json!(commitment("unexpected"))
            }
            "terminal_cursor" => fixture.body("people-tail", |b| {
                b["next_cursor"] = json!(commitment("unexpected"))
            }),
            "missing_tail" => {
                fixture
                    .manifest
                    .observations
                    .retain(|r| r.id != "people-tail");
                fixture
                    .receipt("people-first")
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .next_receipt = None;
            }
            "series" => {
                fixture
                    .receipt("people-tail")
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .series = "rows:other".into()
            }
            "ordinal" => {
                fixture
                    .receipt("people-tail")
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .ordinal = 2
            }
            "link" => {
                fixture
                    .receipt("people-first")
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .next_receipt = None
            }
            "version" => {
                fixture
                    .receipt("people-tail")
                    .request
                    .headers
                    .insert("Notion-Version".into(), "old".into());
            }
            "manifest_version" => fixture.manifest.api_version = "old".into(),
            "projection" => {
                fixture
                    .receipt("people-tail")
                    .request
                    .query
                    .insert("filter_properties".into(), vec![]);
            }
            "incomplete" => fixture.body("people-tail", |b| {
                b["request_status"] = json!({"type":"incomplete"})
            }),
            _ => unreachable!(),
        }
        let source = fixture.read(BehaviorProfile::RefListV1);
        assert!(
            !source.tables["people"].enumeration_complete,
            "{corruption}"
        );
    }
}

#[test]
fn v1_capture_rejects_wrong_property_request_and_continuation_but_preserves_legacy_path() {
    for corruption in [
        "method",
        "path",
        "cursor",
        "redacted",
        "first_cursor",
        "terminal_cursor",
        "missing_tail",
        "series",
        "ordinal",
        "link",
        "version",
        "incomplete",
    ] {
        let mut fixture = Captured::new();
        match corruption {
            "method" => fixture.receipt("members-tail").request.method = "POST".into(),
            "path" => {
                fixture.receipt("members-tail").request.path =
                    "/v1/pages/other/properties/members".into()
            }
            "cursor" | "redacted" => {
                fixture.receipt("members-tail").request.query.insert(
                    "start_cursor".into(),
                    vec![if corruption == "redacted" {
                        "[REDACTED]".into()
                    } else {
                        commitment("wrong")
                    }],
                );
            }
            "first_cursor" => {
                fixture
                    .receipt("members-first")
                    .request
                    .query
                    .insert("start_cursor".into(), vec![commitment("unexpected")]);
            }
            "terminal_cursor" => fixture.body("members-tail", |b| {
                b["next_cursor"] = json!(commitment("unexpected"))
            }),
            "missing_tail" => {
                fixture
                    .manifest
                    .observations
                    .retain(|r| r.id != "members-tail");
                fixture
                    .receipt("members-first")
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .next_receipt = None;
            }
            "series" => {
                fixture
                    .receipt("members-tail")
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .series = "property:other".into()
            }
            "ordinal" => {
                fixture
                    .receipt("members-tail")
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .ordinal = 2
            }
            "link" => {
                fixture
                    .receipt("members-first")
                    .enumeration
                    .as_mut()
                    .unwrap()
                    .next_receipt = None
            }
            "version" => {
                fixture
                    .receipt("members-tail")
                    .request
                    .headers
                    .insert("Notion-Version".into(), "old".into());
            }
            "incomplete" => fixture.body("members-tail", |b| {
                b["request_status"] = json!({"type":"incomplete"})
            }),
            _ => unreachable!(),
        }
        let source = fixture.read(BehaviorProfile::RefListV1);
        assert!(
            source.tables["projects"].records["P1"].fields["members"]
                .value
                .is_none(),
            "{corruption}"
        );
        if matches!(
            corruption,
            "method"
                | "path"
                | "cursor"
                | "redacted"
                | "first_cursor"
                | "terminal_cursor"
                | "version"
        ) {
            assert!(fixture.read(BehaviorProfile::LegacyV0).tables["projects"].records["P1"].fields["members"].value.is_some(), "legacy changed for {corruption}");
        }
    }
}
