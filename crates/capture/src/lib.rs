//! Bounded source collection. Capture does not interpret migration semantics.
//!
//! Captures contain retained application observations, not trusted expected answers.
//! Importing a synthetic fixture cannot promote it to native evidence.

mod fixture;
mod native_fixture;
mod notion;
mod provision;
mod source_journal;
mod source_property;
mod source_trace;
mod write_transport;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uncede_artifact::{
    CaptureManifest, Digest, FORMAT_VERSION, ObjectStore, ObservationKind, SourceScope,
    read_reference, write_reference,
};
use url::Url;

pub use fixture::import_fixture;
pub use native_fixture::{
    NativeFixtureSchema, ProvisionedNativeFixture, load_native_fixture, provision_native_fixture,
};
pub use notion::{NotionConnection, capture_notion, capture_notion_with_profile};
pub use provision::{
    ParentPageGrant, ProvisionFixtureRequest, ProvisionedFixture, load_provisioned_fixture,
    provision_customers_tasks,
};
pub use source_trace::{
    DisposableSourceSession, RecordSourceTracesRequest, RecordedSourceTraces, TraceFailure,
    record_source_traces,
};
pub use write_transport::ApiReceipt as SourceRequestReceipt;

pub const NOTION_API_VERSION: &str = "2026-12-01";
pub(crate) const REDACTED: &str = "[REDACTED]";
const CURSOR_COMMITMENTS: &str = "V1 pagination cursors are retained as sha256 commitments; original continuation bytes are not retained";
const CURSOR_TRANSFORMATION: &str =
    "Opaque pagination cursors replaced by sha256 commitments; continuation bytes are not retained";

/// Every native collection has finite traversal, memory, retry, and time budgets.
#[derive(Clone, Debug)]
pub struct CaptureBounds {
    pub max_data_sources: usize,
    pub max_pages_per_enumeration: u32,
    pub property_page_size: u32,
    pub max_rows: usize,
    pub max_properties_per_data_source: usize,
    pub max_requests: usize,
    pub max_attempts: u32,
    pub max_elapsed: Duration,
    pub request_timeout: Duration,
    pub max_response_bytes: usize,
    pub max_total_response_bytes: usize,
}

impl Default for CaptureBounds {
    fn default() -> Self {
        Self {
            max_data_sources: 16,
            max_pages_per_enumeration: 256,
            property_page_size: 100,
            max_rows: 10_000,
            max_properties_per_data_source: 512,
            max_requests: 10_000,
            max_attempts: 3,
            max_elapsed: Duration::from_secs(900),
            request_timeout: Duration::from_secs(30),
            max_response_bytes: 8 * 1024 * 1024,
            max_total_response_bytes: 256 * 1024 * 1024,
        }
    }
}

impl CaptureBounds {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=64).contains(&self.max_data_sources),
            "max_data_sources must be 1..=64"
        );
        ensure!(
            (1..=10_000).contains(&self.max_pages_per_enumeration),
            "invalid page budget"
        );
        ensure!(
            (1..=100).contains(&self.property_page_size),
            "property page size must be 1..=100"
        );
        ensure!(
            (1..=1_000_000).contains(&self.max_rows),
            "invalid row budget"
        );
        ensure!(
            (1..=1024).contains(&self.max_properties_per_data_source),
            "invalid property budget"
        );
        ensure!(
            (1..=100_000).contains(&self.max_requests),
            "invalid request budget"
        );
        ensure!(
            (1..=10).contains(&self.max_attempts),
            "max_attempts must be 1..=10"
        );
        ensure!(
            !self.max_elapsed.is_zero() && self.max_elapsed <= Duration::from_secs(86_400),
            "invalid elapsed-time budget"
        );
        ensure!(
            !self.request_timeout.is_zero() && self.request_timeout <= self.max_elapsed,
            "invalid request timeout"
        );
        ensure!(
            (1..=64 * 1024 * 1024).contains(&self.max_response_bytes),
            "invalid response-byte budget"
        );
        ensure!(
            self.max_total_response_bytes >= self.max_response_bytes
                && self.max_total_response_bytes <= 1024 * 1024 * 1024,
            "invalid total-byte budget"
        );
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct NotionCaptureRequest {
    pub scope: SourceScope,
    pub output: PathBuf,
    pub bounds: CaptureBounds,
}

#[derive(Clone, Debug)]
pub struct SealedCapture {
    pub root: Digest,
    pub manifest: CaptureManifest,
    pub store: ObjectStore,
}

/// Open an immutable capture reference and verify its complete retained object set.
pub fn open_capture(output: impl AsRef<Path>) -> Result<SealedCapture> {
    let store = ObjectStore::new(output);
    let root = read_reference(&store.root().join("capture.ref"), "capture")?;
    let manifest: CaptureManifest = store.read_json(&root)?;
    let capture = SealedCapture {
        root,
        manifest,
        store,
    };
    validate_capture(&capture)?;
    Ok(capture)
}

