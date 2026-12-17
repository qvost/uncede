use anyhow::{Context, Result, bail, ensure};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::time::Duration;
use uncede_artifact::*;
use url::Url;

const RESPONSE_LIMIT: u64 = 64 * 1024 * 1024;

pub(crate) struct CellAddress<'a> {
    pub table: &'a str,
    pub row: i64,
    pub column: &'a str,
}

/// Runtime-only connection. Credentials are neither Debug nor Serialize output.
#[derive(Clone)]
pub struct GristReadConnection {
    pub(crate) base: Url,
    token: Option<String>,
    client: Client,
}

impl GristReadConnection {
    pub fn new(base_url: &str, token: Option<String>) -> Result<Self> {
        let mut base = Url::parse(base_url).context("invalid Grist base URL")?;
        ensure!(
            base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none(),
            "Grist URL must not contain credentials, query or fragment"
        );
        let local = base.host_str().is_some_and(|host| {
            host == "localhost"
                || host.ends_with(".localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        ensure!(
            base.scheme() == "https" || (base.scheme() == "http" && local),
            "Grist requires HTTPS except on loopback"
        );
        ensure!(base.host_str().is_some(), "Grist URL has no host");
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            base,
            token,
            client,
        })
    }

    pub(crate) fn validate_destination(&self, destination: &DestinationIdentity) -> Result<()> {
        let other = Self::new(&destination.base_url, None)?;
        ensure!(
            self.base == other.base && !destination.document_id.is_empty(),
            "read connection is not bound to the candidate destination"
        );
        Ok(())
    }

    fn url(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        let mut path = url
            .path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Grist URL cannot contain path segments"))?;
        path.pop_if_empty();
        for segment in segments {
            path.push(segment);
        }
        drop(path);
        Ok(url)
    }

    pub(crate) fn get(
        &self,
        store: &ObjectStore,
        segments: &[&str],
        receipts: &mut Vec<Digest>,
    ) -> Result<Value> {
        self.get_format(store, segments, receipts, false)
    }

    fn get_format(
        &self,
        store: &ObjectStore,
        segments: &[&str],
        receipts: &mut Vec<Digest>,
        typed: bool,
    ) -> Result<Value> {
        let mut url = self.url(segments)?;
        if typed {
            url.query_pairs_mut().append_pair("cellFormat", "typed");
        }
        let mut request = self.client.get(url.clone());
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let response = request.send().context("Grist observation request failed")?;
        let status = response.status();
        ensure!(
            response.content_length().unwrap_or_default() <= RESPONSE_LIMIT,
            "Grist response exceeds observation size limit"
        );
        let mut bytes = Vec::new();
        response.take(RESPONSE_LIMIT + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= RESPONSE_LIMIT,
            "Grist response exceeds observation size limit"
        );
        let body = store.put(&bytes)?;
        let mut receipt = json!({"format_version":FORMAT_VERSION,"kind":"grist_read","method":"GET","path":url.path(),"status":status.as_u16(),"observed_ms":now_ms(),"body":body});
        if typed {
            receipt["query"] = json!({"cellFormat":["typed"]});
        }
        let receipt = store.put_json(&receipt)?;
        receipts.push(receipt);
        ensure!(
            status.is_success(),
            "Grist observation returned HTTP {}",
            status.as_u16()
        );
        serde_json::from_slice(&bytes).context("Grist observation is not JSON")
    }

    pub(crate) fn records(
        &self,
        store: &ObjectStore,
        document: &str,
        table: &str,
        receipts: &mut Vec<Digest>,
        profile: BehaviorProfile,
    ) -> Result<Value> {
        self.get_format(
            store,
            &["api", "docs", document, "tables", table, "records"],
            receipts,
            profile == BehaviorProfile::RefListV1,
        )
    }

