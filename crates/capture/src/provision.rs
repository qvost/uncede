use crate::{CaptureBounds, NOTION_API_VERSION, NotionConnection, uuid_id};
use crate::{source_journal::SourceJournal, write_transport::WriteTransport};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use uncede_artifact::{EvidenceOrigin, ObjectStore, SourceScope, read_reference, write_reference};

/// Explicit authority to create a new fake fixture beneath one otherwise empty page.
/// Default empty paragraph placeholders are left intact. Text, icons, custom
/// colors, nested blocks and unknown paragraph payloads do not count as empty.
#[derive(Clone, Debug)]
pub struct ParentPageGrant {
    pub(crate) parent_page: String,
}

impl ParentPageGrant {
    pub fn authorize(page_url_or_id: &str, exclusive_disposable: bool) -> Result<Self> {
        ensure!(
            exclusive_disposable,
            "explicit exclusive authority for an empty disposable Notion parent page is required"
        );
        let candidate = if let Ok(url) = url::Url::parse(page_url_or_id) {
            let host = url.host_str().context("parent page URL has no host")?;
            ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && (matches!(host, "notion.com" | "www.notion.com" | "app.notion.com")
                        || host == "notion.so"
                        || host.ends_with(".notion.so")
                        || host == "notion.site"
                        || host.ends_with(".notion.site")),
                "parent URL must be an HTTPS Notion page URL without credentials"
            );
            let tail = url
                .path_segments()
                .and_then(|mut values| values.next_back())
                .context("parent URL has no page identity")?;
            if uuid_id(tail).is_ok() {
                tail.to_owned()
            } else {
                ensure!(
                    tail.is_ascii() && tail.len() >= 32,
                    "parent URL has no UUID page identity"
                );
                tail[tail.len() - 32..].to_owned()
            }
        } else {
            page_url_or_id.to_owned()
        };
        Ok(Self {
            parent_page: uuid_id(&candidate)?,
        })
    }

    pub fn parent_page(&self) -> &str {
        &self.parent_page
    }
}

