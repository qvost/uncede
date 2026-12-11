use crate::{
    CaptureBounds, NOTION_API_VERSION, NotionCaptureRequest, REDACTED, SealedCapture,
    normalize_scope, redact, safe_response_header, seal, uuid_id, valid_property_id,
    validate_read_path,
};
use anyhow::{Result, anyhow, ensure};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::time::{Duration, Instant};
use uncede_artifact::{
    CaptureLimit, CaptureManifest, EnumerationReceipt, EvidenceOrigin, FORMAT_VERSION, ObjectStore,
    ObservationInterval, ObservationKind, ObservationReceipt, RequestReceipt, ResponseReceipt,
    now_ms,
};
use url::Url;

/// Runtime-only connection. Credentials cannot be serialized or printed by Debug.
pub struct NotionConnection {
    token: String,
    base: Url,
}

impl std::fmt::Debug for NotionConnection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("NotionConnection { token: [REDACTED] }")
    }
}

impl NotionConnection {
    pub fn new(token: String) -> Result<Self> {
        ensure!(
            !token.is_empty()
                && token.len() <= 8192
                && token.bytes().all(|byte| byte.is_ascii_graphic()),
            "Notion token must be a nonempty bounded header-safe runtime value"
        );
        Ok(Self {
            token,
            base: Url::parse("https://api.notion.com/").expect("constant Notion origin"),
        })
    }

    pub(crate) fn runtime_token(&self) -> &str {
        &self.token
    }
    pub(crate) fn origin(&self) -> &Url {
        &self.base
    }

    #[cfg(test)]
    pub(crate) fn local_test(base: Url) -> Self {
        Self {
            token: "local-notion-protocol-test-credential".into(),
            base,
        }
    }
}

#[derive(Clone)]
struct Operation {
    method: &'static str,
    path: String,
    query: BTreeMap<String, Vec<String>>,
    body: Option<Value>,
}

impl Operation {
    fn get(path: String) -> Self {
        Self {
            method: "GET",
            path,
            query: BTreeMap::new(),
            body: None,
        }
    }
}

struct NativeResponse {
    receipt: usize,
    status: u16,
    value: Option<Value>,
}

struct Collector<'a> {
    connection: &'a NotionConnection,
    client: Client,
    bounds: CaptureBounds,
    started: Instant,
    manifest: CaptureManifest,
    store: ObjectStore,
    requests: usize,
    total_bytes: usize,
    row_count: usize,
    stopped: bool,
    cursor_commitments: bool,
}

/// Capture explicitly selected Notion data sources with read operations only.
/// Network and visibility gaps produce a sealed partial capture with receipts.
pub fn capture_notion(
    request: NotionCaptureRequest,
    connection: &NotionConnection,
) -> Result<SealedCapture> {
    capture_notion_with_profile(
        request,
        connection,
        uncede_artifact::BehaviorProfile::LegacyV0,
    )
}

/// Explicit v1 capture retains cursor commitments for independent continuation checking.
pub fn capture_notion_with_profile(
    request: NotionCaptureRequest,
    connection: &NotionConnection,
    profile: uncede_artifact::BehaviorProfile,
) -> Result<SealedCapture> {
    request.bounds.validate()?;
    ensure!(
        !request.output.join("capture.ref").exists(),
        "capture output already has an immutable root; use another directory"
    );
    let scope = normalize_scope(request.scope, request.bounds.max_data_sources)?;
    ensure!(
        !scope.instance.contains(&connection.token),
        "source alias must not contain runtime credentials"
    );
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(connection.base.scheme() == "https")
        .connect_timeout(request.bounds.request_timeout)
        .user_agent("uncede/0.1 capture")
        .build()
        .map_err(|_| anyhow!("could not initialize Notion HTTP client"))?;
    let began = now_ms();
    let origin = if connection.base.as_str() == "https://api.notion.com/" {
        EvidenceOrigin::Native
    } else {
        #[cfg(not(test))]
        anyhow::bail!("capture requires the fixed native Notion API origin");
        #[cfg(test)]
        {
            EvidenceOrigin::Synthetic
        }
    };
    let mut collector = Collector {
        connection, client, bounds: request.bounds, started: Instant::now(),
        manifest: CaptureManifest {
            format_version: FORMAT_VERSION, origin,
            api_version: NOTION_API_VERSION.into(), scope,
            interval: ObservationInterval { started_ms: began, finished_ms: began },
            observations: vec![], limits: vec![],
            assumptions: vec![
                "Source quiescence is assumed; repeated reads detect some drift but do not prove an atomic snapshot".into(),
                "Scope includes active pages only; trash, archived pages, page bodies, source sharing, and unselected dependencies are not observed".into(),
                "Schema and page read success establish observed access only, not global permission or feature completeness".into(),
                "The runtime token principal is not independently introspected; source instance is a caller-supplied alias".into(),
                "API 2026-12-01 compatibility remains unverified until a controlled native fixture is independently checked".into(),
                "Response JSON is re-encoded with named sensitive-metadata redactions; original native byte equality is not claimed".into(),
            ],
            parent: None,
        },
        store: ObjectStore::new(&request.output), requests: 0, total_bytes: 0, row_count: 0, stopped: false,
        cursor_commitments: !profile.is_legacy(),
    };
    if collector.cursor_commitments {
        collector
            .manifest
            .assumptions
            .push(crate::CURSOR_COMMITMENTS.into());
    }
    let sources = collector.manifest.scope.data_sources.clone();
    let mut schemas = BTreeMap::<String, Value>::new();
    for source in &sources {
        if collector.stopped {
            break;
        }
        let operation = Operation::get(format!("/v1/data_sources/{source}"));
        let result = collector.fetch(
            ObservationKind::Schema {
                data_source: source.clone(),
                phase: "before".into(),
            },
            operation,
            None,
        )?;
        if let Some(result) = result.filter(|reply| reply.status == 200)
            && let Some(schema) = result.value
        {
            if schema
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| uuid_id(id).ok())
                .as_ref()
                != Some(source)
            {
                collector.limit(
                    "schema_identity_mismatch",
                    "Schema response did not identify the selected data source",
                    vec![collector.receipt_id(result.receipt)],
                );
            } else if schema
                .get("properties")
                .and_then(Value::as_object)
                .is_none()
            {
                collector.limit(
                    "schema_properties_unobserved",
                    "Schema response did not contain a property inventory",
                    vec![collector.receipt_id(result.receipt)],
                );
            } else {
                schemas.insert(source.clone(), schema);
            }
        }
    }
    let mut observed_pages = BTreeMap::<String, (String, Value)>::new();
    for source in &sources {
        if collector.stopped {
            break;
        }
        if let Some(schema) = schemas.get(source) {
            collector.collect_rows(source, schema, &mut observed_pages)?;
        }
    }
    for source in &sources {
        if collector.stopped {
            break;
        }
        collector.fetch(
            ObservationKind::Schema {
                data_source: source.clone(),
                phase: "after".into(),
            },
            Operation::get(format!("/v1/data_sources/{source}")),
            None,
        )?;
    }
    for (page, (source, before_marker)) in observed_pages {
        if collector.stopped {
            break;
        }
        let mut operation = Operation::get(format!("/v1/pages/{page}"));
        operation
            .query
            .insert("filter_properties".into(), vec!["title".into()]);
        if let Some(result) = collector.fetch(
            ObservationKind::Access {
                data_source: source.clone(),
            },
            operation,
            None,
        )? && result.status == 200
        {
            let identity = result
                .value
                .as_ref()
                .and_then(|body| body.get("id"))
                .and_then(Value::as_str)
                .and_then(|id| uuid_id(id).ok());
            let parent = result
                .value
                .as_ref()
                .and_then(|body| body.pointer("/parent/data_source_id"))
                .and_then(Value::as_str)
                .and_then(|id| uuid_id(id).ok());
            if identity.as_ref() != Some(&page) || parent.as_ref() != Some(&source) {
                collector.limit(
                    "access_identity_mismatch",
                    "A page access recheck did not identify the admitted selected page",
                    vec![collector.receipt_id(result.receipt)],
                );
                continue;
            }
            let after = result
                .value
                .as_ref()
                .and_then(|body| body.get("last_edited_time"))
                .cloned()
                .unwrap_or(Value::Null);
            if before_marker.is_null() || after.is_null() {
                collector.limit(
                    "row_marker_unobserved",
                    "A row drift marker was unavailable; quiescence remains an assumption",
                    vec![collector.receipt_id(result.receipt)],
                );
            } else if before_marker != after {
                collector.limit(
                    "row_drift",
                    "A selected row changed during capture",
                    vec![collector.receipt_id(result.receipt)],
                );
            }
        }
    }
    crate::fixture::derive_limits(&mut collector.manifest, &collector.store)?;
    let ended = now_ms();
    let first = collector
        .manifest
        .observations
        .iter()
        .map(|receipt| receipt.observed_ms)
        .min()
        .unwrap_or(began);
    let last = collector
        .manifest
        .observations
        .iter()
        .map(|receipt| receipt.observed_ms)
        .max()
        .unwrap_or(ended);
    if first < began || ended < last {
        collector.limit(
            "clock_regressed",
            "Wall-clock timestamps changed order; elapsed budgets used a monotonic clock",
            vec![],
        );
    }
    collector.manifest.interval.started_ms = began.min(first);
    collector.manifest.interval.finished_ms = ended.max(last);
    seal(&request.output, collector.manifest)
}

