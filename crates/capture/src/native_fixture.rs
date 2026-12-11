//! Fixed authored native fixtures. Every write stays below a newly created child.

use crate::provision::{ParentPageGrant, rich, verify_ancestry};
use crate::source_journal::SourceJournal;
use crate::write_transport::{ApiReceipt, WriteTransport};
use crate::{NOTION_API_VERSION, NotionConnection, ProvisionFixtureRequest, uuid_id};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    str::FromStr,
};
use uncede_artifact::{
    BehaviorProfile, EvidenceOrigin, FORMAT_VERSION, ObjectStore, RecordRef, SourceScope,
    read_reference, write_reference,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeFixtureSchema {
    ProjectsPeople,
    CatalogOrdersLines,
}

impl FromStr for NativeFixtureSchema {
    type Err = String;
    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "projects_people" => Ok(Self::ProjectsPeople),
            "catalog_orders_lines" => Ok(Self::CatalogOrdersLines),
            _ => Err("select projects_people or catalog_orders_lines".into()),
        }
    }
}

impl NativeFixtureSchema {
    fn tables(self) -> &'static [&'static str] {
        match self {
            Self::ProjectsPeople => &["People", "Projects"],
            Self::CatalogOrdersLines => &["Products", "Lines", "Orders"],
        }
    }
    fn row_count(self) -> usize {
        match self {
            Self::ProjectsPeople => 31,
            Self::CatalogOrdersLines => 8,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeFixtureSource {
    pub database: String,
    pub data_source: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProvisionedNativeFixture {
    pub format_version: u32,
    pub kind: String,
    pub origin: EvidenceOrigin,
    pub behavior_profile: BehaviorProfile,
    pub run_id: String,
    pub authorized_parent: String,
    pub container_page: String,
    pub schema: NativeFixtureSchema,
    pub sources: BTreeMap<String, NativeFixtureSource>,
    pub pages: BTreeMap<String, RecordRef>,
    pub scope: SourceScope,
    pub observations: Vec<ApiReceipt>,
    pub limitations: Vec<String>,
}

impl ProvisionedNativeFixture {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.format_version == FORMAT_VERSION
                && self.kind == "notion_native_fixture"
                && self.behavior_profile == BehaviorProfile::RefListV1
                && uuid_id(&self.run_id)? == self.run_id
                && uuid_id(&self.authorized_parent)? == self.authorized_parent
                && uuid_id(&self.container_page)? == self.container_page
                && self.container_page != self.authorized_parent,
            "native fixture version, profile or created child identity is invalid"
        );
        let names: BTreeSet<_> = self.sources.keys().map(String::as_str).collect();
        ensure!(
            names == self.schema.tables().iter().copied().collect(),
            "native fixture table identities differ from its fixed schema"
        );
        let mut databases = BTreeSet::new();
        let mut sources = BTreeSet::new();
        for source in self.sources.values() {
            ensure!(
                uuid_id(&source.database)? == source.database
                    && uuid_id(&source.data_source)? == source.data_source
                    && databases.insert(&source.database)
                    && sources.insert(&source.data_source),
                "native fixture repeats a container or has noncanonical identities"
            );
        }
        ensure!(
            self.scope.data_sources.len() == sources.len()
                && self.scope.data_sources.iter().collect::<BTreeSet<_>>() == sources
                && self.scope.instance == format!("notion-native-fixture:{}", self.run_id)
                && self.pages.len() == self.schema.row_count(),
            "native fixture scope or row count changed"
        );
        let mut pages = BTreeSet::new();
        for page in self.pages.values() {
            ensure!(
                uuid_id(&page.id)? == page.id
                    && sources.contains(&page.data_source)
                    && pages.insert(&page.id),
                "native fixture page has a repeated or ungranted identity"
            );
        }
        Ok(())
    }

    pub(crate) fn verify(
        &self,
        journal: &SourceJournal,
        http: &mut WriteTransport<'_>,
    ) -> Result<()> {
        self.validate()?;
        verify_root(
            &self.authorized_parent,
            Some(&self.container_page),
            journal,
            http,
        )?;
        verify_child_parent(&self.container_page, &self.authorized_parent, journal, http)?;
        let bindings = self
            .sources
            .values()
            .map(|source| (source.database.clone(), Some(source.data_source.clone())))
            .collect();
        verify_ancestry(&self.container_page, &bindings, journal, http)?;
        Ok(())
    }
}

pub fn load_native_fixture(directory: impl AsRef<Path>) -> Result<ProvisionedNativeFixture> {
    let store = ObjectStore::new(directory);
    let root = read_reference(
        &store.root().join("native-fixture.ref"),
        "notion_native_fixture",
    )?;
    let fixture: ProvisionedNativeFixture = store.read_json(&root)?;
    fixture.validate()?;
    Ok(fixture)
}

pub fn provision_native_fixture(
    request: ProvisionFixtureRequest,
    schema: NativeFixtureSchema,
    connection: &NotionConnection,
) -> Result<ProvisionedNativeFixture> {
    provision(request, schema, connection, EvidenceOrigin::Native)
}

pub(crate) fn provision(
    request: ProvisionFixtureRequest,
    schema: NativeFixtureSchema,
    connection: &NotionConnection,
    origin: EvidenceOrigin,
) -> Result<ProvisionedNativeFixture> {
    let journal = SourceJournal::open(&request.output)?;
    journal.bind("operation", &"provision_native_fixture_v1")?;
    journal.bind("parent_page", &request.grant.parent_page)?;
    journal.bind("schema", &schema)?;
    journal.bind("origin", &origin)?;
    journal.bind("api_version", &NOTION_API_VERSION)?;
    if journal.get::<String>("run_id")?.is_none() {
        journal.set("run_id", &uuid::Uuid::new_v4().to_string())?;
    }
    let store = ObjectStore::new(&request.output);
    let mut http = WriteTransport::new(connection, request.bounds, store.clone(), &origin)?;
    let result = build(&journal, &mut http, &request.grant, schema, origin.clone());
    let observations = observations(&journal, &store, 0)?;
    let attempt = store.put_json(&json!({"format_version":FORMAT_VERSION,"kind":"notion_native_fixture_attempt",
        "origin":origin,"schema":schema,"complete":result.is_ok(),"observations":observations,
        "limitation":"Native request receipts are transformed JSON, not original channel bytes; ambiguous writes require manual reconciliation"}))?;
    write_reference(
        &request.output.join(format!("native-attempt-{attempt}.ref")),
        "notion_native_fixture_attempt",
        attempt.clone(),
    )?;
    if !request.output.join("native-attempt.ref").exists() {
        write_reference(
            &request.output.join("native-attempt.ref"),
            "notion_native_fixture_attempt",
            attempt,
        )?;
    }
    let mut fixture = result?;
    fixture.observations = observations;
    fixture.validate()?;
    if request.output.join("native-fixture.ref").exists() {
        let original = load_native_fixture(&request.output)?;
        // Revalidation adds evidence, never rewrites the original published fixture.
        fixture.observations = original.observations.clone();
        ensure!(
            serde_json::to_value(&fixture)? == serde_json::to_value(&original)?,
            "resumed native fixture differs from its immutable published identities or schema"
        );
        journal.set("complete", &true)?;
        return Ok(original);
    }
    let root = store.put_json(&fixture)?;
    write_reference(
        &request.output.join("native-fixture.ref"),
        "notion_native_fixture",
        root,
    )?;
    journal.set("complete", &true)?;
    Ok(fixture)
}

pub(crate) fn observations(
    journal: &SourceJournal,
    store: &ObjectStore,
    since: u64,
) -> Result<Vec<ApiReceipt>> {
    journal
        .receipts_since(since)?
        .iter()
        .map(|root| store.read_json(root).map_err(Into::into))
        .collect()
}

fn build(
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
    grant: &ParentPageGrant,
    schema: NativeFixtureSchema,
    origin: EvidenceOrigin,
) -> Result<ProvisionedNativeFixture> {
    let run_id = journal
        .get::<String>("run_id")?
        .context("fixture run identity absent")?;
    let child = create(
        journal,
        http,
        "container_page",
        "/v1/pages",
        json!({
        "parent":{"type":"page_id","page_id":grant.parent_page},
        "properties":{"title":{"type":"title","title":rich(&format!("Uncede native fixture {run_id}"))}}}),
        schema,
    )?;
    let mut fixture = ProvisionedNativeFixture {
        format_version: FORMAT_VERSION, kind: "notion_native_fixture".into(), origin,
        behavior_profile: BehaviorProfile::RefListV1, run_id: run_id.clone(), authorized_parent: grant.parent_page.clone(),
        container_page: child, schema, sources: BTreeMap::new(), pages: BTreeMap::new(),
        scope: SourceScope { instance: format!("notion-native-fixture:{run_id}"), data_sources: vec![] },
        observations: vec![], limitations: vec![
            "Authored disposable development data. No independent-user pilot or held-out generalization claim".into(),
            "Exclusive writes are assumed; Notion has no compare-and-swap operation".into(),
            "Original parent contents are read but never edited; only the exact created child and records receive writes".into(),
            "Retained JSON is transformed and provenance is a trusted assertion, not authenticated original channel bytes".into()],
    };
    match schema {
        NativeFixtureSchema::ProjectsPeople => {
            table(
                &mut fixture,
                journal,
                http,
                "People",
                json!({"Name":{"title":{}},"Code":{"rich_text":{}},
                "Active":{"checkbox":{}},"Score":{"number":{"format":"number"}}}),
            )?;
            let people = fixture.sources["People"].data_source.clone();
            table(
                &mut fixture,
                journal,
                http,
                "Projects",
                json!({"Name":{"title":{}},"Estimate":{"number":{"format":"number"}},
                "People":relation(&people),"Double":{"formula":{"expression":"prop(\"Estimate\") * 2"}}}),
            )?;
            for index in 0..27 {
                row(
                    &mut fixture,
                    journal,
                    http,
                    &format!("person_{index:02}"),
                    "People",
                    json!({
                    "Name":{"title":rich(if index < 2 { "Acme" } else { "Contributor" })},
                    "Code":{"rich_text":rich(&format!("person-{index:02}"))},"Active":{"checkbox":index % 2 == 0},
                    "Score":{"number": if index == 0 { Value::Null } else { json!(index) }}}),
                )?;
            }
            for size in [0, 1, 2, 26] {
                let targets: Vec<_> = (0..size)
                    .map(|index| json!({"id":fixture.pages[&format!("person_{index:02}")].id}))
                    .collect();
                row(
                    &mut fixture,
                    journal,
                    http,
                    &format!("project_{size:02}"),
                    "Projects",
                    json!({
                    "Name":{"title":rich(&format!("Project with {size} people"))},"Estimate":{"number":3},"People":{"relation":targets}}),
                )?;
            }
        }
        NativeFixtureSchema::CatalogOrdersLines => {
            table(
                &mut fixture,
                journal,
                http,
                "Products",
                json!({"Name":{"title":{}},"SKU":{"rich_text":{}},"Price":{"number":{"format":"number"}}}),
            )?;
            let products = fixture.sources["Products"].data_source.clone();
            table(
                &mut fixture,
                journal,
                http,
                "Lines",
                json!({"Name":{"title":{}},"Quantity":{"number":{"format":"number"}},
                "Product":relation(&products),"Double":{"formula":{"expression":"prop(\"Quantity\") * 2"}}}),
            )?;
            let lines = fixture.sources["Lines"].data_source.clone();
            table(
                &mut fixture,
                journal,
                http,
                "Orders",
                json!({"Name":{"title":{}},"Lines":relation(&lines),
                "Status":{"select":{"options":[{"name":"Open","color":"default"}]}}}),
            )?;
            for index in 0..3 {
                row(
                    &mut fixture,
                    journal,
                    http,
                    &format!("product_{index}"),
                    "Products",
                    json!({
                    "Name":{"title":rich("Shared product label")},"SKU":{"rich_text":rich(&format!("SKU-{index}"))},"Price":{"number": index + 1}}),
                )?;
            }
            for index in 0..3 {
                let product = fixture.pages[&format!("product_{}", index % 2)].id.clone();
                row(
                    &mut fixture,
                    journal,
                    http,
                    &format!("line_{index}"),
                    "Lines",
                    json!({
                    "Name":{"title":rich(&format!("Line {index}"))},"Quantity":{"number":index + 1},"Product":{"relation":[{"id":product}]}}),
                )?;
            }
            for size in [0, 3] {
                let targets: Vec<_> = (0..size)
                    .map(|index| json!({"id":fixture.pages[&format!("line_{index}")].id}))
                    .collect();
                row(
                    &mut fixture,
                    journal,
                    http,
                    &format!("order_{size}"),
                    "Orders",
                    json!({
                    "Name":{"title":rich(&format!("Order with {size} lines"))},"Lines":{"relation":targets},"Status":{"select":{"name":"Open"}}}),
                )?;
            }
        }
    }
    fixture.verify(journal, http)?;
    Ok(fixture)
}

fn relation(source: &str) -> Value {
    json!({"relation":{"data_source_id":source,"type":"single_property","single_property":{}}})
}

fn table(
    fixture: &mut ProvisionedNativeFixture,
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
    name: &str,
    properties: Value,
) -> Result<()> {
    let database = create(
        journal,
        http,
        &format!("db:{name}"),
        "/v1/databases",
        json!({
        "parent":{"type":"page_id","page_id":fixture.container_page},"title":rich(name),
        "initial_data_source":{"title":rich(name),"properties":properties}}),
        fixture.schema,
    )?;
    let source = journal
        .get::<String>(&format!("source:{name}"))?
        .context("created source identity absent")?;
    fixture.scope.data_sources.push(source.clone());
    fixture.sources.insert(
        name.into(),
        NativeFixtureSource {
            database,
            data_source: source,
        },
    );
    Ok(())
}

fn row(
    fixture: &mut ProvisionedNativeFixture,
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
    alias: &str,
    table: &str,
    properties: Value,
) -> Result<()> {
    let source = &fixture.sources[table].data_source;
    let id = create(
        journal,
        http,
        &format!("row:{alias}"),
        "/v1/pages",
        json!({
        "parent":{"type":"data_source_id","data_source_id":source},"properties":properties}),
        fixture.schema,
    )?;
    fixture.pages.insert(
        alias.into(),
        RecordRef {
            data_source: source.clone(),
            id,
        },
    );
    Ok(())
}

fn create(
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
    key: &str,
    path: &str,
    body: Value,
    schema: NativeFixtureSchema,
) -> Result<String> {
    http.validate_body(&body)?;
    journal.bind(&format!("create_body:{key}"), &body)?;
    verify_recorded(journal, http, schema)?;
    let pending = format!("pending_create:{key}");
    ensure!(
        !journal.get::<bool>(&pending)?.unwrap_or(false),
        "native fixture create outcome is ambiguous; manual reconciliation required before another write"
    );
    if let Some(id) = journal.get::<String>(key)? {
        let reply = http.request(
            journal,
            "native-created-object-resume",
            "GET",
            &format!("{path}/{id}"),
            BTreeMap::new(),
            None,
        )?;
        ensure!(
            reply.receipt.response.status == 200,
            "created fixture object is unavailable on resume"
        );
        validate_created(&reply.body, &body, path)?;
        return Ok(id);
    }
    journal.set(&pending, &true)?;
    let reply = http.request(
        journal,
        key,
        "POST",
        path,
        BTreeMap::new(),
        Some(body.clone()),
    )?;
    if matches!(
        reply.receipt.response.status,
        400 | 401 | 403 | 404 | 406 | 429
    ) {
        journal.set(&pending, &false)?;
    }
    ensure!(
        (200..300).contains(&reply.receipt.response.status),
        "native fixture creation failed; ambiguous writes are never repeated automatically"
    );
    let id = uuid_id(
        reply
            .body
            .get("id")
            .and_then(Value::as_str)
            .context("native fixture create identity absent")?,
    )?;
    // Save returned authority before any further network request.
    journal.set(key, &id)?;
    journal.set(
        &format!("create_response:{key}"),
        &reply.receipt.response.body,
    )?;
    validate_created(&reply.body, &body, path)?;
    journal.set(&pending, &false)?;
    verify_recorded(journal, http, schema)?;
    Ok(id)
}

fn validate_created(actual: &Value, request: &Value, path: &str) -> Result<()> {
    let object = if path == "/v1/databases" {
        "database"
    } else {
        "page"
    };
    ensure!(
        actual.get("object").and_then(Value::as_str) == Some(object)
            && actual.get("in_trash").and_then(Value::as_bool) != Some(true)
            && actual.get("archived").and_then(Value::as_bool) != Some(true),
        "created native object kind or availability changed"
    );
    let kind = request
        .pointer("/parent/type")
        .and_then(Value::as_str)
        .context("create parent type absent")?;
    ensure!(
        matches!(kind, "page_id" | "data_source_id")
            && actual.pointer("/parent/type").and_then(Value::as_str) == Some(kind)
            && request
                .pointer(&format!("/parent/{kind}"))
                .is_some_and(|parent| actual.pointer(&format!("/parent/{kind}")) == Some(parent)),
        "created native object has another parent"
    );
    Ok(())
}

fn verify_recorded(
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
    schema: NativeFixtureSchema,
) -> Result<()> {
    let parent = journal
        .get::<String>("parent_page")?
        .context("authorized parent absent")?;
    let child = journal.get::<String>("container_page")?;
    verify_root(&parent, child.as_deref(), journal, http)?;
    let Some(child) = child else {
        return Ok(());
    };
    verify_child_parent(&child, &parent, journal, http)?;
    let mut bindings = BTreeMap::new();
    for name in schema.tables() {
        let database = journal.get::<String>(&format!("db:{name}"))?;
        let source = journal.get::<String>(&format!("source:{name}"))?;
        if let Some(database) = database {
            ensure!(
                bindings.insert(database, source).is_none(),
                "native fixture databases overlap"
            );
        } else {
            ensure!(
                source.is_none(),
                "native data source lacks created container authority"
            );
        }
    }
    let verified = verify_ancestry(&child, &bindings, journal, http)?;
    for name in schema.tables() {
        if let Some(database) = journal.get::<String>(&format!("db:{name}"))? {
            journal.bind(&format!("source:{name}"), &verified[&database])?;
        }
    }
    Ok(())
}

fn available_page(body: &Value, page: &str) -> bool {
    body.get("object").and_then(Value::as_str) == Some("page")
        && body.get("id").and_then(Value::as_str) == Some(page)
        && body.get("in_trash").and_then(Value::as_bool) != Some(true)
        && body.get("archived").and_then(Value::as_bool) != Some(true)
}

fn verify_child_parent(
    child: &str,
    parent: &str,
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
) -> Result<()> {
    let reply = http.request(
        journal,
        "native-child-parent",
        "GET",
        &format!("/v1/pages/{child}"),
        BTreeMap::new(),
        None,
    )?;
    ensure!(
        reply.receipt.response.status == 200
            && available_page(&reply.body, child)
            && reply.body.pointer("/parent/type").and_then(Value::as_str) == Some("page_id")
            && reply
                .body
                .pointer("/parent/page_id")
                .and_then(Value::as_str)
                == Some(parent),
        "created native child moved outside its authorized parent"
    );
    Ok(())
}

fn verify_root(
    parent: &str,
    child: Option<&str>,
    journal: &SourceJournal,
    http: &mut WriteTransport<'_>,
) -> Result<()> {
    let page = http.request(
        journal,
        "native-authorized-parent",
        "GET",
        &format!("/v1/pages/{parent}"),
        BTreeMap::new(),
        None,
    )?;
    ensure!(
        page.receipt.response.status == 200 && available_page(&page.body, parent),
        "authorized native parent unavailable"
    );
    let blocks = http.request(
        journal,
        "native-parent-contents",
        "GET",
        &format!("/v1/blocks/{parent}/children"),
        BTreeMap::from([("page_size".into(), vec!["100".into()])]),
        None,
    )?;
    ensure!(
        blocks.receipt.response.status == 200
            && blocks.body.get("object").and_then(Value::as_str) == Some("list")
            && blocks.body.get("has_more").and_then(Value::as_bool) == Some(false),
        "authorized native parent contents are not completely visible within the bound"
    );
    let rows = blocks
        .body
        .get("results")
        .and_then(Value::as_array)
        .context("authorized parent contents absent")?;
    ensure!(
        rows.len() <= 100,
        "native parent inventory exceeds its requested bound"
    );
    let mut ids = BTreeSet::new();
    for row in rows {
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .context("parent child identity absent")?;
        ensure!(
            uuid_id(id)? == id && ids.insert(id),
            "parent repeats a child or contains an invalid identity"
        );
    }
    if let Some(child) = child {
        ensure!(
            rows.iter()
                .any(|row| row.get("id").and_then(Value::as_str) == Some(child)
                    && row.get("type").and_then(Value::as_str) == Some("child_page")),
            "created child is missing from the authorized parent"
        );
    }
    Ok(())
}
