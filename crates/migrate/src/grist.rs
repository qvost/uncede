use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Method,
    blocking::{Client, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fmt,
    io::{Cursor, Read},
    time::Duration,
};
use url::Url;

const MAX_JSON_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_JSON_REQUEST_BYTES: usize = 1024 * 1024;

// Own the exact bytes that the journal hashes and the HTTP client sends.
pub(crate) struct PreparedApply {
    bytes: Vec<u8>,
}

impl PreparedApply {
    pub(crate) fn new(actions: &Value) -> Result<Self> {
        ensure!(
            actions
                .as_array()
                .is_some_and(|actions| !actions.is_empty() && actions.iter().all(Value::is_array)),
            "apply requires a nonempty ordered action array"
        );
        let bytes = serde_json::to_vec(actions)?;
        ensure!(
            bytes.len() <= MAX_JSON_REQUEST_BYTES,
            "destination JSON request exceeds the 1 MiB bound"
        );
        Ok(Self { bytes })
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Runtime-only credentials. Debug output never includes the token.
pub struct GristConnection {
    base: Url,
    token: String,
    client: Client,
}

impl fmt::Debug for GristConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GristConnection")
            .field("base_url", &self.base.as_str())
            .field("token", &"[redacted]")
            .finish()
    }
}

impl GristConnection {
    pub fn new(base_url: &str, token: String) -> Result<Self> {
        let mut base = Url::parse(base_url).context("invalid destination URL")?;
        ensure!(
            base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none(),
            "destination URL must not contain credentials, query, or fragment"
        );
        let loopback = base.host_str().is_some_and(|h| {
            h == "localhost"
                || h.ends_with(".localhost")
                || h == "127.0.0.1"
                || h == "[::1]"
                || h == "::1"
        });
        ensure!(
            base.scheme() == "https" || (base.scheme() == "http" && loopback),
            "HTTPS is required except on loopback"
        );
        ensure!(
            !token.trim().is_empty(),
            "Grist runtime API token is required"
        );
        reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
            .context("invalid token header")?;
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            base,
            token,
            client,
        })
    }

    pub fn base_url(&self) -> &str {
        self.base.as_str()
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| anyhow::anyhow!("destination URL has no hierarchical path"))?;
            path.pop_if_empty();
            for segment in segments {
                ensure!(!segment.is_empty(), "empty API path identity");
                path.push(segment);
            }
        }
        Ok(url)
    }

    fn send(
        &self,
        method: Method,
        path: &[&str],
        body: Option<&Value>,
        hidden: bool,
    ) -> Result<Response> {
        self.send_serialized(
            method,
            path,
            body.map(serde_json::to_vec).transpose()?,
            hidden,
        )
    }

    fn send_serialized(
        &self,
        method: Method,
        path: &[&str],
        body: Option<Vec<u8>>,
        hidden: bool,
    ) -> Result<Response> {
        let mut url = self.endpoint(path)?;
        if hidden {
            url.query_pairs_mut().append_pair("hidden", "true");
        }
        let mut request = self.client.request(method, url).bearer_auth(&self.token);
        if let Some(bytes) = body {
            ensure!(
                bytes.len() <= MAX_JSON_REQUEST_BYTES,
                "destination JSON request exceeds the 1 MiB bound"
            );
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(bytes);
        }
        let response = request
            .send()
            .context("Grist request interrupted; reconcile the journal before retrying")?;
        ensure!(
            response.status().is_success(),
            "Grist returned HTTP {}",
            response.status().as_u16()
        );
        Ok(response)
    }

    pub(crate) fn json(
        &self,
        method: Method,
        path: &[&str],
        body: Option<&Value>,
    ) -> Result<Value> {
        let response = self.send(method, path, body, false)?;
        decode_json(response)
    }

    fn hidden_json(&self, path: &[&str]) -> Result<Value> {
        decode_json(self.send(Method::GET, path, None, true)?)
    }

    pub(crate) fn owner(&self) -> Result<i64> {
        let profile = self.json(Method::GET, &["api", "profile", "user"], None)?;
        ensure!(
            profile.get("anonymous").and_then(Value::as_bool) != Some(true),
            "anonymous destination principal is not an owner"
        );
        ensure!(
            profile
                .get("email")
                .and_then(Value::as_str)
                .is_some_and(|v| !v.is_empty()),
            "destination principal identity is incomplete"
        );
        profile
            .get("id")
            .and_then(Value::as_i64)
            .filter(|v| *v > 0)
            .context("destination owner ID is unobserved")
    }

    pub(crate) fn private_workspace(&self, workspace: i64, owner: i64) -> Result<Value> {
        ensure!(workspace > 0, "workspace identity must be positive");
        let access = self.json(
            Method::GET,
            &["api", "workspaces", &workspace.to_string(), "access"],
            None,
        )?;
        verify_private_access(&access, owner)?;
        Ok(access)
    }

    pub(crate) fn private_document(&self, document: &str, owner: i64) -> Result<Value> {
        let access = self.json(Method::GET, &["api", "docs", document, "access"], None)?;
        verify_private_access(&access, owner)?;
        Ok(access)
    }

    pub(crate) fn apply_prepared(&self, document: &str, request: PreparedApply) -> Result<Value> {
        decode_json(self.send_serialized(
            Method::POST,
            &["api", "docs", document, "apply"],
            Some(request.bytes),
            false,
        )?)
    }

    #[cfg(test)]
    pub(crate) fn apply(&self, document: &str, actions: &Value) -> Result<Value> {
        self.apply_prepared(document, PreparedApply::new(actions)?)
    }

    pub(crate) fn head(&self, document: &str) -> Result<Head> {
        let data = self.json(Method::GET, &["api", "docs", document, "states"], None)?;
        let head = data
            .get("states")
            .and_then(Value::as_array)
            .and_then(|v| v.first())
            .context("destination state history is unobserved")?;
        Ok(Head {
            number: head
                .get("n")
                .and_then(Value::as_u64)
                .context("destination action number is unobserved")?,
            hash: head
                .get("h")
                .and_then(Value::as_str)
                .context("destination action hash is unobserved")?
                .into(),
        })
    }

    pub(crate) fn observe(&self, document: &str) -> Result<RemoteState> {
        let before = self.head(document)?;
        let tables = self.json(Method::GET, &["api", "docs", document, "tables"], None)?;
        let mut result = BTreeMap::new();
        for table in tables
            .get("tables")
            .and_then(Value::as_array)
            .context("missing destination table inventory")?
        {
            let id = table
                .get("id")
                .and_then(Value::as_str)
                .context("destination table has no ID")?;
            let raw_columns =
                self.hidden_json(&["api", "docs", document, "tables", id, "columns"])?;
            let mut columns = BTreeMap::new();
            for raw in raw_columns
                .get("columns")
                .and_then(Value::as_array)
                .context("missing destination columns")?
            {
                let column = raw
                    .get("id")
                    .and_then(Value::as_str)
                    .context("destination column has no ID")?;
                let fields = raw
                    .get("fields")
                    .context("missing destination column metadata")?;
                let definition = RemoteColumn {
                    kind: fields
                        .get("type")
                        .and_then(Value::as_str)
                        .context("missing destination column type")?
                        .into(),
                    formula: fields
                        .get("formula")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .into(),
                    is_formula: fields
                        .get("isFormula")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    label: fields
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or(column)
                        .into(),
                };
                ensure!(
                    columns.insert(column.to_owned(), definition).is_none(),
                    "duplicate destination column identity"
                );
            }
            let data = self.hidden_json(&["api", "docs", document, "tables", id, "records"])?;
            let mut rows = BTreeMap::new();
            for row in data
                .get("records")
                .and_then(Value::as_array)
                .context("missing destination records")?
            {
                let row_id = row
                    .get("id")
                    .and_then(Value::as_i64)
                    .context("destination record has no numeric ID")?;
                let fields = row
                    .get("fields")
                    .and_then(Value::as_object)
                    .context("destination record has no fields")?
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                ensure!(
                    rows.insert(row_id, fields).is_none(),
                    "duplicate destination row identity"
                );
            }
            ensure!(
                result
                    .insert(id.to_owned(), RemoteTable { columns, rows })
                    .is_none(),
                "duplicate destination table identity"
            );
        }
        let after = self.head(document)?;
        ensure!(
            before == after,
            "destination changed during observation; migration is stale"
        );
        Ok(RemoteState {
            head: after,
            tables: result,
        })
    }

    pub(crate) fn download(&self, document: &str) -> Result<Vec<u8>> {
        let response = self.send(
            Method::GET,
            &["api", "docs", document, "download"],
            None,
            false,
        )?;
        let mut bytes = Vec::new();
        response
            .take(512 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= 512 * 1024 * 1024,
            "backup exceeds v0 512 MiB bound"
        );
        ensure!(
            bytes.starts_with(b"SQLite format 3\0"),
            "download is not a native SQLite Grist document"
        );
        Ok(bytes)
    }

    pub(crate) fn import(&self, workspace: i64, bytes: Vec<u8>) -> Result<String> {
        let boundary = format!("uncede{}", uuid::Uuid::new_v4().simple());
        let prefix = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"upload\"; filename=\"restored.grist\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
        let suffix = format!("\r\n--{boundary}--\r\n").into_bytes();
        let length = prefix.len() + bytes.len() + suffix.len();
        let body = reqwest::blocking::Body::sized(
            Cursor::new(prefix)
                .chain(Cursor::new(bytes))
                .chain(Cursor::new(suffix)),
            length as u64,
        );
        let response = self
            .client
            .post(self.endpoint(&["api", "workspaces", &workspace.to_string(), "import"])?)
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(300))
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .context("restore import interrupted; destination creation outcome is ambiguous")?;
        ensure!(
            response.status().is_success(),
            "restore import returned HTTP {}",
            response.status().as_u16()
        );
        let value = decode_json(response)?;
        value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .context("restore response has no authoritative document identity")
    }
}

