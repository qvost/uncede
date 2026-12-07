use crate::{
    NOTION_API_VERSION, REDACTED, SealedCapture, normalize_scope, read_bounded_file, redact,
    retained_headers, seal, sensitive_key, validate_read_path,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use uncede_artifact::{
    CaptureLimit, CaptureManifest, Digest, EnumerationReceipt, EvidenceOrigin, FORMAT_VERSION,
    ObjectStore, ObservationInterval, ObservationKind, ObservationReceipt, RequestReceipt,
    ResponseReceipt, SourceScope,
};

const MAX_INPUT: u64 = 16 * 1024 * 1024;
const MAX_OBSERVATIONS: usize = 20_000;

#[derive(Deserialize)]
struct Fixture {
    format_version: u32,
    evidence_kind: String,
    fixture_name: String,
    channel: FixtureChannel,
    scope: FixtureScope,
    interval: FixtureInterval,
    observations: Vec<FixtureObservation>,
    #[serde(default)]
    limitations: Vec<String>,
}

#[derive(Deserialize)]
struct FixtureChannel {
    api_version: String,
    mode: String,
    source_instance: String,
}
#[derive(Deserialize)]
struct FixtureScope {
    data_source_ids: Vec<String>,
}
#[derive(Deserialize)]
struct FixtureInterval {
    start: String,
    end: String,
}

#[derive(Deserialize)]
struct FixtureObservation {
    id: String,
    synthetic: bool,
    finished_at: String,
    request: FixtureRequest,
    response: FixtureResponse,
    pagination: Option<FixturePagination>,
}

#[derive(Deserialize, Serialize)]
struct FixtureRequest {
    method: String,
    path: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    query: Vec<(String, String)>,
    body: Option<Value>,
}

#[derive(Deserialize)]
struct FixtureResponse {
    status: u16,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    body_path: String,
    body_sha256: Digest,
}

#[derive(Clone, Deserialize)]
struct FixturePagination {
    enumeration: String,
    ordinal: u32,
    next_observation: Option<String>,
}

fn timestamp(value: &str) -> Result<u64> {
    let time =
        chrono::DateTime::parse_from_rfc3339(value).context("invalid fixture observation time")?;
    u64::try_from(time.timestamp_millis()).context("fixture observation predates Unix epoch")
}

/// Verify and reseal a v0 preflight fixture without promoting its evidence origin.
/// Repeated imports of the same fixture produce the same v1 content root.
pub fn import_fixture(
    manifest_path: impl AsRef<Path>,
    output: impl AsRef<Path>,
) -> Result<SealedCapture> {
    let path = manifest_path.as_ref();
    let bytes = read_bounded_file(path, MAX_INPUT)?;
    let fixture: Fixture =
        serde_json::from_slice(&bytes).context("invalid synthetic fixture manifest")?;
    ensure!(
        fixture.format_version == 0
            && fixture.evidence_kind == "synthetic_api_fixture"
            && fixture.channel.mode == "synthetic",
        "only explicitly synthetic v0 fixtures may use this importer"
    );
    ensure!(
        fixture.channel.api_version == NOTION_API_VERSION,
        "fixture uses an unsupported Notion version"
    );
    ensure!(
        !fixture.observations.is_empty() && fixture.observations.len() <= MAX_OBSERVATIONS,
        "invalid fixture observation count"
    );
    ensure!(
        fixture.observations.iter().all(|item| item.synthetic),
        "fixture includes an observation not explicitly marked synthetic"
    );
    let fixture_root = path
        .parent()
        .context("fixture manifest has no parent directory")?
        .canonicalize()?;
    let digest_path = fixture_root.join("capture.sha256");
    if digest_path.exists() {
        let expected = String::from_utf8(read_bounded_file(&digest_path, 128)?)?;
        ensure!(
            expected.trim() == Digest::of(&bytes).as_str(),
            "fixture manifest digest mismatch"
        );
    }
    let scope = normalize_scope(
        SourceScope {
            instance: fixture.channel.source_instance,
            data_sources: fixture.scope.data_source_ids,
        },
        64,
    )?;
    let interval = ObservationInterval {
        started_ms: timestamp(&fixture.interval.start)?,
        finished_ms: timestamp(&fixture.interval.end)?,
    };
    ensure!(
        interval.started_ms <= interval.finished_ms,
        "fixture interval is reversed"
    );
    let mut loaded = Vec::with_capacity(fixture.observations.len());
    let mut total_bytes = 0_u64;
    for observation in fixture.observations {
        validate_read_path(
            &observation.request.method,
            &observation.request.path,
            &scope,
        )?;
        let expected_name = format!("objects/{}.json", observation.response.body_sha256);
        ensure!(
            observation.response.body_path == expected_name,
            "fixture body path does not match its content identity"
        );
        let body_path = fixture_root.join(&expected_name);
        ensure!(
            body_path.canonicalize()?.starts_with(&fixture_root),
            "fixture object escapes its input directory"
        );
        let body_bytes = read_bounded_file(&body_path, MAX_INPUT)?;
        total_bytes = total_bytes
            .checked_add(body_bytes.len() as u64)
            .context("fixture size overflow")?;
        ensure!(
            total_bytes <= 256 * 1024 * 1024,
            "fixture exceeds total-byte budget"
        );
        ensure!(
            Digest::of(&body_bytes) == observation.response.body_sha256,
            "fixture response body digest mismatch"
        );
        let value: Value =
            serde_json::from_slice(&body_bytes).context("fixture response body is not JSON")?;
        loaded.push((observation, value));
    }

    let mut completed_first_pages = BTreeMap::<Digest, FixturePagination>::new();
    for (observation, _) in loaded.iter_mut().rev() {
        if observation.request.path.ends_with("/query")
            && observation
                .request
                .body
                .as_ref()
                .and_then(|body| body.get("start_cursor"))
                .is_none()
        {
            let key = Digest::of(&serde_json::to_vec(&observation.request)?);
            if observation.response.status == 200 {
                if let Some(pagination) = &observation.pagination {
                    completed_first_pages.insert(key, pagination.clone());
                }
            } else if observation.pagination.is_none()
                && let Some(pagination) = completed_first_pages.get(&key)
            {
                let mut attempt = pagination.clone();
                attempt.next_observation = None;
                observation.pagination = Some(attempt);
            }
        }
    }
    let mut page_sources = BTreeMap::<String, String>::new();
    for (_, value) in &loaded {
        if let Some(rows) = value.get("results").and_then(Value::as_array) {
            for row in rows {
                if let (Some(id), Some(source)) = (
                    row.get("id").and_then(Value::as_str),
                    row.pointer("/parent/data_source_id")
                        .and_then(Value::as_str),
                ) {
                    ensure!(
                        scope.data_sources.iter().any(|allowed| allowed == source),
                        "fixture row is outside selected source scope"
                    );
                    if let Some(old) = page_sources.insert(id.into(), source.into()) {
                        ensure!(
                            old == source,
                            "fixture page has conflicting source identities"
                        );
                    }
                }
            }
        }
    }
    let store = ObjectStore::new(output.as_ref());
    let mut observations = Vec::with_capacity(loaded.len());
    for (observation, original) in loaded {
        let kind = fixture_kind(&observation, &page_sources)?;
        let observed_ms = timestamp(&observation.finished_at)?;
        ensure!(
            observed_ms >= interval.started_ms && observed_ms <= interval.finished_ms,
            "fixture receipt lies outside its interval"
        );
        let mut transformations =
            vec!["Imported explicitly synthetic preflight observation; not native evidence".into()];
        let mut body = original;
        redact(&mut body, None, &mut transformations);
        let body_digest = store.put_json(&body)?;
        let mut request_body = observation.request.body;
        if let Some(value) = &mut request_body {
            redact(value, None, &mut transformations);
        }
        let mut query = BTreeMap::<String, Vec<String>>::new();
        for (key, mut value) in observation.request.query {
            ensure!(
                matches!(
                    key.as_str(),
                    "filter_properties" | "page_size" | "start_cursor"
                ),
                "unapproved fixture query parameter"
            );
            if sensitive_key(&key) {
                value = REDACTED.into();
                transformations.push("Redacted request continuation metadata".into());
            }
            query.entry(key).or_default().push(value);
        }
        let headers = observation
            .request
            .headers
            .into_iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("notion-version"))
            .collect();
        let enumeration = observation.pagination.map(|pagination| EnumerationReceipt {
            series: pagination.enumeration,
            ordinal: pagination.ordinal,
            has_more: body
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            next_receipt: pagination.next_observation,
        });
        observations.push(ObservationReceipt {
            id: observation.id,
            kind,
            observed_ms,
            request: RequestReceipt {
                method: observation.request.method,
                path: observation.request.path,
                headers,
                query,
                body: request_body,
            },
            response: ResponseReceipt {
                status: observation.response.status,
                headers: retained_headers(&observation.response.headers),
                body: body_digest,
            },
            enumeration,
            transformations,
        });
    }
    let mut manifest = CaptureManifest {
        format_version: FORMAT_VERSION,
        origin: EvidenceOrigin::Synthetic,
        api_version: NOTION_API_VERSION.into(),
        scope,
        interval,
        observations,
        limits: vec![],
        assumptions: vec![
            format!(
                "Imported synthetic fixture {} from manifest {}",
                fixture.fixture_name,
                Digest::of(&bytes)
            ),
            "Synthetic observations cannot satisfy native source evidence requirements".into(),
            "No source sharing-equivalence or atomic-snapshot claim".into(),
        ],
        parent: None,
    };
    manifest.assumptions.extend(fixture.limitations);
    derive_limits(&mut manifest, &store)?;
    seal(output.as_ref(), manifest)
}