/// Validate storage integrity and safe observation envelopes without vendor evaluation.
pub fn validate_capture(capture: &SealedCapture) -> Result<()> {
    capture.store.read(&capture.root)?;
    capture.manifest.validate(&capture.store)?;
    ensure!(
        capture.manifest.format_version == FORMAT_VERSION,
        "unsupported capture format"
    );
    let encoded = serde_json::to_vec(&capture.manifest)?;
    ensure!(
        Digest::of(&encoded) == capture.root,
        "capture manifest root mismatch"
    );
    let sources: BTreeSet<_> = capture.manifest.scope.data_sources.iter().collect();
    ensure!(
        sources.len() == capture.manifest.scope.data_sources.len(),
        "duplicate selected data source"
    );
    ensure!(
        capture.manifest.api_version == NOTION_API_VERSION,
        "unsupported Notion observation version"
    );
    let mut admitted_pages = BTreeMap::<String, BTreeSet<String>>::new();
    for receipt in &capture.manifest.observations {
        if let ObservationKind::Rows { data_source } = &receipt.kind {
            if receipt.response.status != 200 {
                continue;
            }
            let body: Value = capture.store.read_json(&receipt.response.body)?;
            for row in body
                .get("results")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let page = row
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| uuid_id(id).ok());
                let parent = row
                    .pointer("/parent/data_source_id")
                    .and_then(Value::as_str)
                    .and_then(|id| uuid_id(id).ok());
                if let (Some(page), Some(parent)) = (page, parent)
                    && &parent == data_source
                    && sources.contains(data_source)
                {
                    admitted_pages.entry(page).or_default().insert(parent);
                }
            }
        }
    }
    for receipt in &capture.manifest.observations {
        let cursor_commitments = capture
            .manifest
            .assumptions
            .iter()
            .any(|a| a == CURSOR_COMMITMENTS)
            && receipt
                .transformations
                .iter()
                .any(|t| t == CURSOR_TRANSFORMATION);
        ensure!(
            receipt.observed_ms >= capture.manifest.interval.started_ms
                && receipt.observed_ms <= capture.manifest.interval.finished_ms,
            "observation lies outside capture interval"
        );
        ensure!(
            matches!(receipt.request.method.as_str(), "GET" | "POST"),
            "capture contains an unpermitted request method"
        );
        validate_read_path(
            &receipt.request.method,
            &receipt.request.path,
            &capture.manifest.scope,
        )?;
        match &receipt.kind {
            ObservationKind::Schema { data_source, phase } => {
                ensure!(
                    sources.contains(data_source)
                        && matches!(phase.as_str(), "before" | "after")
                        && receipt.request.method == "GET"
                        && receipt.request.path == format!("/v1/data_sources/{data_source}"),
                    "schema receipt does not match selected scope"
                );
            }
            ObservationKind::Rows { data_source } => {
                ensure!(
                    sources.contains(data_source)
                        && receipt.request.method == "POST"
                        && receipt.request.path == format!("/v1/data_sources/{data_source}/query"),
                    "row receipt does not match selected scope"
                );
            }
            ObservationKind::Property {
                data_source,
                page,
                property,
            } => {
                ensure!(
                    admitted_pages
                        .get(page)
                        .is_some_and(|parents| parents.contains(data_source))
                        && receipt.request.method == "GET"
                        && receipt.request.path
                            == format!("/v1/pages/{page}/properties/{property}"),
                    "property read has no admitted selected page identity"
                );
            }
            ObservationKind::Access { data_source } => {
                ensure!(
                    sources.contains(data_source) && receipt.request.method == "GET",
                    "access receipt is outside selected scope"
                );
                if receipt.request.path != format!("/v1/data_sources/{data_source}") {
                    let page = receipt
                        .request
                        .path
                        .strip_prefix("/v1/pages/")
                        .context("unadmitted access operation")?;
                    ensure!(
                        admitted_pages
                            .get(page)
                            .is_some_and(|parents| parents.contains(data_source)),
                        "access read has no admitted selected page identity"
                    );
                }
            }
            ObservationKind::SourceTrace { .. } => {
                bail!("source edit trace admission is separate from capture reads")
            }
        }
        for (key, value) in &receipt.request.headers {
            ensure!(
                key.eq_ignore_ascii_case("notion-version")
                    && value == &capture.manifest.api_version,
                "unapproved request header in capture"
            );
        }
        for key in receipt.response.headers.keys() {
            ensure!(
                safe_response_header(key),
                "unapproved response header in capture"
            );
        }
        if let Some(body) = &receipt.request.body {
            ensure_redacted(body, cursor_commitments)?;
        }
        for (key, values) in &receipt.request.query {
            ensure!(
                matches!(
                    key.as_str(),
                    "filter_properties" | "page_size" | "start_cursor"
                ),
                "unapproved query parameter in capture"
            );
            if sensitive_key(key) {
                ensure!(
                    values.iter().all(|value| value == REDACTED
                        || cursor_commitments && key == "start_cursor" && cursor_commitment(value)),
                    "sensitive query metadata retained"
                );
            }
        }
        let body: Value = capture.store.read_json(&receipt.response.body)?;
        ensure_redacted(&body, cursor_commitments)?;
    }
    Ok(())
}