impl Collector<'_> {
    fn limit(&mut self, code: &str, detail: &str, observations: Vec<String>) {
        self.manifest.limits.push(CaptureLimit {
            code: code.into(),
            detail: detail.into(),
            observations,
        });
    }

    fn receipt_id(&self, index: usize) -> String {
        self.manifest.observations[index].id.clone()
    }

    fn budget(&mut self) -> bool {
        if self.stopped {
            return false;
        }
        let reason = if self.requests >= self.bounds.max_requests {
            Some((
                "request_budget",
                "Capture reached its bounded request count",
            ))
        } else if self.started.elapsed() >= self.bounds.max_elapsed {
            Some(("elapsed_budget", "Capture reached its elapsed-time budget"))
        } else if self.total_bytes >= self.bounds.max_total_response_bytes {
            Some((
                "byte_budget",
                "Capture reached its total response-byte budget",
            ))
        } else {
            None
        };
        if let Some((code, detail)) = reason {
            self.limit(code, detail, vec![]);
            self.stopped = true;
        }
        !self.stopped
    }

    fn fetch(
        &mut self,
        kind: ObservationKind,
        operation: Operation,
        enumeration: Option<(String, u32)>,
    ) -> Result<Option<NativeResponse>> {
        validate_read_path(operation.method, &operation.path, &self.manifest.scope)?;
        if operation.path.contains(&self.connection.token)
            || operation.query.iter().any(|(key, values)| {
                key != "start_cursor"
                    && values
                        .iter()
                        .any(|value| value.contains(&self.connection.token))
            })
        {
            self.limit(
                "sensitive_request_identity",
                "A source identity overlaps runtime credentials and cannot be retained safely",
                vec![],
            );
            return Ok(None);
        }
        let url = operation_url(&self.connection.base, &operation)?;
        for attempt in 0..self.bounds.max_attempts {
            if !self.budget() {
                return Ok(None);
            }
            self.requests += 1;
            let remaining = self
                .bounds
                .max_elapsed
                .saturating_sub(self.started.elapsed());
            let mut builder = self
                .client
                .request(
                    reqwest::Method::from_bytes(operation.method.as_bytes())?,
                    url.clone(),
                )
                .bearer_auth(&self.connection.token)
                .header("Notion-Version", NOTION_API_VERSION)
                .timeout(self.bounds.request_timeout.min(remaining));
            if let Some(body) = &operation.body {
                builder = builder.json(body);
            }
            let mut transformations = vec![
                "Retained JSON was re-encoded; original native byte equality is not claimed".into(),
            ];
            let mut response_headers = BTreeMap::new();
            let mut runtime_retry_after = None;
            let (status, original) = match builder.send() {
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    // Retained metadata must not control the actual retry delay.
                    runtime_retry_after = response
                        .headers()
                        .get("retry-after")
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| value.parse::<u64>().ok());
                    for (key, value) in response.headers() {
                        if safe_response_header(key.as_str())
                            && let Ok(value) = value.to_str()
                        {
                            response_headers.insert(
                                key.as_str().to_ascii_lowercase(),
                                value.replace(&self.connection.token, REDACTED),
                            );
                        }
                    }
                    let allowed = self.bounds.max_response_bytes.min(
                        self.bounds
                            .max_total_response_bytes
                            .saturating_sub(self.total_bytes),
                    );
                    let mut bytes = Vec::new();
                    let read = Read::by_ref(&mut response)
                        .take(allowed as u64 + 1)
                        .read_to_end(&mut bytes);
                    self.total_bytes = self.total_bytes.saturating_add(bytes.len());
                    if bytes.len() > allowed {
                        self.limit(
                            "response_byte_limit",
                            "Response body exceeded a configured byte limit and was not retained",
                            vec![],
                        );
                        transformations.push(
                            "Oversized native body omitted; only a local error record is retained"
                                .into(),
                        );
                        (status, None)
                    } else if read.is_err() {
                        self.limit(
                            "response_body_read_failed",
                            "A native response body could not be read completely",
                            vec![],
                        );
                        transformations.push(
                            "Incomplete native body omitted; only a local error record is retained"
                                .into(),
                        );
                        (status, None)
                    } else {
                        match serde_json::from_slice::<Value>(&bytes) {
                            Ok(value) => (status, Some(value)),
                            Err(_) => {
                                self.limit(
                                    "response_not_json",
                                    "A native body was not valid JSON and was not retained",
                                    vec![],
                                );
                                transformations.push("Unparseable native body omitted to avoid persisting unredacted transport data".into());
                                (status, None)
                            }
                        }
                    }
                }
                Err(_) => {
                    transformations.push("No HTTP response was received; status 599 is a local transport-failure sentinel".into());
                    (599, None)
                }
            };
            let mut retained = original
                .clone()
                .unwrap_or_else(|| json!({"uncede_capture_error":"native_response_unavailable"}));
            redact(
                &mut retained,
                Some(&self.connection.token),
                &mut transformations,
            );
            let mut cursors = Vec::new();
            cursors.extend(
                operation
                    .body
                    .as_ref()
                    .and_then(|body| body.get("start_cursor"))
                    .and_then(Value::as_str),
            );
            cursors.extend(
                operation
                    .query
                    .get("start_cursor")
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            );
            cursors.extend(
                original
                    .as_ref()
                    .and_then(|body| body.get("next_cursor"))
                    .and_then(Value::as_str),
            );
            for cursor in cursors.into_iter().filter(|cursor| !cursor.is_empty()) {
                if retained.get("object").and_then(Value::as_str) == Some("error")
                    && let Some(Value::String(message)) = retained.get_mut("message")
                    && message.contains(cursor)
                {
                    *message = message.replace(cursor, REDACTED);
                    transformations
                        .push("Redacted continuation metadata from an error message".into());
                }
                for value in response_headers.values_mut() {
                    if self.cursor_commitments && value.contains(cursor) {
                        *value = value.replace(cursor, REDACTED);
                        transformations
                            .push("Redacted continuation metadata from a response header".into());
                    } else if value == cursor {
                        *value = REDACTED.into();
                    }
                }
            }
            if self.cursor_commitments
                && enumeration.is_some()
                && let Some(cursor) = original
                    .as_ref()
                    .and_then(|body| body.get("next_cursor"))
                    .and_then(Value::as_str)
            {
                retained["next_cursor"] = json!(format!(
                    "sha256:{}",
                    uncede_artifact::Digest::of(cursor.as_bytes())
                ));
            }
            let body_digest = self.store.put_json(&retained)?;
            let mut request_body = operation.body.clone();
            if let Some(body) = &mut request_body {
                redact(body, Some(&self.connection.token), &mut transformations);
            }
            let mut query = operation.query.clone();
            for (key, values) in &mut query {
                if crate::sensitive_key(key) {
                    values.fill(REDACTED.into());
                    transformations.push("Redacted request continuation metadata".into());
                }
            }
            if self.cursor_commitments && enumeration.is_some() {
                if let Some(cursor) = operation
                    .body
                    .as_ref()
                    .and_then(|body| body.get("start_cursor"))
                    .and_then(Value::as_str)
                {
                    request_body
                        .as_mut()
                        .expect("original request body present")["start_cursor"] = json!(format!(
                        "sha256:{}",
                        uncede_artifact::Digest::of(cursor.as_bytes())
                    ));
                }
                if let Some(cursors) = operation.query.get("start_cursor") {
                    query.insert(
                        "start_cursor".into(),
                        cursors
                            .iter()
                            .map(|cursor| {
                                format!("sha256:{}", uncede_artifact::Digest::of(cursor.as_bytes()))
                            })
                            .collect(),
                    );
                }
                transformations.push(crate::CURSOR_TRANSFORMATION.into());
            }
            let receipt = self.manifest.observations.len();
            self.manifest.observations.push(ObservationReceipt {
                id: format!("observation-{receipt:06}"),
                kind: kind.clone(),
                observed_ms: now_ms(),
                request: RequestReceipt {
                    method: operation.method.into(),
                    path: operation.path.clone(),
                    headers: BTreeMap::from([("Notion-Version".into(), NOTION_API_VERSION.into())]),
                    query,
                    body: request_body,
                },
                response: ResponseReceipt {
                    status,
                    headers: response_headers.clone(),
                    body: body_digest,
                },
                enumeration: enumeration
                    .as_ref()
                    .map(|(series, ordinal)| EnumerationReceipt {
                        series: series.clone(),
                        ordinal: *ordinal,
                        has_more: original
                            .as_ref()
                            .and_then(|value| value.get("has_more"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        next_receipt: None,
                    }),
                transformations,
            });
            let blocked = original
                .as_ref()
                .and_then(|value| value.pointer("/additional_data/rate_limit_reason"))
                .and_then(Value::as_str)
                == Some("public_api_request_blocked");
            let retryable = !blocked && matches!(status, 429 | 500 | 502 | 503 | 504 | 529 | 599);
            if retryable && attempt + 1 < self.bounds.max_attempts {
                let seconds = if self.cursor_commitments {
                    runtime_retry_after
                } else {
                    response_headers
                        .get("retry-after")
                        .and_then(|value| value.parse::<u64>().ok())
                }
                .or_else(|| {
                    original
                        .as_ref()
                        .and_then(|value| value.pointer("/additional_data/retry_after"))
                        .and_then(Value::as_str)
                        .and_then(|value| value.parse().ok())
                })
                .unwrap_or(1_u64 << attempt.min(8));
                let delay = Duration::from_secs(seconds)
                    .saturating_add(Duration::from_millis(now_ms() % 251));
                if delay
                    >= self
                        .bounds
                        .max_elapsed
                        .saturating_sub(self.started.elapsed())
                {
                    self.limit(
                        "retry_elapsed_budget",
                        "The server retry delay exceeds the remaining capture budget",
                        vec![self.receipt_id(receipt)],
                    );
                    self.stopped = true;
                    return Ok(Some(NativeResponse {
                        receipt,
                        status,
                        value: original,
                    }));
                }
                std::thread::sleep(delay);
                continue;
            }
            if (300..400).contains(&status) {
                self.limit(
                    "redirect_rejected",
                    "Source redirect was not followed",
                    vec![self.receipt_id(receipt)],
                );
            }
            return Ok(Some(NativeResponse {
                receipt,
                status,
                value: original,
            }));
        }
        Ok(None)
    }

    fn collect_rows(
        &mut self,
        source: &str,
        schema: &Value,
        observed_pages: &mut BTreeMap<String, (String, Value)>,
    ) -> Result<()> {
        let properties = schema["properties"]
            .as_object()
            .expect("validated schema object");
        if properties.len() > self.bounds.max_properties_per_data_source {
            self.limit(
                "property_budget",
                "Selected schema exceeds the property budget; no row query was attempted",
                vec![],
            );
            return Ok(());
        }
        let mut property_ids = Vec::new();
        let mut paginated = Vec::new();
        for property in properties.values() {
            let Some(id) = property
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| valid_property_id(id))
            else {
                self.limit(
                    "property_identity_invalid",
                    "Schema contains a missing or unsafe property identity",
                    vec![],
                );
                return Ok(());
            };
            property_ids.push(id.to_owned());
            if matches!(
                property.get("type").and_then(Value::as_str),
                Some("title" | "rich_text" | "relation" | "people")
            ) {
                paginated.push(id.to_owned());
            }
        }
        let mut cursor: Option<String> = None;
        let mut seen_cursors = BTreeSet::new();
        let mut previous: Option<usize> = None;
        for ordinal in 0..self.bounds.max_pages_per_enumeration {
            if self.row_count >= self.bounds.max_rows {
                self.limit(
                    "row_budget",
                    "Capture reached the configured row budget before complete enumeration",
                    vec![],
                );
                return Ok(());
            }
            let page_size = 100.min(self.bounds.max_rows - self.row_count);
            let mut body =
                json!({"page_size":page_size,"result_type":"page","archive_status":"active"});
            if let Some(cursor) = &cursor {
                body["start_cursor"] = Value::String(cursor.clone());
            }
            let operation = Operation {
                method: "POST",
                path: format!("/v1/data_sources/{source}/query"),
                query: BTreeMap::from([("filter_properties".into(), property_ids.clone())]),
                body: Some(body),
            };
            let Some(result) = self.fetch(
                ObservationKind::Rows {
                    data_source: source.into(),
                },
                operation,
                Some((format!("rows:{source}"), ordinal)),
            )?
            else {
                return Ok(());
            };
            if let Some(previous) = previous {
                let next = self.receipt_id(result.receipt);
                self.manifest.observations[previous]
                    .enumeration
                    .as_mut()
                    .expect("row enumeration")
                    .next_receipt = Some(next);
            }
            if result.status != 200 {
                return Ok(());
            }
            let Some(value) = result.value else {
                return Ok(());
            };
            let Some(rows) = value.get("results").and_then(Value::as_array) else {
                self.limit(
                    "row_list_unobserved",
                    "Successful query did not contain a row list",
                    vec![self.receipt_id(result.receipt)],
                );
                return Ok(());
            };
            if rows.len() > page_size {
                self.limit(
                    "row_budget_response",
                    "Native response exceeded the requested bounded page size",
                    vec![self.receipt_id(result.receipt)],
                );
                return Ok(());
            }
            self.row_count += rows.len();
            for row in rows {
                let id = row
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|id| uuid_id(id).ok());
                let parent = row
                    .pointer("/parent/data_source_id")
                    .and_then(Value::as_str)
                    .and_then(|id| uuid_id(id).ok());
                let Some(id) = id.filter(|_| {
                    parent.as_deref() == Some(source)
                        && row.get("object").and_then(Value::as_str) == Some("page")
                }) else {
                    self.limit(
                        "row_identity_or_scope",
                        "A returned row lacked a valid identity in the selected data source",
                        vec![self.receipt_id(result.receipt)],
                    );
                    continue;
                };
                let marker = row.get("last_edited_time").cloned().unwrap_or(Value::Null);
                if observed_pages.contains_key(&id) {
                    self.limit("duplicate_row_observation", "Enumeration returned an already observed page; consistency is unestablished", vec![self.receipt_id(result.receipt)]);
                    continue;
                }
                observed_pages.insert(id.clone(), (source.into(), marker));
                for property in &paginated {
                    if !self.budget() {
                        return Ok(());
                    }
                    self.collect_property(source, &id, property)?;
                }
            }
            if value
                .pointer("/request_status/type")
                .and_then(Value::as_str)
                == Some("incomplete")
            {
                return Ok(());
            }
            if value.get("request_status").is_some()
                && value
                    .pointer("/request_status/type")
                    .and_then(Value::as_str)
                    != Some("complete")
            {
                return Ok(());
            }
            if value.get("has_more").and_then(Value::as_bool) != Some(true) {
                if value.get("has_more").and_then(Value::as_bool).is_none() {
                    self.limit(
                        "pagination_status_unobserved",
                        "Query did not declare pagination completion",
                        vec![self.receipt_id(result.receipt)],
                    );
                }
                return Ok(());
            }
            let Some(next) = value
                .get("next_cursor")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            else {
                self.limit(
                    "pagination_cursor_unobserved",
                    "Query indicates more rows without a usable continuation",
                    vec![self.receipt_id(result.receipt)],
                );
                return Ok(());
            };
            if !seen_cursors.insert(next.to_owned()) {
                self.limit(
                    "pagination_cycle",
                    "Query repeated an opaque continuation",
                    vec![self.receipt_id(result.receipt)],
                );
                return Ok(());
            }
            cursor = Some(next.to_owned());
            previous = Some(result.receipt);
        }
        self.limit(
            "page_budget",
            "Query reached the configured pagination budget",
            vec![],
        );
        Ok(())
    }

    fn collect_property(&mut self, source: &str, page: &str, property: &str) -> Result<()> {
        let path = format!("/v1/pages/{page}/properties/{property}");
        let mut cursor: Option<String> = None;
        let mut seen = BTreeSet::new();
        let mut previous: Option<usize> = None;
        for ordinal in 0..self.bounds.max_pages_per_enumeration {
            let mut operation = Operation::get(path.clone());
            operation.query.insert(
                "page_size".into(),
                vec![self.bounds.property_page_size.to_string()],
            );
            if let Some(cursor) = &cursor {
                operation
                    .query
                    .insert("start_cursor".into(), vec![cursor.clone()]);
            }
            let Some(result) = self.fetch(
                ObservationKind::Property {
                    data_source: source.into(),
                    page: page.into(),
                    property: property.into(),
                },
                operation,
                Some((format!("property:{source}:{page}:{property}"), ordinal)),
            )?
            else {
                return Ok(());
            };
            if let Some(previous) = previous {
                let next = self.receipt_id(result.receipt);
                self.manifest.observations[previous]
                    .enumeration
                    .as_mut()
                    .expect("property enumeration")
                    .next_receipt = Some(next);
            }
            if result.status != 200 {
                return Ok(());
            }
            let Some(value) = result.value else {
                return Ok(());
            };
            if let Some(next_url) = value
                .pointer("/property_item/next_url")
                .or_else(|| value.get("next_url"))
                .and_then(Value::as_str)
                && !(if self.cursor_commitments {
                    trusted_v1_followup(&self.connection.base, &path, next_url)
                } else {
                    trusted_followup(&self.connection.base, &path, next_url)
                })
            {
                self.limit("untrusted_followup_url", "Property response supplied an untrusted follow-up URL; it was not followed or retained", vec![self.receipt_id(result.receipt)]);
                return Ok(());
            }
            if value.get("has_more").and_then(Value::as_bool) != Some(true) {
                if value.get("object").and_then(Value::as_str) == Some("list")
                    && value.get("has_more").and_then(Value::as_bool).is_none()
                {
                    self.limit(
                        "property_pagination_unobserved",
                        "Property list did not declare pagination completion",
                        vec![self.receipt_id(result.receipt)],
                    );
                }
                return Ok(());
            }
            let Some(next) = value
                .get("next_cursor")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            else {
                self.limit(
                    "property_cursor_unobserved",
                    "Property list indicates more values without a usable continuation",
                    vec![self.receipt_id(result.receipt)],
                );
                return Ok(());
            };
            if !seen.insert(next.to_owned()) {
                self.limit(
                    "property_pagination_cycle",
                    "Property list repeated an opaque continuation",
                    vec![self.receipt_id(result.receipt)],
                );
                return Ok(());
            }
            cursor = Some(next.to_owned());
            previous = Some(result.receipt);
        }
        self.limit(
            "property_page_budget",
            "Property read reached the configured pagination budget",
            vec![],
        );
        Ok(())
    }
}

