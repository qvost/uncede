use crate::source_journal::SourceJournal;
use crate::{
    CaptureBounds, NOTION_API_VERSION, NotionConnection, REDACTED, redact, safe_response_header,
};
use anyhow::{Result, anyhow, ensure};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Read,
    time::{Duration, Instant},
};
use uncede_artifact::{
    BehaviorProfile, EvidenceOrigin, ObjectStore, ObservationKind, ObservationReceipt,
    RequestReceipt, ResponseReceipt, now_ms,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiReceipt {
    pub id: String,
    pub observed_ms: u64,
    pub request: RequestReceipt,
    pub response: ResponseReceipt,
    pub transformations: Vec<String>,
}

impl ApiReceipt {
    pub(crate) fn step(&self, trace: &str, index: usize) -> ObservationReceipt {
        ObservationReceipt {
            id: self.id.clone(),
            kind: ObservationKind::SourceTrace {
                trace: trace.into(),
                step: index,
            },
            observed_ms: self.observed_ms,
            request: self.request.clone(),
            response: self.response.clone(),
            enumeration: None,
            transformations: self.transformations.clone(),
        }
    }
}

pub(crate) struct Reply {
    pub(crate) receipt: ApiReceipt,
    pub(crate) body: Value,
    // Runtime continuation only. Never serialized, logged, or stored in the journal.
    pub(crate) next_cursor: Option<String>,
}

pub(crate) struct WriteTransport<'a> {
    connection: &'a NotionConnection,
    client: Client,
    bounds: CaptureBounds,
    started: Instant,
    requests: usize,
    bytes: usize,
    last_request: Option<Instant>,
    v1_cursor_metadata: bool,
    pub(crate) store: ObjectStore,
}

impl<'a> WriteTransport<'a> {
    pub(crate) fn with_profile(mut self, profile: BehaviorProfile) -> Self {
        self.v1_cursor_metadata = !profile.is_legacy();
        self
    }

    pub(crate) fn bounds(&self) -> &CaptureBounds {
        &self.bounds
    }

    pub(crate) fn validate_body(&self, body: &Value) -> Result<()> {
        ensure!(
            !contains_secret(&Some(body.clone()), self.connection.runtime_token()),
            "source operation overlaps runtime credentials"
        );
        Ok(())
    }