pub(crate) fn seal(output: &Path, manifest: CaptureManifest) -> Result<SealedCapture> {
    let store = ObjectStore::new(output);
    let root = store.put_json(&manifest)?;
    let capture = SealedCapture {
        root,
        manifest,
        store,
    };
    validate_capture(&capture)?;
    let reference = output.join("capture.ref");
    if reference.exists() {
        ensure!(
            read_reference(&reference, "capture")? == capture.root,
            "output already contains a different immutable capture"
        );
    } else {
        write_reference(&reference, "capture", capture.root.clone())?;
    }
    Ok(capture)
}

pub(crate) fn normalize_scope(mut scope: SourceScope, maximum: usize) -> Result<SourceScope> {
    ensure!(
        !scope.instance.trim().is_empty() && scope.instance.len() <= 512,
        "source instance must be a nonempty bounded alias"
    );
    ensure!(
        !scope.data_sources.is_empty() && scope.data_sources.len() <= maximum,
        "selected data-source count exceeds bounds"
    );
    for id in &mut scope.data_sources {
        *id = uuid::Uuid::parse_str(id)
            .context("selected data-source identity must be a UUID")?
            .hyphenated()
            .to_string();
    }
    let unique: BTreeSet<_> = scope.data_sources.iter().collect();
    ensure!(
        unique.len() == scope.data_sources.len(),
        "selected data sources contain duplicate identities"
    );
    Ok(scope)
}

pub(crate) fn uuid_id(value: &str) -> Result<String> {
    Ok(uuid::Uuid::parse_str(value)
        .context("response identity is not a UUID")?
        .hyphenated()
        .to_string())
}

pub(crate) fn valid_property_id(value: &str) -> bool {
    if value.is_empty() || value.len() > 256 {
        return false;
    }
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let ch = bytes[index];
        if ch.is_ascii_alphanumeric() || b"-._~".contains(&ch) {
            index += 1;
        } else if ch == b'%'
            && index + 2 < bytes.len()
            && bytes[index + 1].is_ascii_hexdigit()
            && bytes[index + 2].is_ascii_hexdigit()
        {
            index += 3;
        } else {
            return false;
        }
    }
    let path = format!("/v1/pages/00000000-0000-4000-8000-000000000001/properties/{value}");
    Url::parse(&format!("https://api.notion.com{path}"))
        .is_ok_and(|url| url.path() == path && url.query().is_none() && url.fragment().is_none())
}

pub(crate) fn validate_read_path(method: &str, path: &str, scope: &SourceScope) -> Result<()> {
    ensure!(
        !path.contains('?') && !path.contains('#') && !path.contains('\\'),
        "untrusted request path"
    );
    let segments: Vec<_> = path.split('/').collect();
    match segments.as_slice() {
        ["", "v1", "data_sources", id] if method == "GET" => {
            ensure!(
                scope.data_sources.iter().any(|allowed| allowed == id),
                "data source is outside selected scope"
            );
        }
        ["", "v1", "data_sources", id, "query"] if method == "POST" => {
            ensure!(
                scope.data_sources.iter().any(|allowed| allowed == id),
                "query data source is outside selected scope"
            );
        }
        ["", "v1", "pages", page] if method == "GET" => {
            uuid_id(page)?;
        }
        ["", "v1", "pages", page, "properties", property] if method == "GET" => {
            uuid_id(page)?;
            ensure!(valid_property_id(property), "untrusted property path");
        }
        _ => bail!("capture operation is not an admitted read"),
    }
    Ok(())
}

pub(crate) fn safe_response_header(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "content-type" | "date" | "retry-after" | "x-request-id"
    )
}

pub(crate) fn sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace('-', "_");
    key.contains("cursor")
        || key.starts_with("session")
        || matches!(
            key.as_str(),
            "next_url"
                | "authorization"
                | "proxy_authorization"
                | "cookie"
                | "set_cookie"
                | "access_token"
                | "refresh_token"
                | "client_secret"
                | "token"
        )
}