fn fixture_kind(
    observation: &FixtureObservation,
    page_sources: &BTreeMap<String, String>,
) -> Result<ObservationKind> {
    let parts: Vec<_> = observation.request.path.split('/').collect();
    match parts.as_slice() {
        ["", "v1", "data_sources", source] => Ok(ObservationKind::Schema {
            data_source: (*source).into(),
            phase: if observation.id.ends_with("after") {
                "after"
            } else {
                "before"
            }
            .into(),
        }),
        ["", "v1", "data_sources", source, "query"] => Ok(ObservationKind::Rows {
            data_source: (*source).into(),
        }),
        ["", "v1", "pages", page, "properties", property] => Ok(ObservationKind::Property {
            data_source: page_sources
                .get(*page)
                .context("fixture property read has no admitted page identity")?
                .clone(),
            page: (*page).into(),
            property: (*property).into(),
        }),
        _ => bail!("unsupported synthetic fixture operation"),
    }
}

/// Capture-level limits are receipts about missing observations, not preservation findings.
pub(crate) fn derive_limits(manifest: &mut CaptureManifest, store: &ObjectStore) -> Result<()> {
    let mut before_schemas = BTreeMap::<String, (Value, String)>::new();
    let mut known_properties = BTreeMap::<String, BTreeSet<String>>::new();
    let mut completed_operations = BTreeSet::new();
    let mut unresolved_attempts = BTreeSet::new();
    for receipt in manifest.observations.iter().rev() {
        let enumeration = receipt
            .enumeration
            .as_ref()
            .map(|value| (&value.series, value.ordinal));
        let identity = Digest::of(&serde_json::to_vec(&serde_json::json!({
            "kind": &receipt.kind, "request": &receipt.request, "enumeration": enumeration,
        }))?);
        if receipt.response.status == 200 {
            completed_operations.insert(identity);
        } else if receipt.response.status >= 300 && !completed_operations.contains(&identity) {
            unresolved_attempts.insert(receipt.id.clone());
        }
    }
    for receipt in &manifest.observations {
        let body: Value = store.read_json(&receipt.response.body)?;
        if unresolved_attempts.contains(&receipt.id) {
            manifest.limits.push(CaptureLimit {
                code: "read_failed".into(),
                detail: format!(
                    "Read returned status {}; absence and access are not equivalent",
                    receipt.response.status
                ),
                observations: vec![receipt.id.clone()],
            });
        }
        if body.pointer("/request_status/type").and_then(Value::as_str) == Some("incomplete") {
            manifest.limits.push(CaptureLimit { code: "query_result_limit".into(), detail: "Query explicitly reported incomplete results; terminal pagination does not establish exhaustion".into(), observations: vec![receipt.id.clone()] });
        }
        if matches!(receipt.kind, ObservationKind::Rows { .. })
            && receipt.response.status == 200
            && body.get("request_status").is_some()
            && !matches!(
                body.pointer("/request_status/type").and_then(Value::as_str),
                Some("complete" | "incomplete")
            )
        {
            manifest.limits.push(CaptureLimit { code: "query_status_unrecognized".into(), detail: "Query returned an unrecognized request-status shape; completeness is unestablished".into(), observations: vec![receipt.id.clone()] });
        }
        if let ObservationKind::Schema { data_source, phase } = &receipt.kind
            && receipt.response.status == 200
        {
            let properties = body.get("properties").cloned().unwrap_or(Value::Null);
            if let Some(items) = properties.as_object() {
                known_properties
                    .entry(data_source.clone())
                    .or_default()
                    .extend(items.values().filter_map(|item| {
                        item.get("id").and_then(Value::as_str).map(str::to_owned)
                    }));
                for item in items.values() {
                    if let Some(target) = item
                        .pointer("/relation/data_source_id")
                        .and_then(Value::as_str)
                        && !manifest
                            .scope
                            .data_sources
                            .iter()
                            .any(|allowed| allowed == target)
                    {
                        manifest.limits.push(CaptureLimit { code: "related_source_outside_scope".into(), detail: "A relation depends on a data source outside selected read authority".into(), observations: vec![receipt.id.clone()] });
                    }
                }
            }
            if phase == "before" {
                before_schemas
                    .entry(data_source.clone())
                    .or_insert((properties, receipt.id.clone()));
            } else if phase == "after"
                && let Some((before, id)) = before_schemas.get(data_source)
                && *before != properties
            {
                manifest.limits.push(CaptureLimit {
                    code: "schema_drift".into(),
                    detail: "Selected schema changed during capture".into(),
                    observations: vec![id.clone(), receipt.id.clone()],
                });
            }
        }
    }
    for receipt in &manifest.observations {
        if receipt.response.status != 200 {
            continue;
        }
        if let ObservationKind::Rows { data_source } = &receipt.kind {
            let body: Value = store.read_json(&receipt.response.body)?;
            if let Some(rows) = body.get("results").and_then(Value::as_array) {
                for row in rows {
                    let observed: BTreeSet<_> = row
                        .get("properties")
                        .and_then(Value::as_object)
                        .into_iter()
                        .flat_map(|props| props.values())
                        .filter_map(|prop| {
                            prop.get("id").and_then(Value::as_str).map(str::to_owned)
                        })
                        .collect();
                    if known_properties
                        .get(data_source)
                        .is_some_and(|expected| !expected.is_subset(&observed))
                    {
                        manifest.limits.push(CaptureLimit { code: "property_projection_incomplete".into(), detail: "A row response omits schema properties; missing values are unobserved, not null".into(), observations: vec![receipt.id.clone()] });
                        break;
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{open_capture, validate_capture};
    use std::fs;
    use std::path::PathBuf;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("uncede-capture-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
            .join("capture.json")
    }

    #[test]
    fn all_twelve_fixtures_reseal_deterministically_and_keep_synthetic_origin() {
        let cases = [
            "customers-tasks",
            "query-title-only",
            "query-capped",
            "relation-inaccessible",
            "formula-unsupported",
            "schema-drift",
            "operand-null",
            "rate-limit-receipt",
            "opaque-property-id",
            "unknown-field-retained",
            "one-way-multiple-targets",
            "formula-domain-boundaries",
        ];
        for name in cases {
            let output = Temp::new();
            let first = import_fixture(fixture(name), &output.0).unwrap();
            let second = import_fixture(fixture(name), &output.0).unwrap();
            assert_eq!(first.root, second.root, "{name}");
            assert_eq!(first.manifest.origin, EvidenceOrigin::Synthetic);
            assert_eq!(first.root, open_capture(&output.0).unwrap().root);
            validate_capture(&first).unwrap();
        }
    }

    #[test]
    fn explicit_incomplete_status_and_schema_drift_remain_limits() {
        let output = Temp::new();
        let capped = import_fixture(fixture("query-capped"), &output.0).unwrap();
        assert!(
            capped
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "query_result_limit")
        );
        let output = Temp::new();
        let drifted = import_fixture(fixture("schema-drift"), &output.0).unwrap();
        assert!(
            drifted
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "schema_drift")
        );
    }

    #[test]
    fn projection_and_access_failures_are_not_empty_success() {
        let output = Temp::new();
        let incomplete = import_fixture(fixture("query-title-only"), &output.0).unwrap();
        assert!(
            incomplete
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "property_projection_incomplete")
        );
        let output = Temp::new();
        let inaccessible = import_fixture(fixture("relation-inaccessible"), &output.0).unwrap();
        assert!(
            inaccessible
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "read_failed")
        );
    }

    #[test]
    fn a_successful_retry_retains_the_attempt_without_a_false_observation_gap() {
        let output = Temp::new();
        let capture = import_fixture(fixture("rate-limit-receipt"), &output.0).unwrap();
        assert!(
            capture
                .manifest
                .observations
                .iter()
                .any(|receipt| receipt.response.status == 429)
        );
        assert!(
            !capture
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "read_failed")
        );
    }

    #[test]
    fn modified_input_object_cannot_be_resealed() {
        let input = Temp::new();
        let original_path = fixture("customers-tasks");
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(&original_path).unwrap()).unwrap();
        let original_root = original_path.parent().unwrap();
        for observation in manifest["observations"].as_array().unwrap() {
            let relative = observation["response"]["body_path"].as_str().unwrap();
            let target = input.0.join(relative);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::copy(original_root.join(relative), target).unwrap();
        }
        let path = input.0.join("capture.json");
        let first = manifest["observations"][0]["response"]["body_path"]
            .as_str()
            .unwrap()
            .to_owned();
        fs::write(input.0.join(first), b"{}").unwrap();
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let output = Temp::new();
        assert!(import_fixture(path, &output.0).is_err());
        manifest["evidence_kind"] = Value::String("native".into());
        fs::write(
            input.0.join("capture.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(import_fixture(input.0.join("capture.json"), &output.0).is_err());
    }
}