    pub(crate) fn patch_cell(
        &self,
        store: &ObjectStore,
        document: &str,
        cell: CellAddress<'_>,
        value: Value,
        receipts: &mut Vec<Digest>,
    ) -> Result<()> {
        let url = self.url(&["api", "docs", document, "tables", cell.table, "records"])?;
        let payload = json!({"records":[{"id":cell.row,"fields":{cell.column:value}}]});
        let mut request = self.client.patch(url.clone()).json(&payload);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .context("disposable Grist edit request failed")?;
        let status = response.status();
        let mut bytes = Vec::new();
        response.take(RESPONSE_LIMIT + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= RESPONSE_LIMIT,
            "disposable edit response too large"
        );
        let body = store.put(&bytes)?;
        receipts.push(store.put_json(&json!({"format_version":FORMAT_VERSION,"kind":"grist_disposable_edit","method":"PATCH","path":url.path(),"request":payload,"status":status.as_u16(),"observed_ms":now_ms(),"body":body}))?);
        ensure!(
            status.is_success(),
            "disposable edit returned HTTP {}",
            status.as_u16()
        );
        Ok(())
    }

    pub(crate) fn observe_with_profile(
        &self,
        store: &ObjectStore,
        candidate: &CandidateManifest,
        behavior: BehaviorProfile,
    ) -> Result<ObservedDestination> {
        self.validate_destination(&candidate.destination)?;
        let document = &candidate.destination.document_id;
        let mut receipts = Vec::new();
        let state_before = self
            .get(store, &["api", "docs", document, "states"], &mut receipts)
            .ok()
            .and_then(|v| state_id(&v));
        let access_before = self.get(store, &["api", "docs", document, "access"], &mut receipts);
        let profile = self.get(store, &["api", "profile", "user"], &mut receipts);
        let table_list = self.get(store, &["api", "docs", document, "tables"], &mut receipts);
        let existing: Option<BTreeSet<String>> = table_list.ok().and_then(|v| {
            v.get("tables").and_then(Value::as_array).map(|tables| {
                tables
                    .iter()
                    .filter_map(|t| t.get("id").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
        });
        let mut tables = BTreeMap::new();
        let mut unavailable = BTreeMap::new();
        for mapping in &candidate.tables {
            let table = &mapping.destination_table;
            if existing.as_ref().is_some_and(|ids| !ids.contains(table)) {
                continue;
            }
            if existing.is_none() {
                unavailable.insert(
                    table.clone(),
                    "native destination table inventory could not be read".into(),
                );
                continue;
            }
            let columns = self.get(
                store,
                &["api", "docs", document, "tables", table, "columns"],
                &mut receipts,
            );
            let records = self.records(store, document, table, &mut receipts, behavior);
            match (columns, records) {
                (Ok(columns), Ok(records)) => match ObservedTable::parse(&columns, records) {
                    Ok(actual) => {
                        tables.insert(table.clone(), actual);
                    }
                    Err(error) => {
                        unavailable.insert(table.clone(), error.to_string());
                    }
                },
                _ => {
                    unavailable.insert(
                        table.clone(),
                        "native table records or metadata were unreadable".into(),
                    );
                }
            }
        }
        let access_after = self.get(store, &["api", "docs", document, "access"], &mut receipts);
        let state_after = self
            .get(store, &["api", "docs", document, "states"], &mut receipts)
            .ok()
            .and_then(|v| state_id(&v));
        let access_equal = match (&access_before, &access_after) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        let owner_only = match (&profile, &access_before, &access_after) {
            (Ok(profile), Ok(before), Ok(after)) if access_equal => {
                verify_owner_only(profile, before)
                    .and_then(|_| verify_owner_only(profile, after))
                    .map_err(|e| e.to_string())
            }
            _ => Err("effective access or current-user evidence was unavailable or changed".into()),
        };
        Ok(ObservedDestination {
            tables,
            unavailable,
            state_before,
            state_after,
            access_equal,
            owner_only,
            receipts,
        })
    }
}

pub(crate) struct Column {
    pub kind: String,
    pub is_formula: bool,
    pub formula: String,
}
pub(crate) struct ObservedTable {
    pub columns: BTreeMap<String, Column>,
    pub rows: BTreeMap<i64, BTreeMap<String, Value>>,
}

impl ObservedTable {
    fn parse(columns: &Value, mut records: Value) -> Result<Self> {
        let mut result = Self {
            columns: BTreeMap::new(),
            rows: BTreeMap::new(),
        };
        for column in columns
            .get("columns")
            .and_then(Value::as_array)
            .context("column list absent")?
        {
            let id = column
                .get("id")
                .and_then(Value::as_str)
                .context("column identity absent")?
                .to_string();
            let fields = column.get("fields").context("column metadata absent")?;
            let metadata = Column {
                kind: fields
                    .get("type")
                    .and_then(Value::as_str)
                    .context("column type absent")?
                    .into(),
                is_formula: fields
                    .get("isFormula")
                    .and_then(Value::as_bool)
                    .context("formula flag absent")?,
                formula: fields
                    .get("formula")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
            };
            ensure!(
                result.columns.insert(id, metadata).is_none(),
                "duplicate native column identity"
            );
        }
        for record in records
            .get_mut("records")
            .and_then(Value::as_array_mut)
            .context("record list absent")?
        {
            let id = record
                .get("id")
                .and_then(Value::as_i64)
                .context("native row ID is not an integer")?;
            let fields = record
                .get_mut("fields")
                .and_then(Value::as_object_mut)
                .map(std::mem::take)
                .context("native record fields absent")?
                .into_iter()
                .collect();
            ensure!(
                id > 0 && result.rows.insert(id, fields).is_none(),
                "duplicate or invalid actual row identity"
            );
        }
        Ok(result)
    }
}

pub(crate) struct ObservedDestination {
    pub tables: BTreeMap<String, ObservedTable>,
    pub unavailable: BTreeMap<String, String>,
    pub state_before: Option<String>,
    pub state_after: Option<String>,
    pub access_equal: bool,
    pub owner_only: std::result::Result<(), String>,
    pub receipts: Vec<Digest>,
}

impl ObservedDestination {
    pub fn consistent(&self) -> bool {
        self.state_before.is_some() && self.state_before == self.state_after && self.access_equal
    }
    pub fn fingerprint(&self) -> Result<Digest> {
        ensure!(
            self.consistent() && self.unavailable.is_empty(),
            "document could not be bound to a consistent native state"
        );
        let mut tables = BTreeMap::new();
        for (name, table) in &self.tables {
            let columns: BTreeMap<_, _> = table
                .columns
                .iter()
                .map(|(id, c)| {
                    (
                        id.clone(),
                        json!({"type":c.kind,"is_formula":c.is_formula,"formula":c.formula}),
                    )
                })
                .collect();
            tables.insert(name.clone(), json!({"columns":columns,"rows":table.rows}));
        }
        Ok(Digest::of(&serde_json::to_vec(&tables)?))
    }
}

fn state_id(value: &Value) -> Option<String> {
    let state = value.get("states")?.as_array()?.first()?;
    let hash = state.get("h")?.as_str()?;
    let revision = state.get("n")?.as_u64()?;
    if hash.is_empty() {
        None
    } else {
        Some(format!("{revision}:{hash}"))
    }
}

fn role_rank(value: &Value) -> Result<Option<u8>> {
    match value.as_str() {
        Some("owners") => Ok(Some(0)),
        Some("editors") => Ok(Some(1)),
        Some("viewers") => Ok(Some(2)),
        Some("members" | "guests") => Ok(Some(3)),
        None if value.is_null() => Ok(None),
        _ => bail!("unknown native access role"),
    }
}

fn verify_owner_only(profile: &Value, access: &Value) -> Result<()> {
    ensure!(
        access.get("personal").and_then(Value::as_bool) != Some(true),
        "access response is restricted to one user and cannot establish isolation"
    );
    ensure!(
        access.get("public").and_then(Value::as_bool) != Some(true),
        "destination is publicly accessible"
    );
    let user = profile.get("user").unwrap_or(profile);
    let owner = user
        .get("id")
        .and_then(Value::as_i64)
        .context("current owner identity unavailable")?;
    ensure!(
        user.get("anonymous").and_then(Value::as_bool) != Some(true),
        "current principal is anonymous"
    );
    let users = access
        .get("users")
        .and_then(Value::as_array)
        .context("effective permission list unavailable")?;
    let maximum = role_rank(access.get("maxInheritedRole").unwrap_or(&Value::Null))?;
    let mut owner_seen = false;
    let mut identities = BTreeSet::new();
    for user in users {
        let identity = user
            .get("id")
            .and_then(Value::as_i64)
            .context("permission principal has no identity")?;
        ensure!(
            identities.insert(identity),
            "duplicate principal in permission data"
        );
        let direct = role_rank(user.get("access").context("direct access role absent")?)?;
        let parent = role_rank(user.get("parentAccess").unwrap_or(&Value::Null))?;
        let inherited = parent
            .zip(maximum)
            .map(|(parent, maximum)| parent.max(maximum));
        let effective = match (direct, inherited) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if effective.is_none() {
            continue;
        }
        let special = user.get("anonymous").and_then(Value::as_bool) == Some(true)
            || matches!(
                user.get("email").and_then(Value::as_str),
                Some("anon@getgrist.com" | "everyone@getgrist.com")
            );
        ensure!(
            !special && identity == owner && effective == Some(0),
            "a principal other than the current owner has effective destination access"
        );
        owner_seen = true;
    }
    ensure!(
        owner_seen,
        "current user does not have an independently observed owner grant"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owned_records_preserve_typed_fields_and_reject_invalid_rows() {
        let columns = json!({"columns": [{"id": "Value", "fields": {
            "type": "Any", "isFormula": false, "formula": ""
        }}]});
        let fields = json!({"Value": ["L", 9007199254740993_u64, null, {"text": "日本語"}]});
        let table = ObservedTable::parse(
            &columns,
            json!({"records": [
                {"id": 1, "fields": fields}
            ]}),
        )
        .unwrap();
        assert_eq!(serde_json::to_value(&table.rows[&1]).unwrap(), fields);
        for records in [
            json!({"records": [{"id": 1, "fields": {}}, {"id": 1, "fields": {}}]}),
            json!({"records": [{"id": 0, "fields": {}}]}),
            json!({"records": [{"id": 1, "fields": null}]}),
            json!({"records": [{"id": 1.5, "fields": {}}]}),
            json!({"records": null}),
        ] {
            assert!(ObservedTable::parse(&columns, records).is_err());
        }
    }

    #[test]
    fn inherited_and_anonymous_access_cannot_pass_owner_restriction() {
        let profile = json!({"id": 1});
        let private = json!({"users":[{"id":1,"access":"owners","parentAccess":null}],"maxInheritedRole":null});
        assert!(verify_owner_only(&profile, &private).is_ok());
        let inherited = json!({"users":[{"id":1,"access":"owners"},{"id":2,"access":null,"parentAccess":"owners"}],"maxInheritedRole":"viewers"});
        assert!(verify_owner_only(&profile, &inherited).is_err());
        let anonymous = json!({"users":[{"id":1,"access":"owners"},{"id":0,"access":"viewers","anonymous":true}],"maxInheritedRole":null});
        assert!(verify_owner_only(&profile, &anonymous).is_err());
        assert!(
            verify_owner_only(
                &profile,
                &json!({"personal":true,"users":[{"id":1,"access":"owners"}]})
            )
            .is_err()
        );
    }
}