/// Only retained JSON is transformed; callers continue pagination with ephemeral originals.
pub(crate) fn redact(value: &mut Value, secret: Option<&str>, paths: &mut Vec<String>) {
    fn walk(
        value: &mut Value,
        secret: Option<&str>,
        path: &str,
        changes: &mut Vec<String>,
        metadata: bool,
    ) {
        match value {
            Value::Object(map) => {
                let original = std::mem::take(map);
                for (mut key, mut item) in original {
                    if let Some(secret) = secret.filter(|secret| !secret.is_empty())
                        && key.contains(secret)
                    {
                        key = key.replace(secret, REDACTED);
                        changes.push("redacted runtime secret from an application key".into());
                    }
                    let child = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
                    if metadata
                        && sensitive_key(&key)
                        && !item.is_null()
                        && item.as_str() != Some(REDACTED)
                    {
                        item = Value::String(REDACTED.into());
                        changes.push(format!("redacted sensitive metadata at {child}"));
                    } else {
                        walk(
                            &mut item,
                            secret,
                            &child,
                            changes,
                            metadata && key != "properties",
                        );
                    }
                    map.insert(key, item);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    walk(item, secret, &format!("{path}/{index}"), changes, metadata);
                }
            }
            Value::String(text) => {
                if let Some(secret) = secret.filter(|secret| !secret.is_empty())
                    && text.contains(secret)
                {
                    *text = text.replace(secret, REDACTED);
                    changes.push(format!("redacted runtime secret at {path}"));
                }
            }
            _ => {}
        }
    }
    walk(value, secret, "", paths, true);
}

fn cursor_commitment(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|digest| digest.parse::<Digest>().is_ok())
}

fn ensure_redacted(value: &Value, cursor_commitments: bool) -> Result<()> {
    fn inspect(value: &Value, metadata: bool, cursor_commitments: bool) -> Result<()> {
        match value {
            Value::Object(map) => {
                for (key, item) in map {
                    if metadata && sensitive_key(key) {
                        ensure!(
                            item.is_null()
                                || item.as_str() == Some(REDACTED)
                                || cursor_commitments
                                    && matches!(key.as_str(), "start_cursor" | "next_cursor")
                                    && item.as_str().is_some_and(cursor_commitment),
                            "sensitive observation metadata retained"
                        );
                    }
                    inspect(item, metadata && key != "properties", cursor_commitments)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    inspect(item, metadata, cursor_commitments)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    inspect(value, true, cursor_commitments)
}

pub(crate) fn retained_headers(input: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    input
        .iter()
        .filter(|(key, _)| safe_response_header(key))
        .map(|(key, value)| (key.to_ascii_lowercase(), value.clone()))
        .collect()
}

pub(crate) fn read_bounded_file(path: &Path, maximum: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.file_type().is_file() && metadata.len() <= maximum,
        "input is not a bounded regular file"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(maximum + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        (bytes.len() as u64) <= maximum,
        "input file exceeded its byte limit"
    );
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redaction_keeps_unknown_application_fields_and_removes_metadata() {
        let mut value = json!({"next_cursor":"opaque-session", "property_item":{"next_url":"https://evil.invalid/?start_cursor=secret"}, "unknown":{"kept":42}, "message":"credentialABC echoed"});
        let mut changes = vec![];
        redact(&mut value, Some("credentialABC"), &mut changes);
        assert_eq!(value["next_cursor"], REDACTED);
        assert_eq!(value["property_item"]["next_url"], REDACTED);
        assert_eq!(value["unknown"]["kept"], 42);
        assert!(!value.to_string().contains("credentialABC"));
        assert!(!value.to_string().contains("opaque-session"));
        assert_eq!(changes.len(), 3);
    }

    #[test]
    fn encoded_ids_stay_encoded_but_paths_cannot_escape() {
        assert!(valid_property_id("f%3A%5Cp"));
        assert!(!valid_property_id("../secret"));
        assert!(!valid_property_id("%2e%2e"));
        assert!(!valid_property_id("p?start_cursor=secret"));
        assert!(!valid_property_id("//evil.invalid"));
    }

    #[test]
    fn user_property_names_are_not_mistaken_for_transport_metadata() {
        let mut value = json!({"properties":{"token":{"id":"tkn1","type":"number","number":3},"session_id":{"id":"sess","type":"rich_text","rich_text":[]}},"runtime-secret-key":{"kept":true}});
        let mut changes = vec![];
        redact(&mut value, Some("runtime-secret-key"), &mut changes);
        assert_eq!(value["properties"]["token"]["number"], 3);
        assert_eq!(value["properties"]["session_id"]["id"], "sess");
        assert!(!value.to_string().contains("runtime-secret-key"));
        assert!(!changes.join(" ").contains("runtime-secret-key"));
        ensure_redacted(&value, false).unwrap();
    }
}