pub struct ProvisionFixtureRequest {
    pub grant: ParentPageGrant,
    pub output: PathBuf,
    pub bounds: CaptureBounds,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProvisionedFixture {
    pub format_version: u32,
    pub origin: EvidenceOrigin,
    pub run_id: String,
    pub parent_page: String,
    pub customers_database: String,
    pub customers_data_source: String,
    pub tasks_database: String,
    pub tasks_data_source: String,
    pub pages: BTreeMap<String, String>,
    pub scope: SourceScope,
    pub limitations: Vec<String>,
}

pub fn load_provisioned_fixture(output: impl AsRef<Path>) -> Result<ProvisionedFixture> {
    let store = ObjectStore::new(output);
    let digest = read_reference(&store.root().join("fixture.ref"), "notion_fixture")?;
    Ok(store.read_json(&digest)?)
}

/// Create the fixture with durable create intents. An ambiguous create stops safely.
pub fn provision_customers_tasks(
    request: ProvisionFixtureRequest,
    connection: &NotionConnection,
) -> Result<ProvisionedFixture> {
    provision(request, connection, EvidenceOrigin::Native)
}

pub(crate) fn provision(
    request: ProvisionFixtureRequest,
    connection: &NotionConnection,
    origin: EvidenceOrigin,
) -> Result<ProvisionedFixture> {
    let journal = SourceJournal::open(&request.output)?;
    journal.bind("operation", &"provision_customers_tasks_v1")?;
    journal.bind("parent_page", &request.grant.parent_page)?;
    journal.bind("api_version", &NOTION_API_VERSION)?;
    journal.bind("origin", &origin)?;
    let run_id = if let Some(value) = journal.get::<String>("run_id")? {
        value
    } else {
        let value = uuid::Uuid::new_v4().to_string();
        journal.set("run_id", &value)?;
        value
    };
    let store = ObjectStore::new(&request.output);
    let mut http = WriteTransport::new(connection, request.bounds, store.clone(), &origin)?;
    verify_recorded_ancestry(&journal, &mut http)?;
    let customer_schema =
        json!({"Name":{"title":{}}, "Code":{"rich_text":{}}, "Active":{"checkbox":{}}});
    let customers_database = create(
        &journal,
        &mut http,
        "customers_database",
        "/v1/databases",
        json!({
        "parent":{"type":"page_id","page_id":request.grant.parent_page}, "title":rich("Customers"),
        "initial_data_source":{"title":rich("Customers"),"properties":customer_schema}}),
    )?;
    let customers_data_source = source_id(
        &journal,
        &mut http,
        "customers_data_source",
        &customers_database,
    )?;
    let task_schema = json!({"Name":{"title":{}},"Estimate":{"number":{"format":"number"}},
        "Customer":{"relation":{"data_source_id":customers_data_source,"type":"single_property","single_property":{}}},
        "Double":{"formula":{"expression":"prop(\"Estimate\") * 2"}}});
    let tasks_database = create(
        &journal,
        &mut http,
        "tasks_database",
        "/v1/databases",
        json!({
        "parent":{"type":"page_id","page_id":request.grant.parent_page},"title":rich("Tasks"),
        "initial_data_source":{"title":rich("Tasks"),"properties":task_schema}}),
    )?;
    let tasks_data_source = source_id(&journal, &mut http, "tasks_data_source", &tasks_database)?;
    let c1 = create(
        &journal,
        &mut http,
        "C1",
        "/v1/pages",
        json!({"parent":{"type":"data_source_id","data_source_id":customers_data_source},
        "properties":{"Name":{"title":rich("Acme")},"Code":{"rich_text":rich("north")},"Active":{"checkbox":true}}}),
    )?;
    let c2 = create(
        &journal,
        &mut http,
        "C2",
        "/v1/pages",
        json!({"parent":{"type":"data_source_id","data_source_id":customers_data_source},
        "properties":{"Name":{"title":rich("Acme")},"Code":{"rich_text":rich("south")},"Active":{"checkbox":false}}}),
    )?;
    let t1 = create(
        &journal,
        &mut http,
        "T1",
        "/v1/pages",
        json!({"parent":{"type":"data_source_id","data_source_id":tasks_data_source},
        "properties":{"Name":{"title":rich("Prepare estimate")},"Estimate":{"number":3},"Customer":{"relation":[{"id":c2}]}}}),
    )?;
    let fixture = ProvisionedFixture { format_version: 1, origin, run_id: run_id.clone(), parent_page: request.grant.parent_page,
        customers_database, customers_data_source: customers_data_source.clone(), tasks_database, tasks_data_source: tasks_data_source.clone(),
        pages: BTreeMap::from([("C1".into(), c1), ("C2".into(), c2), ("T1".into(), t1)]),
        scope: SourceScope { instance: format!("notion-disposable-fixture:{run_id}"), data_sources: vec![customers_data_source, tasks_data_source] },
        limitations: vec!["Explicitly disposable fake data under the named parent page; source sharing is not reconstructed".into(),
            "Relation cardinality limit is response-only in this API; the fixture creates a one-way relation with one observed target".into(),
            "Native API compatibility requires a successful controlled account run; local protocol tests do not establish it".into()] };
    verify_fixture_ancestry(&fixture, &journal, &mut http)?;
    let root = store.put_json(&fixture)?;
    write_reference(&request.output.join("fixture.ref"), "notion_fixture", root)?;
    journal.set("complete", &true)?;
    Ok(fixture)
}

fn create(
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
    key: &str,
    path: &str,
    body: Value,
) -> Result<String> {
    http.validate_body(&body)?;
    let binding = format!("create_body:{key}");
    journal.bind(&binding, &body)?;
    // A stored ID is not current authority. Recheck the complete recorded chain.
    verify_recorded_ancestry(journal, http)?;
    if let Some(id) = journal.get::<String>(key)? {
        return Ok(id);
    }
    let pending = format!("pending_create:{key}");
    ensure!(
        !journal.get::<bool>(&pending)?.unwrap_or(false),
        "create outcome for {key} is ambiguous; inspect retained receipt and reconcile manually, never create again blindly"
    );
    journal.set(&pending, &true)?;
    let reply = http.request(journal, key, "POST", path, BTreeMap::new(), Some(body))?;
    if matches!(
        reply.receipt.response.status,
        400 | 401 | 403 | 404 | 406 | 429
    ) {
        journal.set(&pending, &false)?;
    }
    ensure!(
        (200..300).contains(&reply.receipt.response.status),
        "Notion fixture create failed with HTTP {}; any ambiguous intent remains stopped",
        reply.receipt.response.status
    );
    let id = uuid_id(
        reply
            .body
            .get("id")
            .and_then(Value::as_str)
            .context("create response omitted its authoritative ID; inspect durable intent")?,
    )?;
    // Persist the returned identity before any further network request.
    journal.set(key, &id)?;
    journal.set(
        &format!("create_response:{key}"),
        &reply.receipt.response.body,
    )?;
    if path == "/v1/databases" {
        let sources = reply
            .body
            .get("data_sources")
            .and_then(Value::as_array)
            .context(
                "created database response omitted its initial source; stop for reconciliation",
            )?;
        ensure!(
            sources.len() == 1,
            "created database has an unexpected source inventory; stop for reconciliation"
        );
        let source = uuid_id(
            sources[0]
                .get("id")
                .and_then(Value::as_str)
                .context("created data source identity absent")?,
        )?;
        let source_key = match key {
            "customers_database" => "customers_data_source",
            "tasks_database" => "tasks_data_source",
            _ => anyhow::bail!("unrecognized fixture database"),
        };
        journal.set(source_key, &source)?;
    }
    journal.set(&pending, &false)?;
    Ok(id)
}

fn source_id(
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
    key: &str,
    database: &str,
) -> Result<String> {
    ensure!(
        uuid_id(database)? == database,
        "recorded database identity is not canonical"
    );
    verify_recorded_ancestry(journal, http)?;
    journal
        .get::<String>(key)?
        .context("verified created data source identity absent")
}

fn verify_recorded_ancestry(journal: &SourceJournal, http: &mut WriteTransport<'_>) -> Result<()> {
    let parent = journal
        .get::<String>("parent_page")?
        .context("fixture journal lacks its authorized parent")?;
    let mut bindings = BTreeMap::new();
    for (database_key, source_key) in [
        ("customers_database", "customers_data_source"),
        ("tasks_database", "tasks_data_source"),
    ] {
        let database = journal.get::<String>(database_key)?;
        let source = journal.get::<String>(source_key)?;
        if let Some(database) = database {
            ensure!(
                bindings.insert(database, source).is_none(),
                "recorded fixture databases overlap"
            );
        } else {
            ensure!(
                source.is_none(),
                "recorded data source has no created database authority"
            );
        }
    }
    let verified = verify_ancestry(&parent, &bindings, journal, http)?;
    // This also recovers a known database's initial source after a local crash,
    // using reads only and without repeating the database creation request.
    for (database_key, source_key) in [
        ("customers_database", "customers_data_source"),
        ("tasks_database", "tasks_data_source"),
    ] {
        if let Some(database) = journal.get::<String>(database_key)? {
            journal.bind(source_key, &verified[&database])?;
        }
    }
    Ok(())
}

pub(crate) fn verify_fixture_ancestry(
    fixture: &ProvisionedFixture,
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
) -> Result<()> {
    ensure!(
        fixture.customers_database != fixture.tasks_database
            && fixture.customers_data_source != fixture.tasks_data_source,
        "fixture containers overlap"
    );
    let bindings = BTreeMap::from([
        (
            fixture.customers_database.clone(),
            Some(fixture.customers_data_source.clone()),
        ),
        (
            fixture.tasks_database.clone(),
            Some(fixture.tasks_data_source.clone()),
        ),
    ]);
    verify_ancestry(&fixture.parent_page, &bindings, journal, http)?;
    Ok(())
}

pub(crate) fn verify_ancestry(
    parent: &str,
    bindings: &BTreeMap<String, Option<String>>,
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
) -> Result<BTreeMap<String, String>> {
    ensure!(
        uuid_id(parent)? == parent,
        "authorized parent identity is not canonical"
    );
    for (database, source) in bindings {
        ensure!(
            uuid_id(database)? == *database,
            "recorded database identity is not canonical"
        );
        if let Some(source) = source {
            ensure!(
                uuid_id(source)? == *source,
                "recorded data-source identity is not canonical"
            );
        }
    }
    let page = http.request(
        journal,
        "ancestry-parent",
        "GET",
        &format!("/v1/pages/{parent}"),
        BTreeMap::new(),
        None,
    )?;
    ensure!(
        page.receipt.response.status == 200
            && page.body.get("object").and_then(Value::as_str) == Some("page")
            && page.body.get("id").and_then(Value::as_str) == Some(parent)
            && page.body.get("in_trash").and_then(Value::as_bool) != Some(true)
            && page.body.get("archived").and_then(Value::as_bool) != Some(true),
        "authorized disposable parent is unavailable or has another identity"
    );
    let children = http.request(
        journal,
        "ancestry-children",
        "GET",
        &format!("/v1/blocks/{parent}/children"),
        BTreeMap::from([("page_size".into(), vec!["100".into()])]),
        None,
    )?;
    ensure!(
        children.receipt.response.status == 200
            && children.body.get("object").and_then(Value::as_str) == Some("list")
            && children.body.get("has_more").and_then(Value::as_bool) == Some(false),
        "authorized parent child inventory is incomplete"
    );
    let mut observed = BTreeSet::new();
    let mut child_ids = BTreeSet::new();
    for child in children
        .body
        .get("results")
        .and_then(Value::as_array)
        .context("authorized parent child inventory absent")?
    {
        let id = uuid_id(
            child
                .get("id")
                .and_then(Value::as_str)
                .context("parent child identity absent")?,
        )?;
        ensure!(
            child_ids.insert(id.clone()),
            "authorized parent repeats a child identity"
        );
        if child.get("type").and_then(Value::as_str) == Some("paragraph") {
            ensure!(
                empty_default_paragraph(child, parent),
                "authorized parent contains meaningful, nested or unrecognized paragraph content"
            );
            continue;
        }
        ensure!(
            child.get("type").and_then(Value::as_str) == Some("child_database")
                && observed.insert(id),
            "parent contains another child kind or a duplicate child"
        );
    }
    let expected: BTreeSet<_> = bindings.keys().cloned().collect();
    ensure!(
        observed == expected,
        "authorized parent child inventory differs from the exact recorded databases; a database may have moved or disappeared"
    );
    let mut verified = BTreeMap::new();
    let mut source_ids = BTreeSet::new();
    for (database, recorded_source) in bindings {
        let reply = http.request(
            journal,
            "ancestry-database",
            "GET",
            &format!("/v1/databases/{database}"),
            BTreeMap::new(),
            None,
        )?;
        ensure!(
            reply.receipt.response.status == 200
                && reply.body.get("object").and_then(Value::as_str) == Some("database")
                && reply.body.get("id").and_then(Value::as_str) == Some(database)
                && reply.body.pointer("/parent/type").and_then(Value::as_str) == Some("page_id")
                && reply
                    .body
                    .pointer("/parent/page_id")
                    .and_then(Value::as_str)
                    == Some(parent)
                && reply.body.get("archived").and_then(Value::as_bool) != Some(true)
                && reply.body.get("in_trash").and_then(Value::as_bool) != Some(true),
            "recorded database is unavailable or no longer belongs to the authorized parent"
        );
        let sources = reply
            .body
            .get("data_sources")
            .and_then(Value::as_array)
            .context("recorded database source inventory absent")?;
        ensure!(
            sources.len() == 1,
            "recorded database has a changed source inventory"
        );
        let source = uuid_id(
            sources[0]
                .get("id")
                .and_then(Value::as_str)
                .context("recorded database source ID absent")?,
        )?;
        ensure!(
            recorded_source.as_ref().is_none_or(|id| id == &source)
                && source_ids.insert(source.clone()),
            "recorded database has a different or overlapping data source"
        );
        let schema = http.request(
            journal,
            "ancestry-data-source",
            "GET",
            &format!("/v1/data_sources/{source}"),
            BTreeMap::new(),
            None,
        )?;
        ensure!(
            schema.receipt.response.status == 200
                && schema.body.get("object").and_then(Value::as_str) == Some("data_source")
                && schema.body.get("id").and_then(Value::as_str) == Some(source.as_str())
                && schema.body.pointer("/parent/type").and_then(Value::as_str)
                    == Some("database_id")
                && schema
                    .body
                    .pointer("/parent/database_id")
                    .and_then(Value::as_str)
                    == Some(database)
                && schema.body.get("archived").and_then(Value::as_bool) != Some(true)
                && schema.body.get("in_trash").and_then(Value::as_bool) != Some(true),
            "recorded data source is unavailable or belongs to another database"
        );
        verified.insert(database.clone(), source);
    }
    Ok(verified)
}

fn empty_default_paragraph(block: &Value, parent: &str) -> bool {
    let Some(fields) = block.as_object() else {
        return false;
    };
    let Some(paragraph) = block.get("paragraph").and_then(Value::as_object) else {
        return false;
    };
    fields.keys().all(|key| {
        matches!(
            key.as_str(),
            "object"
                | "id"
                | "parent"
                | "type"
                | "paragraph"
                | "created_by"
                | "created_time"
                | "last_edited_by"
                | "last_edited_time"
                | "has_children"
                | "in_trash"
                | "archived"
        )
    }) && block.get("object").and_then(Value::as_str) == Some("block")
        && block.get("has_children").and_then(Value::as_bool) == Some(false)
        && block.get("in_trash").and_then(Value::as_bool) != Some(true)
        && block.get("archived").and_then(Value::as_bool) != Some(true)
        && block.pointer("/parent/type").and_then(Value::as_str) == Some("page_id")
        && block.pointer("/parent/page_id").and_then(Value::as_str) == Some(parent)
        && paragraph
            .keys()
            .all(|key| matches!(key.as_str(), "rich_text" | "color" | "icon"))
        && paragraph
            .get("rich_text")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        && paragraph
            .get("color")
            .is_none_or(|value| value.as_str() == Some("default"))
        && paragraph.get("icon").is_none_or(Value::is_null)
}

pub(crate) fn rich(value: &str) -> Value {
    json!([{"type":"text","text":{"content":value}}])
}