fn operation_url(base: &Url, operation: &Operation) -> Result<Url> {
    let mut url = base
        .join(&operation.path)
        .map_err(|_| anyhow!("invalid admitted request path"))?;
    ensure!(
        url.origin() == base.origin()
            && url.path() == operation.path
            && url.query().is_none()
            && url.fragment().is_none(),
        "request escaped the admitted source origin or path"
    );
    let mut encoded = Vec::new();
    for (key, values) in &operation.query {
        ensure!(
            matches!(
                key.as_str(),
                "filter_properties" | "page_size" | "start_cursor"
            ),
            "unapproved source query parameter"
        );
        for value in values {
            let encoded_value = if key == "filter_properties" {
                ensure!(
                    valid_property_id(value),
                    "unsafe property projection identity"
                );
                value.clone()
            } else {
                url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
            };
            encoded.push(format!("{key}={encoded_value}"));
        }
    }
    if !encoded.is_empty() {
        url.set_query(Some(&encoded.join("&")));
    }
    Ok(url)
}

fn trusted_followup(base: &Url, expected_path: &str, value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    url.origin() == base.origin()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == expected_path
        && url.fragment().is_none()
        && url
            .query_pairs()
            .all(|(key, _)| matches!(key.as_ref(), "start_cursor" | "page_size"))
}