    pub(crate) fn new(
        connection: &'a NotionConnection,
        bounds: CaptureBounds,
        store: ObjectStore,
        origin: &EvidenceOrigin,
    ) -> Result<Self> {
        bounds.validate()?;
        if *origin == EvidenceOrigin::Native {
            ensure!(
                connection.origin().as_str() == "https://api.notion.com/",
                "native source writes require the fixed Notion API origin"
            );
        } else {
            #[cfg(not(test))]
            anyhow::bail!("non-native source writes are available only in local protocol tests");
            #[cfg(test)]
            ensure!(
                connection.origin().host_str() == Some("127.0.0.1"),
                "test transport must remain on loopback"
            );
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(connection.origin().scheme() == "https")
            .timeout(bounds.request_timeout)
            .connect_timeout(bounds.request_timeout)
            .build()
            .map_err(|_| anyhow!("source HTTP client could not be initialized"))?;
        Ok(Self {
            connection,
            client,
            bounds,
            started: Instant::now(),
            requests: 0,
            bytes: 0,
            last_request: None,
            v1_cursor_metadata: false,
            store,
        })
    }

    pub(crate) fn request(
        &mut self,
        journal: &SourceJournal,
        tag: &str,
        method: &str,
        path: &str,
        query: BTreeMap<String, Vec<String>>,
        body: Option<Value>,
    ) -> Result<Reply> {
        self.request_inner(journal, tag, method, path, query, body, false)
    }

    pub(crate) fn paginated_get(
        &mut self,
        journal: &SourceJournal,
        tag: &str,
        path: &str,
        query: BTreeMap<String, Vec<String>>,
    ) -> Result<Reply> {
        self.request_inner(journal, tag, "GET", path, query, None, true)
    }

    pub(crate) fn row_page(
        &mut self,
        journal: &SourceJournal,
        source: &str,
        properties: &[String],
        page_size: usize,
        cursor: Option<&str>,
    ) -> Result<Reply> {
        ensure!(
            crate::uuid_id(source)? == source && (1..=100).contains(&page_size),
            "invalid source inventory request identity or page size"
        );
        let mut body =
            json!({"page_size":page_size,"result_type":"page","archive_status":"active"});
        if let Some(cursor) = cursor {
            ensure!(
                !cursor.is_empty() && cursor.len() <= 4096,
                "source inventory continuation exceeds its declared bound"
            );
            body["start_cursor"] = json!(cursor);
        }
        self.request_inner(
            journal,
            "row-preflight",
            "POST",
            &format!("/v1/data_sources/{source}/query"),
            BTreeMap::from([("filter_properties".into(), properties.to_vec())]),
            Some(body),
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn request_inner(
        &mut self,
        journal: &SourceJournal,
        tag: &str,
        method: &str,
        path: &str,
        query: BTreeMap<String, Vec<String>>,
        body: Option<Value>,
        pagination: bool,
    ) -> Result<Reply> {
        ensure!(
            matches!(method, "GET" | "POST" | "PATCH"),
            "unadmitted source method"
        );
        ensure!(
            path.starts_with("/v1/") && !path.contains(['?', '#', '\\']),
            "unsafe source operation path"
        );
        ensure!(
            !path.contains(self.connection.runtime_token())
                && !contains_secret(&body, self.connection.runtime_token()),
            "source operation overlaps runtime credentials"
        );
        let mut url = self
            .connection
            .origin()
            .join(path)
            .map_err(|_| anyhow!("invalid source request path"))?;
        ensure!(
            url.origin() == self.connection.origin().origin() && url.path() == path,
            "source request escaped its fixed origin"
        );
        let mut encoded = Vec::new();
        for (key, values) in &query {
            ensure!(
                matches!(key.as_str(), "filter_properties" | "page_size")
                    || (pagination && method == "GET" && key == "start_cursor"),
                "source writes do not accept continuation URLs or cursors"
            );
            for value in values {
                if key == "start_cursor" {
                    ensure!(
                        !value.is_empty() && value.len() <= 4096 && values.len() == 1,
                        "source continuation cursor exceeds its declared bound"
                    );
                }
                ensure!(
                    !value.contains(self.connection.runtime_token()),
                    "source query overlaps runtime credentials"
                );
                let value: String = if key == "filter_properties" {
                    ensure!(
                        crate::valid_property_id(value),
                        "unsafe property projection identity"
                    );
                    value.clone()
                } else {
                    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
                };
                encoded.push(format!("{key}={value}"));
            }
        }
        if !encoded.is_empty() {
            url.set_query(Some(&encoded.join("&")));
        }
        for attempt in 0..self.bounds.max_attempts {
            ensure!(
                self.requests < self.bounds.max_requests
                    && self.started.elapsed() < self.bounds.max_elapsed
                    && self.bytes < self.bounds.max_total_response_bytes,
                "source operation budget exhausted; inspect durable intent before retrying writes"
            );
            let spacing = if self.connection.origin().scheme() == "https" {
                Duration::from_millis(350)
            } else {
                Duration::ZERO
            };
            if let Some(last) = self.last_request {
                let wait = spacing.saturating_sub(last.elapsed());
                ensure!(
                    wait < self
                        .bounds
                        .max_elapsed
                        .saturating_sub(self.started.elapsed()),
                    "source rate spacing exceeds elapsed budget"
                );
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
            self.requests += 1;
            self.last_request = Some(Instant::now());
            let mut request = self
                .client
                .request(reqwest::Method::from_bytes(method.as_bytes())?, url.clone())
                .bearer_auth(self.connection.runtime_token())
                .header("Notion-Version", NOTION_API_VERSION)
                .timeout(
                    self.bounds.request_timeout.min(
                        self.bounds
                            .max_elapsed
                            .saturating_sub(self.started.elapsed()),
                    ),
                );
            if let Some(value) = &body {
                request = request.json(value);
            }
            let mut transformations = vec!["Response JSON re-encoded with named transport redactions; original byte equality is not claimed".into()];
            let mut headers = BTreeMap::new();
            let mut runtime_retry_after = None;
            let (status, mut value) = match request.send() {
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
                            && let Ok(text) = value.to_str()
                        {
                            headers.insert(
                                key.to_string(),
                                text.replace(self.connection.runtime_token(), REDACTED),
                            );
                        }
                    }
                    let limit = self.bounds.max_response_bytes.min(
                        self.bounds
                            .max_total_response_bytes
                            .saturating_sub(self.bytes),
                    );
                    let mut bytes = Vec::new();
                    let read = Read::by_ref(&mut response)
                        .take(limit as u64 + 1)
                        .read_to_end(&mut bytes);
                    self.bytes = self.bytes.saturating_add(bytes.len());
                    let value = if read.is_err() || bytes.len() > limit {
                        transformations.push(
                            "Incomplete or oversized body omitted; write outcome may be ambiguous"
                                .into(),
                        );
                        json!({"uncede_source_error":"body_unavailable"})
                    } else if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                        value
                    } else {
                        transformations.push(
                            "Non-JSON body omitted to avoid retaining unredacted transport data"
                                .into(),
                        );
                        json!({"uncede_source_error":"invalid_json"})
                    };
                    (status, value)
                }
                Err(_) => {
                    transformations.push("No HTTP response; status 599 is a local sentinel, not a native server response".into());
                    (599, json!({"uncede_source_error":"transport_interrupted"}))
                }
            };
            let next_cursor = if pagination {
                value
                    .get("next_cursor")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            } else {
                None
            };
            if pagination && (method == "POST" || self.v1_cursor_metadata) {
                let cursors = body
                    .as_ref()
                    .and_then(|b| b.get("start_cursor"))
                    .and_then(Value::as_str)
                    .into_iter()
                    .chain(
                        query
                            .get("start_cursor")
                            .into_iter()
                            .flatten()
                            .map(String::as_str),
                    )
                    .chain(next_cursor.as_deref());
                for cursor in cursors.filter(|c| !c.is_empty()) {
                    if value.get("object").and_then(Value::as_str) == Some("error")
                        && let Some(message) = value.get_mut("message")
                        && let Some(text) = message.as_str().filter(|m| m.contains(cursor))
                    {
                        *message = json!(text.replace(cursor, REDACTED));
                        transformations.push(
                            if method == "POST" {
                                "Redacted row continuation metadata from an error message"
                            } else {
                                "Redacted continuation metadata from an error message"
                            }
                            .into(),
                        );
                    }
                    for text in headers.values_mut().filter(|h| h.contains(cursor)) {
                        *text = text.replace(cursor, REDACTED);
                        transformations.push(
                            if method == "POST" {
                                "Redacted row continuation metadata from a response header"
                            } else {
                                "Redacted continuation metadata from a response header"
                            }
                            .into(),
                        );
                    }
                }
            }
            redact(
                &mut value,
                Some(self.connection.runtime_token()),
                &mut transformations,
            );
            let mut retained_query = query.clone();
            if pagination {
                if let Some(cursor) = &next_cursor {
                    value["next_cursor"] = json!(format!(
                        "sha256:{}",
                        uncede_artifact::Digest::of(cursor.as_bytes())
                    ));
                }
                if let Some(cursors) = retained_query.get_mut("start_cursor") {
                    for cursor in cursors {
                        *cursor =
                            format!("sha256:{}", uncede_artifact::Digest::of(cursor.as_bytes()));
                    }
                }
                transformations.push("Opaque pagination cursors replaced by sha256 commitments; continuation bytes are not retained".into());
            }
            let digest = self.store.put_json(&value)?;
            let mut retained_body = body.clone();
            if let Some(body) = &mut retained_body {
                redact(
                    body,
                    Some(self.connection.runtime_token()),
                    &mut transformations,
                );
            }
            if pagination
                && method == "POST"
                && let Some(cursor) = body
                    .as_ref()
                    .and_then(|b| b.get("start_cursor"))
                    .and_then(Value::as_str)
            {
                retained_body
                    .as_mut()
                    .expect("original inventory body present")["start_cursor"] = json!(format!(
                    "sha256:{}",
                    uncede_artifact::Digest::of(cursor.as_bytes())
                ));
            }
            let receipt = ApiReceipt {
                id: format!("source-http-{}-{}", now_ms(), journal.count()?),
                observed_ms: now_ms(),
                request: RequestReceipt {
                    method: method.into(),
                    path: path.into(),
                    headers: BTreeMap::from([("Notion-Version".into(), NOTION_API_VERSION.into())]),
                    query: retained_query,
                    body: retained_body,
                },
                response: ResponseReceipt {
                    status,
                    headers: headers.clone(),
                    body: digest,
                },
                transformations,
            };
            let receipt_digest = self.store.put_json(&receipt)?;
            journal.receipt(tag, &receipt_digest)?;
            let retryable = if method == "GET" {
                matches!(status, 429 | 500 | 502 | 503 | 504 | 529 | 599)
            } else {
                status == 429 && value.get("object").and_then(Value::as_str) == Some("error")
            };
            let blocked = value
                .pointer("/additional_data/rate_limit_reason")
                .and_then(Value::as_str)
                == Some("public_api_request_blocked");
            if retryable && !blocked && attempt + 1 < self.bounds.max_attempts {
                let seconds = if self.v1_cursor_metadata {
                    runtime_retry_after
                } else {
                    headers.get("retry-after").and_then(|v| v.parse().ok())
                }
                .unwrap_or(1u64 << attempt.min(8));
                let delay = Duration::from_secs(seconds);
                ensure!(
                    delay
                        < self
                            .bounds
                            .max_elapsed
                            .saturating_sub(self.started.elapsed()),
                    "source retry delay exceeds remaining budget"
                );
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                continue;
            }
            return Ok(Reply {
                receipt,
                body: value,
                next_cursor,
            });
        }
        anyhow::bail!("source request attempts exhausted")
    }
}

fn contains_secret(value: &Option<Value>, secret: &str) -> bool {
    fn visit(value: &Value, secret: &str) -> bool {
        match value {
            Value::String(v) => v.contains(secret),
            Value::Array(items) => items.iter().any(|v| visit(v, secret)),
            Value::Object(items) => items
                .iter()
                .any(|(k, v)| k.contains(secret) || visit(v, secret)),
            _ => false,
        }
    }
    value.as_ref().is_some_and(|v| visit(v, secret))
}