fn decode_json(response: Response) -> Result<Value> {
    let mut bytes = Vec::new();
    response.take(MAX_JSON_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_JSON_BYTES,
        "destination JSON response exceeds v0 bound"
    );
    serde_json::from_slice(&bytes).context("Grist returned invalid JSON")
}

fn role(value: Option<&Value>) -> Result<u8> {
    match value.and_then(Value::as_str) {
        None if value.is_none_or(Value::is_null) => Ok(0),
        Some("owners") => Ok(3),
        Some("editors") => Ok(2),
        Some("viewers") => Ok(1),
        // Conservatively treat membership and guest entries as possible access.
        Some("guests" | "members") => Ok(1),
        _ => bail!("unknown destination access role"),
    }
}

pub(crate) fn verify_private_access(access: &Value, owner: i64) -> Result<()> {
    ensure!(
        access.get("personal").and_then(Value::as_bool) != Some(true),
        "access response is restricted to the current principal"
    );
    ensure!(
        access.get("public").and_then(Value::as_bool) != Some(true),
        "destination has public access"
    );
    let inherited = role(access.get("maxInheritedRole"))?;
    let users = access
        .get("users")
        .and_then(Value::as_array)
        .context("effective access inventory is unobserved")?;
    let mut owner_seen = false;
    let mut seen = std::collections::BTreeSet::new();
    for user in users {
        let id = user
            .get("id")
            .and_then(Value::as_i64)
            .context("access entry has no principal identity")?;
        ensure!(seen.insert(id), "duplicate access principal");
        let direct = role(user.get("access"))?;
        let parent = role(user.get("parentAccess"))?;
        let effective = direct.max(parent.min(inherited));
        if id == owner {
            ensure!(
                effective == 3,
                "current principal is not the effective owner"
            );
            owner_seen = true;
        } else {
            ensure!(
                effective == 0,
                "destination grants another principal access"
            );
        }
        ensure!(
            !(user.get("anonymous").and_then(Value::as_bool) == Some(true) && effective > 0),
            "anonymous destination access"
        );
    }
    ensure!(
        owner_seen,
        "owner is missing from complete access inventory"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Head {
    pub number: u64,
    pub hash: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RemoteState {
    pub head: Head,
    pub tables: BTreeMap<String, RemoteTable>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RemoteTable {
    pub columns: BTreeMap<String, RemoteColumn>,
    pub rows: BTreeMap<i64, BTreeMap<String, Value>>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RemoteColumn {
    pub kind: String,
    pub formula: String,
    pub is_formula: bool,
    pub label: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn isolation_requires_complete_effective_owner_inventory() {
        let private = json!({"users":[{"id":7,"access":"owners","parentAccess":null}]});
        assert!(verify_private_access(&private, 7).is_ok());
        for broken in [
            json!({"personal":true,"users":[{"id":7,"access":"owners"}]}),
            json!({"public":true,"users":[{"id":7,"access":"owners"}]}),
            json!({"maxInheritedRole":"viewers","users":[{"id":7,"access":"owners"},{"id":8,"access":null,"parentAccess":"editors"}]}),
            json!({"users":[{"id":7,"access":"editors"}]}),
            json!({"users":[]}),
        ] {
            assert!(verify_private_access(&broken, 7).is_err(), "{broken}");
        }
    }
    #[test]
    fn connection_debug_and_url_cannot_publish_credentials() {
        assert!(GristConnection::new("https://user:secret@example.com/", "token".into()).is_err());
        assert!(GristConnection::new("http://example.com/", "token".into()).is_err());
        let connection = GristConnection::new("http://127.0.0.1/", "private-token".into()).unwrap();
        assert!(!format!("{connection:?}").contains("private-token"));
    }

    #[test]
    fn prepared_apply_sends_the_exact_digest_bound_bytes() {
        use std::io::Write;
        use std::net::TcpListener;
        use uncede_artifact::Digest;

        let actions: Value = serde_json::from_str(
            r#"[["BulkAddRecord","People",[1],{"Name":["quotes \" slash \\ newline\n 日本語"],"Number":[-0.0]}]]"#,
        )
        .unwrap();
        let request = PreparedApply::new(&actions).unwrap();
        let expected = request.bytes().to_vec();
        let digest = Digest::of(&expected);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let receiver = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 4096];
            let split = loop {
                let n = stream.read(&mut buffer).unwrap();
                assert_ne!(n, 0);
                bytes.extend_from_slice(&buffer[..n]);
                if let Some(index) = bytes.windows(4).position(|chunk| chunk == b"\r\n\r\n") {
                    break index + 4;
                }
                assert!(bytes.len() < 16 * 1024);
            };
            let header = std::str::from_utf8(&bytes[..split]).unwrap();
            assert!(header.starts_with("POST /api/docs/doc/apply HTTP/1.1\r\n"));
            let length: usize = header
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap();
            while bytes.len() < split + length {
                let n = stream.read(&mut buffer).unwrap();
                assert_ne!(n, 0);
                bytes.extend_from_slice(&buffer[..n]);
            }
            let body = bytes[split..].to_vec();
            assert_eq!(body.len(), length);
            let response = br#"{"actionNum":2,"actionHash":"wire-test"}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).unwrap();
            stream.write_all(response).unwrap();
            body
        });
        let connection =
            GristConnection::new(&format!("http://{address}/"), "test-token".into()).unwrap();
        let receipt = connection.apply_prepared("doc", request).unwrap();
        assert_eq!(receipt["actionHash"], "wire-test");
        let actual = receiver.join().unwrap();
        assert_eq!(actual, expected);
        assert_eq!(Digest::of(&actual), digest);
    }
}