fn trusted_v1_followup(base: &Url, expected_path: &str, value: &str) -> bool {
    if trusted_followup(base, expected_path, value) {
        return true;
    }
    let segments: Vec<_> = expected_path.split('/').collect();
    let ["", "v1", "pages", page, "properties", property] = segments.as_slice() else {
        return false;
    };
    let Ok(page_id) = uuid::Uuid::parse_str(page) else {
        return false;
    };
    if page_id.hyphenated().to_string() != *page || !valid_property_id(property) {
        return false;
    }
    // Notion spells this same page UUID without hyphens in property next_url.
    // Only inspect that metadata. Actual reads keep the admitted canonical path.
    let compact_path = format!("/v1/pages/{}/properties/{property}", page_id.simple());
    trusted_followup(base, &compact_path, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    const SOURCE: &str = "10000000-0000-4000-8000-000000000001";
    const FIRST: &str = "30000000-0000-4000-8000-000000000001";
    const SECOND: &str = "30000000-0000-4000-8000-000000000002";
    const EDITED: &str = "2026-12-06T10:00:00.000Z";

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("uncede-http-capture-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Server {
        base: Url,
        stop: Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<Vec<(String, Value)>>>,
    }

    impl Server {
        fn new(responses: Vec<(u16, Value)>) -> Self {
            Self::with_headers(
                responses
                    .into_iter()
                    .map(|(status, body)| (status, body, String::new()))
                    .collect(),
            )
        }

        fn with_headers(responses: Vec<(u16, Value, String)>) -> Self {
            Self::with_headers_from(|_| responses)
        }

        fn with_headers_from(responses: impl FnOnce(&Url) -> Vec<(u16, Value, String)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
            let responses = responses(&base);
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let handle = std::thread::spawn(move || {
                let mut observed = vec![];
                for (status, value, extra_headers) in responses {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                if stopped.load(Ordering::Relaxed) || Instant::now() >= deadline {
                                    return observed;
                                }
                                std::thread::sleep(Duration::from_millis(1));
                            }
                            Err(_) => return observed,
                        }
                    };
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut request = Vec::new();
                    let header_end = loop {
                        let mut byte = [0_u8; 1];
                        if stream.read_exact(&mut byte).is_err() {
                            return observed;
                        }
                        request.push(byte[0]);
                        if request.ends_with(b"\r\n\r\n") {
                            break request.len();
                        }
                        if request.len() > 64 * 1024 {
                            return observed;
                        }
                    };
                    let headers = String::from_utf8_lossy(&request);
                    let target = headers
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap()
                        .to_owned();
                    let length: usize = headers
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, value)| value.trim().parse().ok())
                        .unwrap_or(0);
                    if length > 1024 * 1024 {
                        return observed;
                    }
                    request.resize(header_end + length, 0);
                    if stream.read_exact(&mut request[header_end..]).is_err() {
                        return observed;
                    }
                    let body = if length == 0 {
                        Value::Null
                    } else {
                        serde_json::from_slice(&request[header_end..]).unwrap()
                    };
                    observed.push((target, body));
                    let response = serde_json::to_vec(&value).unwrap();
                    write!(stream, "HTTP/1.1 {status} Test\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).unwrap();
                    stream.write_all(&response).unwrap();
                }
                observed
            });
            Self {
                base,
                stop,
                handle: Some(handle),
            }
        }

        fn finish(&mut self) -> Vec<(String, Value)> {
            self.stop.store(true, Ordering::Relaxed);
            self.handle.take().unwrap().join().unwrap()
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn schema() -> Value {
        json!({"object":"data_source", "id":SOURCE, "properties":{
            "Name":{"id":"title","name":"Name","type":"title","title":{}},
            "Estimate":{"id":"estM","name":"Estimate","type":"number","number":{"format":"number"}}
        }})
    }

    fn row(id: &str) -> Value {
        json!({"object":"page", "id":id,"parent":{"type":"data_source_id","data_source_id":SOURCE},"last_edited_time":EDITED,"properties":{
            "Name":{"id":"title","type":"title","title":[{"type":"text","text":{"content":"Acme"},"plain_text":"Acme"}]},
            "Estimate":{"id":"estM","type":"number","number":3}
        },"vendor_extension":{"kept":true}})
    }

    fn rows(items: Vec<Value>, cursor: Option<&str>) -> Value {
        json!({"object":"list","results":items,"next_cursor":cursor,"has_more":cursor.is_some(),"request_status":{"type":"complete"}})
    }

    fn title() -> Value {
        json!({"object":"list","results":[{"object":"property_item","id":"title","type":"title","title":{"type":"text","text":{"content":"Acme"},"plain_text":"Acme"}}],"next_cursor":null,"has_more":false,"property_item":{"next_url":null}})
    }

    fn request(output: &Temp) -> NotionCaptureRequest {
        NotionCaptureRequest {
            scope: uncede_artifact::SourceScope {
                instance: "synthetic-local-http-fixture".into(),
                data_sources: vec![SOURCE.into()],
            },
            output: output.0.clone(),
            bounds: CaptureBounds {
                max_elapsed: Duration::from_secs(10),
                request_timeout: Duration::from_secs(2),
                ..CaptureBounds::default()
            },
        }
    }

    fn connection(server: &Server) -> NotionConnection {
        NotionConnection {
            token: "local-http-test-credential".into(),
            base: server.base.clone(),
        }
    }

    #[test]
    fn http_capture_requests_properties_and_rechecks_known_page_markers() {
        let mut server = Server::new(vec![
            (200, schema()),
            (200, rows(vec![row(FIRST)], None)),
            (200, title()),
            (200, schema()),
            (200, row(FIRST)),
        ]);
        let output = Temp::new();
        let capture = capture_notion(request(&output), &connection(&server)).unwrap();
        let requests = server.finish();
        assert_eq!(requests.len(), 5);
        assert!(requests[1].0.contains("filter_properties=title"));
        assert!(requests[1].0.contains("filter_properties=estM"));
        assert_eq!(requests[1].1["archive_status"], "active");
        assert!(capture.manifest.limits.is_empty());
        assert_eq!(capture.manifest.observations.len(), 5);
        assert!(matches!(
            capture.manifest.observations[4].kind,
            ObservationKind::Access { .. }
        ));
        for receipt in &capture.manifest.observations {
            assert!(
                !String::from_utf8(capture.store.read(&receipt.response.body).unwrap())
                    .unwrap()
                    .contains("local-http-test-credential")
            );
        }
    }

    #[test]
    fn http_pagination_redacts_cursor_metadata_without_destroying_equal_record_ids() {
        let mut server = Server::new(vec![
            (200, schema()),
            (200, rows(vec![row(FIRST)], Some(FIRST))),
            (200, title()),
            (200, rows(vec![row(SECOND)], None)),
            (200, title()),
            (200, schema()),
            (200, row(FIRST)),
            (200, row(SECOND)),
        ]);
        let output = Temp::new();
        let capture = capture_notion(request(&output), &connection(&server)).unwrap();
        let requests = server.finish();
        assert_eq!(requests.len(), 8);
        assert_eq!(requests[3].1["start_cursor"], FIRST);
        let first = &capture.manifest.observations[1];
        let retained: Value = capture.store.read_json(&first.response.body).unwrap();
        assert_eq!(retained["next_cursor"], REDACTED);
        assert_eq!(retained["results"][0]["id"], FIRST);
        assert_eq!(
            first.enumeration.as_ref().unwrap().next_receipt.as_deref(),
            Some(capture.manifest.observations[3].id.as_str())
        );
        assert_eq!(
            capture.manifest.observations[3]
                .request
                .body
                .as_ref()
                .unwrap()["start_cursor"],
            REDACTED
        );
        assert!(capture.manifest.limits.is_empty());
    }

    #[test]
    fn v1_capture_commits_row_body_and_property_query_cursors_without_changing_equal_ids() {
        let mut first_title = title();
        first_title["has_more"] = json!(true);
        first_title["next_cursor"] = json!(SECOND);
        let mut server = Server::new(vec![
            (200, schema()),
            (200, rows(vec![row(FIRST)], Some(FIRST))),
            (200, first_title),
            (200, title()),
            (200, rows(vec![row(SECOND)], None)),
            (200, title()),
            (200, schema()),
            (200, row(FIRST)),
            (200, row(SECOND)),
        ]);
        let output = Temp::new();
        let capture = capture_notion_with_profile(
            request(&output),
            &connection(&server),
            uncede_artifact::BehaviorProfile::RefListV1,
        )
        .unwrap();
        let requests = server.finish();
        assert_eq!(requests.len(), 9);
        assert_eq!(requests[4].1["start_cursor"], FIRST);
        assert!(requests[3].0.contains(&format!("start_cursor={SECOND}")));
        let row_hash = format!("sha256:{}", uncede_artifact::Digest::of(FIRST.as_bytes()));
        let property_hash = format!("sha256:{}", uncede_artifact::Digest::of(SECOND.as_bytes()));
        let observations = &capture.manifest.observations;
        let body: Value = capture
            .store
            .read_json(&observations[1].response.body)
            .unwrap();
        assert_eq!(body["next_cursor"], row_hash);
        assert_eq!(body["results"][0]["id"], FIRST);
        assert_eq!(
            observations[4].request.body.as_ref().unwrap()["start_cursor"],
            row_hash
        );
        let body: Value = capture
            .store
            .read_json(&observations[2].response.body)
            .unwrap();
        assert_eq!(body["next_cursor"], property_hash);
        assert_eq!(
            observations[3].request.query["start_cursor"],
            vec![property_hash]
        );
        for receipt in observations.iter().filter(|r| r.enumeration.is_some()) {
            assert!(
                receipt
                    .transformations
                    .iter()
                    .any(|t| t.contains("sha256 commitments"))
            );
        }
        assert!(capture.manifest.limits.is_empty());
        crate::open_capture(&output.0).unwrap();
    }

    #[test]
    fn v1_capture_redacts_embedded_cursor_headers_and_preserves_legacy_bytes_and_equal_ids() {
        use uncede_artifact::BehaviorProfile;
        for profile in [BehaviorProfile::LegacyV0, BehaviorProfile::RefListV1] {
            let header = |cursor| format!("x-request-id: continuation={cursor}; end\r\n");
            let mut first_title = title();
            first_title["has_more"] = json!(true);
            first_title["next_cursor"] = json!(SECOND);
            let mut server = Server::with_headers(vec![
                (200, schema(), String::new()),
                (200, rows(vec![row(FIRST)], Some(FIRST)), header(FIRST)),
                (200, first_title, header(SECOND)),
                (200, title(), header(SECOND)),
                (200, rows(vec![row(SECOND)], None), header(FIRST)),
                (200, title(), String::new()),
                (200, schema(), String::new()),
                (200, row(FIRST), String::new()),
                (200, row(SECOND), String::new()),
            ]);
            let output = Temp::new();
            let capture =
                capture_notion_with_profile(request(&output), &connection(&server), profile)
                    .unwrap();
            let requests = server.finish();
            assert_eq!(requests.len(), 9);
            assert_eq!(requests[4].1["start_cursor"], FIRST);
            assert!(requests[3].0.contains(&format!("start_cursor={SECOND}")));
            for (index, cursor) in [(1, FIRST), (2, SECOND), (3, SECOND), (4, FIRST)] {
                let receipt = &capture.manifest.observations[index];
                assert_eq!(
                    receipt.response.headers["x-request-id"],
                    format!(
                        "continuation={}; end",
                        if profile.is_legacy() {
                            cursor
                        } else {
                            REDACTED
                        }
                    )
                );
                assert_eq!(
                    receipt
                        .transformations
                        .iter()
                        .any(|t| t.contains("continuation metadata from a response header")),
                    !profile.is_legacy()
                );
            }
            let body: Value = capture
                .store
                .read_json(&capture.manifest.observations[1].response.body)
                .unwrap();
            assert_eq!(body["results"][0]["id"], FIRST);
            let body: Value = capture
                .store
                .read_json(&capture.manifest.observations[4].response.body)
                .unwrap();
            assert_eq!(body["results"][0]["id"], SECOND);
            if profile.is_legacy() {
                let mut expected = rows(vec![row(FIRST)], Some(FIRST));
                expected["next_cursor"] = json!(REDACTED);
                assert_eq!(
                    capture
                        .store
                        .read(&capture.manifest.observations[1].response.body)
                        .unwrap(),
                    serde_json::to_vec(&expected).unwrap()
                );
                assert_eq!(
                    capture.manifest.observations[4]
                        .request
                        .body
                        .as_ref()
                        .unwrap()["start_cursor"],
                    REDACTED
                );
                assert_eq!(
                    capture.manifest.observations[3].request.query["start_cursor"],
                    vec![REDACTED.to_string()]
                );
            }
            assert!(capture.manifest.limits.is_empty());
        }
    }

    #[test]
    fn v1_property_get_metadata_redaction_is_profile_scoped_and_preserves_equal_target_ids() {
        use crate::{
            source_journal::SourceJournal,
            write_transport::{ApiReceipt, WriteTransport},
        };
        use uncede_artifact::{BehaviorProfile, RecordRef};
        for profile in [BehaviorProfile::LegacyV0, BehaviorProfile::RefListV1] {
            for failed in [false, true] {
                let page = |id, more| json!({"object":"list","results":[{"object":"property_item","id":"relP","type":"relation","relation":{"id":id}}],"has_more":more,"next_cursor":if more {Some(FIRST)} else {None::<&str>}});
                let first = page(FIRST, true);
                let last = if failed {
                    json!({"object":"error","message":format!("Rejected continuation={FIRST}; end")})
                } else {
                    page(SECOND, false)
                };
                let header = format!("x-request-id: continuation={FIRST}; end\r\n");
                let mut server = Server::with_headers(vec![
                    (200, first.clone(), header.clone()),
                    (if failed { 400 } else { 200 }, last.clone(), header),
                ]);
                let output = Temp::new();
                let journal = SourceJournal::open(&output.0).unwrap();
                let store = ObjectStore::new(&output.0);
                let connection = connection(&server);
                let mut http = WriteTransport::new(
                    &connection,
                    request(&output).bounds,
                    store.clone(),
                    &EvidenceOrigin::Synthetic,
                )
                .unwrap();
                if !profile.is_legacy() {
                    http = http.with_profile(profile);
                }
                let result = crate::source_property::query(
                    &mut http,
                    &journal,
                    &RecordRef {
                        data_source: SOURCE.into(),
                        id: FIRST.into(),
                    },
                    "relP",
                    true,
                );
                if failed {
                    assert!(result.is_err());
                } else {
                    let reads = result.unwrap();
                    assert_eq!(reads.len(), 2);
                    assert_eq!(
                        crate::source_property::relation_payload(&store, &reads, "relP").unwrap(),
                        json!({"relation":[{"id":FIRST},{"id":SECOND}]})
                    );
                }
                let requests = server.finish();
                assert_eq!(requests.len(), 2);
                assert!(requests[1].0.contains(&format!("start_cursor={FIRST}")));
                let receipts: Vec<ApiReceipt> = journal
                    .receipts_since(0)
                    .unwrap()
                    .iter()
                    .map(|digest| store.read_json(digest).unwrap())
                    .collect();
                assert_eq!(receipts.len(), 2);
                for receipt in &receipts {
                    assert_eq!(receipt.request.method, "GET");
                    assert_eq!(
                        receipt.response.headers["x-request-id"],
                        format!(
                            "continuation={}; end",
                            if profile.is_legacy() { FIRST } else { REDACTED }
                        )
                    );
                    assert_eq!(
                        receipt
                            .transformations
                            .iter()
                            .any(|t| t.contains("continuation metadata from a response header")),
                        !profile.is_legacy()
                    );
                }
                let commitment =
                    format!("sha256:{}", uncede_artifact::Digest::of(FIRST.as_bytes()));
                assert_eq!(
                    receipts[1].request.query["start_cursor"],
                    vec![commitment.clone()]
                );
                let mut expected = first;
                expected["next_cursor"] = json!(commitment);
                assert_eq!(
                    store.read(&receipts[0].response.body).unwrap(),
                    serde_json::to_vec(&expected).unwrap()
                );
                let mut expected = last;
                if failed && !profile.is_legacy() {
                    expected["message"] = json!("Rejected continuation=[REDACTED]; end");
                }
                assert_eq!(
                    store.read(&receipts[1].response.body).unwrap(),
                    serde_json::to_vec(&expected).unwrap()
                );
            }
        }
    }

    #[test]
    fn http_capped_query_is_partial_even_with_terminal_pagination() {
        let mut capped = rows(vec![], None);
        capped["request_status"] =
            json!({"type":"incomplete","incomplete_reason":"query_result_limit_reached"});
        let mut server = Server::new(vec![(200, schema()), (200, capped), (200, schema())]);
        let output = Temp::new();
        let capture = capture_notion(request(&output), &connection(&server)).unwrap();
        assert_eq!(server.finish().len(), 3);
        assert!(
            capture
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "query_result_limit")
        );
    }

    #[test]
    fn http_property_followup_cannot_escape_the_selected_api_origin() {
        let hostile = json!({"object":"list","results":[],"next_cursor":"opaque-followup","has_more":true,"property_item":{"next_url":"https://evil.invalid/steal?start_cursor=opaque-followup"}});
        let mut server = Server::new(vec![
            (200, schema()),
            (200, rows(vec![row(FIRST)], None)),
            (200, hostile),
            (200, schema()),
            (200, row(FIRST)),
        ]);
        let output = Temp::new();
        let capture = capture_notion(request(&output), &connection(&server)).unwrap();
        assert_eq!(server.finish().len(), 5);
        assert!(
            capture
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "untrusted_followup_url")
        );
        for receipt in &capture.manifest.observations {
            let body =
                String::from_utf8(capture.store.read(&receipt.response.body).unwrap()).unwrap();
            assert!(!body.contains("evil.invalid"));
            assert!(!body.contains("opaque-followup"));
        }
    }

    #[test]
    fn v1_property_followup_accepts_the_same_compact_uuid_without_following_it() {
        use uncede_artifact::BehaviorProfile;
        for profile in [BehaviorProfile::LegacyV0, BehaviorProfile::RefListV1] {
            for fault in [
                "healthy",
                "wrong_page",
                "wrong_property",
                "wrong_origin",
                "userinfo",
                "fragment",
                "unknown_query",
            ] {
                let allowed = !profile.is_legacy() && fault == "healthy";
                let property = "D%5DHC";
                let cursor = "native-property-continuation";
                let targets: Vec<Value> = (1..=26)
                    .map(|n| json!({"id":format!("50000000-0000-4000-8000-{n:012}")}))
                    .collect();
                let mut schema = schema();
                schema["properties"]["People"] = json!({"id":property,"name":"People","type":"relation","relation":{"data_source_id":SOURCE}});
                let mut row = row(FIRST);
                row["properties"]["People"] = json!({"id":property,"type":"relation","relation":targets[..25],"has_more":true});
                let relation = |items: &[Value], next_url: Option<String>, more| json!({"object":"list","type":"property_item","results":items.iter().map(|target| json!({"object":"property_item","id":property,"type":"relation","relation":target})).collect::<Vec<_>>(),"has_more":more,"next_cursor":if more {Some(cursor)} else {None},"property_item":{"id":property,"type":"relation","relation":{},"next_url":next_url}});
                let mut server = Server::with_headers_from(|base| {
                    let page = if fault == "wrong_page" { SECOND } else { FIRST };
                    let page = uuid::Uuid::parse_str(page).unwrap().simple().to_string();
                    let selected_property = if fault == "wrong_property" {
                        "other"
                    } else {
                        property
                    };
                    let mut followup = base
                        .join(&format!("/v1/pages/{page}/properties/{selected_property}"))
                        .unwrap();
                    followup.set_query(Some(&format!("start_cursor={cursor}&page_size=25")));
                    match fault {
                        "wrong_origin" => followup.set_port(Some(1)).unwrap(),
                        "userinfo" => followup.set_username("unexpected").unwrap(),
                        "fragment" => followup.set_fragment(Some("unexpected")),
                        "unknown_query" => followup.set_query(Some(&format!(
                            "start_cursor={cursor}&page_size=25&unexpected=1"
                        ))),
                        _ => (),
                    }
                    let mut responses = vec![
                        (200, schema.clone(), String::new()),
                        (200, rows(vec![row.clone()], None), String::new()),
                        (200, title(), String::new()),
                        (
                            200,
                            relation(&targets[..25], Some(followup.to_string()), true),
                            String::new(),
                        ),
                    ];
                    if allowed {
                        responses.push((200, relation(&targets[25..], None, false), String::new()));
                    }
                    responses.extend([
                        (200, schema.clone(), String::new()),
                        (200, row.clone(), String::new()),
                    ]);
                    responses
                });
                let output = Temp::new();
                let mut input = request(&output);
                input.bounds.property_page_size = 25;
                let capture =
                    capture_notion_with_profile(input, &connection(&server), profile).unwrap();
                let requests = server.finish();
                assert_eq!(
                    requests.len(),
                    if allowed { 7 } else { 6 },
                    "{profile:?}/{fault}"
                );
                assert_eq!(
                    capture
                        .manifest
                        .limits
                        .iter()
                        .any(|limit| limit.code == "untrusted_followup_url"),
                    !allowed,
                    "{profile:?}/{fault}"
                );
                if allowed {
                    assert!(
                        capture.manifest.limits.is_empty(),
                        "{:?}",
                        capture.manifest.limits
                    );
                    // Follow the admitted canonical request path and native cursor,
                    // rather than requesting the service-provided next_url.
                    assert_eq!(
                        requests[4].0,
                        format!(
                            "/v1/pages/{FIRST}/properties/{property}?page_size=25&start_cursor={cursor}"
                        )
                    );
                    let first = &capture.manifest.observations[3];
                    let last = &capture.manifest.observations[4];
                    assert_eq!(
                        first.enumeration.as_ref().unwrap().next_receipt.as_deref(),
                        Some(last.id.as_str())
                    );
                    assert!(!last.enumeration.as_ref().unwrap().has_more);
                    assert_eq!(
                        capture
                            .store
                            .read_json::<Value>(&first.response.body)
                            .unwrap()["results"]
                            .as_array()
                            .unwrap()
                            .len(),
                        25
                    );
                    assert_eq!(
                        capture
                            .store
                            .read_json::<Value>(&last.response.body)
                            .unwrap()["results"]
                            .as_array()
                            .unwrap()
                            .len(),
                        1
                    );
                    assert_eq!(
                        last.request.query["start_cursor"],
                        vec![format!(
                            "sha256:{}",
                            uncede_artifact::Digest::of(cursor.as_bytes())
                        )]
                    );
                }
                for receipt in &capture.manifest.observations {
                    let raw = capture.store.read(&receipt.response.body).unwrap();
                    assert!(!String::from_utf8(raw).unwrap().contains(cursor));
                }
                crate::open_capture(&output.0).unwrap();
            }
        }
    }

    #[test]
    fn http_request_and_response_size_budgets_stop_collection() {
        let mut huge = schema();
        huge["oversized"] = Value::String("x".repeat(4096));
        let mut server = Server::new(vec![(200, huge)]);
        let output = Temp::new();
        let mut input = request(&output);
        input.bounds.max_requests = 1;
        input.bounds.max_response_bytes = 64;
        input.bounds.max_total_response_bytes = 128;
        let capture = capture_notion(input, &connection(&server)).unwrap();
        assert_eq!(server.finish().len(), 1);
        assert!(
            capture
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "response_byte_limit")
        );
        assert!(
            capture
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "request_budget")
        );
        assert_eq!(capture.manifest.observations.len(), 1);
    }

    #[test]
    fn http_retry_delay_cannot_exceed_the_capture_deadline() {
        let overloaded = json!({"object":"error","status":529,"code":"service_overload","additional_data":{"retry_after":"75"}});
        let mut server = Server::new(vec![(529, overloaded)]);
        let output = Temp::new();
        let capture = capture_notion(request(&output), &connection(&server)).unwrap();
        assert_eq!(server.finish().len(), 1);
        assert!(
            capture
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "retry_elapsed_budget")
        );
        assert!(
            capture
                .manifest
                .limits
                .iter()
                .any(|limit| limit.code == "read_failed")
        );
    }

    #[test]
    fn v1_capture_retry_budget_uses_original_header_while_retained_cursor_echo_is_redacted() {
        use uncede_artifact::BehaviorProfile;
        for profile in [BehaviorProfile::LegacyV0, BehaviorProfile::RefListV1] {
            let mut first_title = title();
            first_title["has_more"] = json!(true);
            first_title["next_cursor"] = json!("1");
            let mut server = Server::with_headers(vec![
                (200, schema(), String::new()),
                (200, rows(vec![row(FIRST)], None), String::new()),
                (200, first_title, String::new()),
                (
                    429,
                    json!({"object":"error","message":"wait for cursor=1"}),
                    "retry-after: 10\r\n".into(),
                ),
                // A premature one-second retry would reach this successful tail.
                (200, title(), String::new()),
                (200, schema(), String::new()),
                (200, row(FIRST), String::new()),
            ]);
            let output = Temp::new();
            let mut input = request(&output);
            input.bounds.max_elapsed = Duration::from_secs(5);
            input.bounds.request_timeout = Duration::from_secs(1);
            input.bounds.max_attempts = 2;
            let connection = connection(&server);
            let capture = if profile.is_legacy() {
                capture_notion(input, &connection)
            } else {
                capture_notion_with_profile(input, &connection, profile)
            }
            .unwrap();
            let requests = server.finish();
            assert_eq!(
                requests.len(),
                4,
                "{profile:?}: retry must not reach the upstream tail"
            );
            assert!(requests[3].0.contains("start_cursor=1"));
            assert!(
                capture
                    .manifest
                    .limits
                    .iter()
                    .any(|limit| limit.code == "retry_elapsed_budget")
            );
            let receipt = capture.manifest.observations.last().unwrap();
            assert_eq!(receipt.response.status, 429);
            assert_eq!(
                receipt.response.headers["retry-after"],
                if profile.is_legacy() {
                    "10"
                } else {
                    "[REDACTED]0"
                }
            );
            assert_eq!(
                receipt.request.query["start_cursor"],
                vec![if profile.is_legacy() {
                    REDACTED.into()
                } else {
                    format!("sha256:{}", uncede_artifact::Digest::of(b"1"))
                }]
            );
            let body: Value = capture.store.read_json(&receipt.response.body).unwrap();
            assert_eq!(body["message"], "wait for cursor=[REDACTED]");
            assert_eq!(
                receipt
                    .transformations
                    .iter()
                    .any(|t| t.contains("continuation metadata from a response header")),
                !profile.is_legacy()
            );
        }
    }

    #[test]
    fn v1_property_get_retry_budget_uses_original_header_while_retained_cursor_echo_is_redacted() {
        use crate::{
            source_journal::SourceJournal,
            write_transport::{ApiReceipt, WriteTransport},
        };
        use uncede_artifact::{BehaviorProfile, RecordRef};
        for profile in [BehaviorProfile::LegacyV0, BehaviorProfile::RefListV1] {
            let page = |more| json!({"object":"list","results":[{"object":"property_item","id":"relP","type":"relation","relation":{"id":FIRST}}],"has_more":more,"next_cursor":if more {json!("1")} else {Value::Null}});
            let mut server = Server::with_headers(vec![
                (200, page(true), String::new()),
                (
                    429,
                    json!({"object":"error","message":"wait for cursor=1"}),
                    "retry-after: 10\r\n".into(),
                ),
                (200, page(false), String::new()),
            ]);
            let output = Temp::new();
            let journal = SourceJournal::open(&output.0).unwrap();
            let store = ObjectStore::new(&output.0);
            let connection = connection(&server);
            let mut bounds = request(&output).bounds;
            bounds.max_elapsed = Duration::from_secs(5);
            bounds.request_timeout = Duration::from_secs(1);
            bounds.max_attempts = 2;
            let mut http = WriteTransport::new(
                &connection,
                bounds,
                store.clone(),
                &EvidenceOrigin::Synthetic,
            )
            .unwrap();
            if !profile.is_legacy() {
                http = http.with_profile(profile);
            }
            let result = crate::source_property::query(
                &mut http,
                &journal,
                &RecordRef {
                    data_source: SOURCE.into(),
                    id: FIRST.into(),
                },
                "relP",
                true,
            );
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("retry delay exceeds remaining budget")
            );
            let requests = server.finish();
            assert_eq!(requests.len(), 2);
            assert!(requests[1].0.contains("start_cursor=1"));
            let receipts: Vec<ApiReceipt> = journal
                .receipts_since(0)
                .unwrap()
                .iter()
                .map(|key| store.read_json(key).unwrap())
                .collect();
            assert_eq!(receipts.len(), 2);
            assert_eq!(receipts[1].response.status, 429);
            assert_eq!(
                receipts[1].response.headers["retry-after"],
                if profile.is_legacy() {
                    "10"
                } else {
                    "[REDACTED]0"
                }
            );
            assert_eq!(
                receipts[1].request.query["start_cursor"],
                vec![format!("sha256:{}", uncede_artifact::Digest::of(b"1"))]
            );
            let body: Value = store.read_json(&receipts[1].response.body).unwrap();
            assert_eq!(
                body["message"],
                if profile.is_legacy() {
                    "wait for cursor=1"
                } else {
                    "wait for cursor=[REDACTED]"
                }
            );
            assert_eq!(
                receipts[1]
                    .transformations
                    .iter()
                    .any(|t| t.contains("continuation metadata from a response header")),
                !profile.is_legacy()
            );
        }
    }

    #[test]
    fn source_urls_keep_encoded_ids_and_never_follow_other_origins() {
        let base = Url::parse("https://api.notion.com/").unwrap();
        let operation = Operation {
            method: "GET",
            path: "/v1/pages/40000000-0000-4000-8000-000000000001/properties/f%3A%5Cp".into(),
            query: BTreeMap::from([("filter_properties".into(), vec!["f%3A%5Cp".into()])]),
            body: None,
        };
        let url = operation_url(&base, &operation).unwrap();
        assert!(url.as_str().contains("/properties/f%3A%5Cp?"));
        assert!(!url.as_str().contains("%253A"));
        assert!(trusted_followup(
            &base,
            "/v1/pages/p/properties/cust",
            "https://api.notion.com/v1/pages/p/properties/cust?start_cursor=opaque"
        ));
        assert!(!trusted_followup(
            &base,
            "/v1/pages/p/properties/cust",
            "https://evil.invalid/v1/pages/p/properties/cust?start_cursor=opaque"
        ));
        assert!(!trusted_followup(
            &base,
            "/v1/pages/p/properties/cust",
            "https://api.notion.com/other?start_cursor=opaque"
        ));
        assert!(!trusted_followup(
            &base,
            "/v1/pages/p/properties/cust",
            "https://user:password@api.notion.com/v1/pages/p/properties/cust"
        ));
    }

    #[test]
    fn runtime_connection_never_displays_its_token() {
        let connection = NotionConnection::new("runtime-secret-value".into()).unwrap();
        assert!(!format!("{connection:?}").contains("runtime-secret-value"));
        assert!(NotionConnection::new("bad\r\nAuthorization: injected".into()).is_err());
    }
}
