//! Native source observations from an explicitly disposable, exclusively owned fixture.
//! This module collects responses. It does not evaluate formulas or supply answers.

use crate::native_fixture::{ProvisionedNativeFixture, load_native_fixture};
use crate::provision::{
    ProvisionedFixture, load_provisioned_fixture, rich, verify_fixture_ancestry,
};
use crate::source_journal::SourceJournal;
use crate::write_transport::WriteTransport;
use crate::{
    CaptureBounds, NOTION_API_VERSION, NotionConnection, SealedCapture, uuid_id, valid_property_id,
    validate_capture,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use uncede_artifact::{
    BehaviorContract, BehaviorProfile, Digest, Edit, EvidenceOrigin, FORMAT_VERSION, ObjectStore,
    ObservationKind, ObservationReceipt, Query, RecordRef, Scenario, SourceTraceEvidence,
    TraceStep, write_reference,
};

#[path = "source_inventory.rs"]
mod inventory;

/// This grant is available only for the exact fixture created by this collector.
/// Original workspaces and arbitrary captured pages are never admitted for edits.
#[derive(Debug)]
pub struct DisposableSourceSession {
    fixture: FixtureAuthority,
    setup_directory: PathBuf,
    capture: Digest,
}

#[derive(Clone, Debug)]
enum FixtureAuthority {
    Legacy(ProvisionedFixture),
    Native(ProvisionedNativeFixture),
}

impl FixtureAuthority {
    fn origin(&self) -> &EvidenceOrigin {
        match self {
            Self::Legacy(f) => &f.origin,
            Self::Native(f) => &f.origin,
        }
    }
    fn run_id(&self) -> &str {
        match self {
            Self::Legacy(f) => &f.run_id,
            Self::Native(f) => &f.run_id,
        }
    }
    fn profile(&self) -> BehaviorProfile {
        match self {
            Self::Legacy(_) => BehaviorProfile::LegacyV0,
            Self::Native(f) => f.behavior_profile,
        }
    }
    fn scope(&self) -> &uncede_artifact::SourceScope {
        match self {
            Self::Legacy(f) => &f.scope,
            Self::Native(f) => &f.scope,
        }
    }
}

impl DisposableSourceSession {
    pub fn authorize_fixture(
        setup_directory: impl AsRef<Path>,
        capture: &SealedCapture,
        exclusive_write_authority: bool,
    ) -> Result<Self> {
        Self::authorize(
            setup_directory.as_ref(),
            capture,
            exclusive_write_authority,
            EvidenceOrigin::Native,
        )
    }

    fn authorize(
        directory: &Path,
        capture: &SealedCapture,
        exclusive: bool,
        origin: EvidenceOrigin,
    ) -> Result<Self> {
        ensure!(
            exclusive,
            "exclusive write authority for this disposable fixture is required; Notion offers no compare-and-swap guarantee"
        );
        validate_capture(capture)?;
        let fixture = if directory.join("native-fixture.ref").exists() {
            FixtureAuthority::Native(load_native_fixture(directory)?)
        } else {
            FixtureAuthority::Legacy(load_provisioned_fixture(directory)?)
        };
        ensure!(
            matches!(
                &fixture,
                FixtureAuthority::Native(_)
                    | FixtureAuthority::Legacy(ProvisionedFixture {
                        format_version: FORMAT_VERSION,
                        ..
                    })
            ) && fixture.origin() == &origin
                && capture.manifest.origin == origin,
            "source edit grant requires matching collector fixture and capture provenance"
        );
        let expected: BTreeSet<_> = fixture.scope().data_sources.iter().collect();
        let actual: BTreeSet<_> = capture.manifest.scope.data_sources.iter().collect();
        ensure!(
            expected == actual
                && expected.len() == fixture.scope().data_sources.len()
                && actual.len() == capture.manifest.scope.data_sources.len(),
            "source edit grant must match exactly the created fixture data sources"
        );
        let mut model = match fixture.profile() {
            BehaviorProfile::LegacyV0 => CapturedFixture::read(capture)?,
            profile => CapturedFixture::read_with_profile(capture, profile)?,
        };
        model.bind_authority(&fixture)?;
        Ok(Self {
            fixture,
            setup_directory: directory.into(),
            capture: capture.root.clone(),
        })
    }
}

pub struct RecordSourceTracesRequest<'a> {
    pub capture: &'a SealedCapture,
    pub contract: &'a BehaviorContract,
    pub session: &'a DisposableSourceSession,
    pub output: PathBuf,
    pub bounds: CaptureBounds,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceFailure {
    pub obligation: String,
    pub reason: String,
    pub restoration_verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedSourceTraces {
    pub format_version: u32,
    pub capture: Digest,
    pub contract: Digest,
    pub traces: Vec<Digest>,
    pub failures: Vec<TraceFailure>,
    pub restoration_verified: bool,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<Digest>,
}

#[derive(Serialize, Deserialize)]
struct SourceAttempt {
    format_version: u32,
    kind: String,
    origin: EvidenceOrigin,
    capture: Digest,
    contract: Digest,
    obligation: String,
    restoration_verified: bool,
    execution_complete: bool,
    observations: Vec<crate::SourceRequestReceipt>,
    limitation: String,
}

/// Execute only declared steps, retain actual native replies, and restore edits.
/// An interrupted or ambiguous write deliberately blocks replay in this journal.
pub fn record_source_traces(
    request: RecordSourceTracesRequest<'_>,
    connection: &NotionConnection,
) -> Result<RecordedSourceTraces> {
    record(request, connection, EvidenceOrigin::Native)
}

pub(crate) fn record(
    request: RecordSourceTracesRequest<'_>,
    connection: &NotionConnection,
    origin: EvidenceOrigin,
) -> Result<RecordedSourceTraces> {
    ensure!(
        request.capture.root == request.session.capture
            && request.capture.manifest.origin == origin
            && request.session.fixture.origin() == &origin
            && request.contract.behavior_profile == request.session.fixture.profile(),
        "trace session is bound to another capture or provenance"
    );
    validate_capture(request.capture)?;
    ensure!(
        request.contract.format_version == FORMAT_VERSION
            && request.contract.capture == request.capture.root,
        "frozen behavior contract does not belong to this capture"
    );
    let mut model =
        CapturedFixture::read_with_profile(request.capture, request.contract.behavior_profile)?;
    model.bind_authority(&request.session.fixture)?;
    let mut obligations = Vec::new();
    let mut ids = BTreeSet::new();
    for obligation in &request.contract.obligations {
        ensure!(
            !obligation.id.is_empty() && ids.insert(&obligation.id),
            "duplicate or empty contract obligation identity"
        );
        if let Scenario::EditTrace { steps } = &obligation.scenario {
            ensure!(
                !steps.is_empty() && steps.len() <= 128,
                "source trace must contain 1..=128 declared steps"
            );
            let mut queries = 0;
            for step in steps {
                model.validate_step(step)?;
                if matches!(step, TraceStep::Query { .. }) {
                    queries += 1;
                }
            }
            ensure!(
                queries != 0,
                "source trace must retain at least one native query"
            );
            obligations.push((obligation.id.as_str(), steps.as_slice()));
        }
    }
    ensure!(
        !obligations.is_empty() && obligations.len() <= 64,
        "source recording accepts 1..=64 frozen edit obligations"
    );
    // Serialize all fixture mutation sessions, including ones using other output directories.
    let setup = SourceJournal::open(&request.session.setup_directory)?;
    ensure!(
        setup.get::<bool>("complete")? == Some(true),
        "fixture provisioning has not completed"
    );
    ensure!(
        request.output != request.session.setup_directory,
        "trace journal must be separate from fixture setup journal"
    );
    let journal = SourceJournal::open(&request.output)?;
    let store = ObjectStore::new(&request.output);
    let mut http = WriteTransport::new(connection, request.bounds, store.clone(), &origin)?
        .with_profile(request.contract.behavior_profile);
    http.validate_body(&serde_json::to_value(request.contract)?)?;
    let contract_root = store.put_json(request.contract)?;
    journal.bind("operation", &"record_source_traces_v1")?;
    journal.bind("capture", &request.capture.root)?;
    journal.bind("contract", &contract_root)?;
    journal.bind("fixture_run", &request.session.fixture.run_id())?;
    journal.bind("origin", &origin)?;
    ensure!(
        journal
            .get::<Option<ActiveTrace>>("active_trace")?
            .flatten()
            .is_none(),
        "an interrupted source trace requires manual reconciliation; inspect source-write.sqlite and retained receipts before any further edits"
    );
    let mut expected = journal
        .get::<BTreeMap<String, Value>>("restored_pages")?
        .unwrap_or_else(|| model.pages.clone());
    // This checks exact scope, all captured properties and current page edit markers.
    preflight(&model, &mut http, &journal, &expected, true)?;
    let mut result = RecordedSourceTraces {
        format_version: FORMAT_VERSION,
        capture: request.capture.root.clone(),
        contract: contract_root,
        traces: vec![],
        failures: vec![],
        restoration_verified: true,
        complete: false,
        attempts: vec![],
    };
    for (obligation, steps) in obligations {
        let key = format!("completed:{}", Digest::of(obligation.as_bytes()));
        if let Some(digest) = journal.get::<Digest>(&key)? {
            let retained: SourceTraceEvidence = store.read_json(&digest)?;
            ensure!(
                retained.capture == request.capture.root
                    && retained
                        .contract
                        .as_ref()
                        .is_none_or(|root| root == &result.contract)
                    && (request.contract.behavior_profile.is_legacy()
                        || retained.contract.as_ref() == Some(&result.contract))
                    && retained.obligation == obligation
                    && retained.steps == steps
                    && retained.origin == origin,
                "retained completed trace dependency mismatch"
            );
            result.traces.push(digest);
            if !request.contract.behavior_profile.is_legacy() {
                let root = journal
                    .get::<Digest>(&format!("attempt:{key}"))?
                    .context("completed v1 trace lacks its restoration evidence")?;
                let proof: SourceAttempt = store.read_json(&root)?;
                ensure!(
                    proof.capture == request.capture.root
                        && proof.contract == result.contract
                        && proof.obligation == obligation
                        && proof.restoration_verified
                        && proof.execution_complete
                        && proof.origin == origin,
                    "completed native source attempt binding mismatch"
                );
                result.attempts.push(root);
            }
            continue;
        }
        let mut active = ActiveTrace {
            obligation: obligation.into(),
            pending_patch: false,
            originals: BTreeMap::new(),
            expected: expected.clone(),
            relations: model.relations(),
        };
        journal.set("active_trace", &Some(&active))?;
        let since = journal.count()?;
        let execution = execute_trace(&model, &mut http, &journal, &mut active, obligation, steps);
        let restoration = if active.pending_patch {
            Err(anyhow::anyhow!(
                "source write outcome is ambiguous; automatic restoration would risk overwriting concurrent work"
            ))
        } else {
            restore_trace(&model, &mut http, &journal, &mut active)
        };
        let restored = restoration.is_ok();
        if !request.contract.behavior_profile.is_legacy() {
            let proof = SourceAttempt { format_version: FORMAT_VERSION, kind: "notion_source_attempt".into(), origin: origin.clone(),
                capture: request.capture.root.clone(), contract: result.contract.clone(), obligation: obligation.into(),
                restoration_verified: restored, execution_complete: execution.is_ok(),
                observations: crate::native_fixture::observations(&journal, &store, since)?,
                limitation: "Actual transformed request/response receipts. Exclusive source authority is assumed and original native channel byte equality is not claimed".into() };
            let root = store.put_json(&proof)?;
            journal.set(&format!("attempt:{key}"), &root)?;
            result.attempts.push(root);
        }
        if restored {
            expected = active.expected.clone();
            journal.set("restored_pages", &expected)?;
            journal.set("active_trace", &Option::<ActiveTrace>::None)?;
        }
        match (execution, restoration) {
            (Ok(observations), Ok(())) => {
                let trace = SourceTraceEvidence { format_version: FORMAT_VERSION, capture: request.capture.root.clone(),
                    contract: (!request.contract.behavior_profile.is_legacy()).then(|| result.contract.clone()),
                    origin: origin.clone(), obligation: obligation.into(), steps: steps.to_vec(), observations,
                    assumptions: vec![
                        "The caller grants exclusive writes to the exact collector-created disposable fixture".into(),
                        "Notion has no documented compare-and-swap operation; guarded repeated reads detect some concurrent changes but cannot eliminate races".into(),
                        if origin == EvidenceOrigin::Native {
                            "Only actual Notion API replies to frozen declared steps are retained; no formula evaluator or expected answers are supplied".into()
                        } else {
                            "Synthetic loopback protocol responses only; this trace is not native evidence".into()
                        },
                        "Collector provenance is a trusted input assertion, not cryptographic authentication of the service".into(),
                        format!("Requests use Notion-Version {NOTION_API_VERSION}; complete restoration was re-read before admission"),
                    ] };
                let digest = store.put_json(&trace)?;
                let name = format!("trace-{}.ref", Digest::of(obligation.as_bytes()));
                write_reference(&request.output.join(name), "source_trace", digest.clone())?;
                journal.set(&key, &digest)?;
                result.traces.push(digest);
            }
            (execution, restoration) => {
                let reason = match (execution.err(), restoration.err()) {
                    (Some(error), Some(restore)) => {
                        format!("{error}; restoration stopped: {restore}")
                    }
                    (Some(error), None) => error.to_string(),
                    (None, Some(restore)) => format!(
                        "trace observations not admitted because restoration stopped: {restore}"
                    ),
                    (None, None) => unreachable!(),
                };
                result.failures.push(TraceFailure {
                    obligation: obligation.into(),
                    reason,
                    restoration_verified: restored,
                });
                result.restoration_verified &= restored;
                // A failed trace is never admitted. Stop the bounded session at the first failure.
                break;
            }
        }
    }
    result.complete = result.failures.is_empty();
    let digest = store.put_json(&result)?;
    journal.set("latest_result", &digest)?;
    Ok(result)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ActiveTrace {
    obligation: String,
    pending_patch: bool,
    originals: BTreeMap<String, BTreeMap<String, Value>>,
    expected: BTreeMap<String, Value>,
    #[serde(default)]
    relations: BTreeMap<String, BTreeMap<String, Value>>,
}

struct CapturedFixture {
    profile: BehaviorProfile,
    schemas: BTreeMap<String, Value>,
    properties: BTreeMap<String, BTreeMap<String, Property>>,
    pages: BTreeMap<String, Value>,
    page_sources: BTreeMap<String, String>,
    finished_ms: u64,
    fixture: Option<FixtureAuthority>,
    complete_relations: BTreeMap<(String, String), Value>,
}

struct Property {
    kind: String,
    target: Option<String>,
}

impl CapturedFixture {
    fn bind_authority(&mut self, fixture: &FixtureAuthority) -> Result<()> {
        ensure!(
            fixture.profile() == self.profile,
            "source edit authority has another behavior profile"
        );
        match fixture {
            FixtureAuthority::Legacy(fixture) => self.bind_fixture(fixture)?,
            FixtureAuthority::Native(fixture) => {
                fixture.validate()?;
                let expected: BTreeMap<_, _> = fixture
                    .pages
                    .values()
                    .map(|record| (record.id.clone(), record.data_source.clone()))
                    .collect();
                ensure!(
                    self.page_sources == expected && self.pages.len() == fixture.pages.len(),
                    "source edit grant must match every exact created native fixture page and source"
                );
            }
        }
        self.fixture = Some(fixture.clone());
        Ok(())
    }
    fn relations(&self) -> BTreeMap<String, BTreeMap<String, Value>> {
        let mut relations = BTreeMap::<String, BTreeMap<String, Value>>::new();
        for ((page, property), payload) in &self.complete_relations {
            relations
                .entry(page.clone())
                .or_default()
                .insert(property.clone(), payload.clone());
        }
        relations
    }

    fn read(capture: &SealedCapture) -> Result<Self> {
        Self::read_with_profile(capture, BehaviorProfile::LegacyV0)
    }

    fn read_with_profile(capture: &SealedCapture, profile: BehaviorProfile) -> Result<Self> {
        ensure!(
            capture.manifest.limits.is_empty(),
            "source editing requires a complete bounded fixture capture without gaps"
        );
        ensure!(
            capture.manifest.api_version == NOTION_API_VERSION,
            "capture API version is not the reviewed source write version"
        );
        let mut model = Self {
            profile,
            schemas: BTreeMap::new(),
            properties: BTreeMap::new(),
            pages: BTreeMap::new(),
            page_sources: BTreeMap::new(),
            finished_ms: capture.manifest.interval.finished_ms,
            fixture: None,
            complete_relations: BTreeMap::new(),
        };
        for source in &capture.manifest.scope.data_sources {
            let mut before = false;
            let mut after = false;
            let mut rows_complete = false;
            for observation in &capture.manifest.observations {
                match &observation.kind {
                    ObservationKind::Schema { data_source, phase } if data_source == source => {
                        ensure!(
                            observation.response.status == 200,
                            "captured fixture schema read failed"
                        );
                        let body: Value = capture.store.read_json(&observation.response.body)?;
                        ensure!(
                            body.get("id").and_then(Value::as_str) == Some(source),
                            "captured schema identity mismatch"
                        );
                        let properties = body
                            .get("properties")
                            .context("captured schema omitted properties")?;
                        if let Some(previous) = model.schemas.get(source) {
                            ensure!(
                                previous == properties,
                                "captured schema drift prevents source writes"
                            );
                        } else {
                            model.schemas.insert(source.clone(), properties.clone());
                        }
                        before |= phase == "before" || phase == "initial";
                        after |= phase == "after" || phase == "final";
                    }
                    ObservationKind::Rows { data_source }
                        if data_source == source && profile.is_legacy() =>
                    {
                        ensure!(
                            observation.response.status == 200,
                            "captured fixture enumeration failed"
                        );
                        let body: Value = capture.store.read_json(&observation.response.body)?;
                        // Provisioned fixtures contain three rows and need no opaque continuations.
                        complete_list(&body)?;
                        ensure!(
                            !rows_complete,
                            "disposable source trace accepts one bounded row page per fixture table"
                        );
                        rows_complete = true;
                        for page in body
                            .get("results")
                            .and_then(Value::as_array)
                            .context("captured rows omitted")?
                        {
                            let id = page_identity(page, source)?;
                            ensure!(
                                model.pages.insert(id.clone(), page.clone()).is_none(),
                                "duplicate captured fixture page"
                            );
                            model.page_sources.insert(id, source.clone());
                        }
                    }
                    _ => {}
                }
            }
            ensure!(
                before && after && (rows_complete || !profile.is_legacy()),
                "captured fixture lacks initial/final schemas or complete rows"
            );
            let mut declared = BTreeMap::new();
            for property in model.schemas[source]
                .as_object()
                .context("captured schema is not an object")?
                .values()
            {
                let id = property
                    .get("id")
                    .and_then(Value::as_str)
                    .context("captured property lacks stable ID")?;
                ensure!(valid_property_id(id), "unsafe stable property ID");
                let kind = property
                    .get("type")
                    .and_then(Value::as_str)
                    .context("captured property kind absent")?;
                ensure!(
                    !profile.is_legacy()
                        || matches!(
                            kind,
                            "title" | "rich_text" | "number" | "checkbox" | "relation" | "formula"
                        ),
                    "fixture contains a property outside the reviewed source-edit family"
                );
                let target = property
                    .pointer("/relation/data_source_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                ensure!(
                    declared
                        .insert(
                            id.into(),
                            Property {
                                kind: kind.into(),
                                target
                            }
                        )
                        .is_none(),
                    "duplicate captured property ID"
                );
            }
            ensure!(!declared.is_empty(), "captured fixture has no properties");
            model.properties.insert(source.clone(), declared);
            if !profile.is_legacy() {
                let properties: Vec<_> = model.properties[source].keys().cloned().collect();
                for page in inventory::captured(capture, source, &properties)? {
                    let id = page_identity(&page, source)?;
                    ensure!(
                        model.pages.len() < CaptureBounds::default().max_rows
                            && model.pages.insert(id.clone(), page).is_none(),
                        "captured source fixture repeats a page or exceeds its shared row bound"
                    );
                    model.page_sources.insert(id, source.clone());
                }
            }
        }
        for (id, page) in &model.pages {
            let source = &model.page_sources[id];
            let values = properties_by_id(page)?;
            ensure!(
                values.len() == model.properties[source].len(),
                "captured page property inventory is incomplete"
            );
            for (property, schema) in &model.properties[source] {
                let value = values
                    .get(property)
                    .context("captured page omits a reviewed property")?;
                ensure!(
                    value.get("type").and_then(Value::as_str) == Some(schema.kind.as_str()),
                    "captured property kind disagrees with schema"
                );
                if schema.kind == "relation" && profile == BehaviorProfile::RefListV1 {
                    model.complete_relations.insert(
                        (id.clone(), property.clone()),
                        crate::source_property::captured_relation(
                            capture,
                            &RecordRef {
                                data_source: source.clone(),
                                id: id.clone(),
                            },
                            property,
                            value,
                        )?,
                    );
                } else if matches!(
                    schema.kind.as_str(),
                    "title" | "rich_text" | "number" | "checkbox" | "relation"
                ) {
                    writable_value(value, &schema.kind)?;
                }
                if schema.kind == "relation" {
                    let target_source = schema
                        .target
                        .as_ref()
                        .context("relation target source absent")?;
                    ensure!(
                        model.schemas.contains_key(target_source),
                        "relation target is outside captured scope"
                    );
                    let full = model
                        .complete_relations
                        .get(&(id.clone(), property.clone()))
                        .unwrap_or(*value);
                    for target in full
                        .get("relation")
                        .and_then(Value::as_array)
                        .context("relation list absent")?
                    {
                        let target = target
                            .get("id")
                            .and_then(Value::as_str)
                            .context("relation target ID absent")?;
                        ensure!(
                            model.page_sources.get(target) == Some(target_source),
                            "relation target page is outside the fixture"
                        );
                    }
                }
            }
        }
        Ok(model)
    }

    fn bind_fixture(&mut self, fixture: &ProvisionedFixture) -> Result<()> {
        let pages: BTreeSet<_> = self.pages.keys().collect();
        let expected: BTreeSet<_> = fixture.pages.values().collect();
        ensure!(
            pages == expected && pages.len() == 3 && fixture.pages.len() == 3,
            "source edit grant must match exactly the three created fixture pages"
        );
        for alias in ["C1", "C2", "T1"] {
            ensure!(fixture.pages.contains_key(alias), "fixture alias missing");
        }
        ensure!(
            self.page_sources.get(&fixture.pages["C1"]) == Some(&fixture.customers_data_source)
                && self.page_sources.get(&fixture.pages["C2"])
                    == Some(&fixture.customers_data_source)
                && self.page_sources.get(&fixture.pages["T1"]) == Some(&fixture.tasks_data_source),
            "fixture page parent does not match its recorded source"
        );
        ensure!(
            fixture.customers_data_source != fixture.tasks_data_source,
            "fixture sources overlap"
        );
        self.fixture = Some(FixtureAuthority::Legacy(fixture.clone()));
        Ok(())
    }

    fn verify_ancestry(
        &self,
        journal: &SourceJournal,
        http: &mut WriteTransport<'_>,
    ) -> Result<()> {
        match self
            .fixture
            .as_ref()
            .context("source fixture authority absent")?
        {
            FixtureAuthority::Legacy(fixture) => verify_fixture_ancestry(fixture, journal, http),
            FixtureAuthority::Native(fixture) => fixture.verify(journal, http),
        }
    }

    fn property(&self, record: &RecordRef, property: &str) -> Result<&Property> {
        ensure!(
            self.page_sources.get(&record.id) == Some(&record.data_source),
            "trace references a page outside exact disposable captured scope"
        );
        self.properties
            .get(&record.data_source)
            .and_then(|properties| properties.get(property))
            .context("trace property is not a stable captured property ID")
    }

    fn validate_step(&self, step: &TraceStep) -> Result<()> {
        match step {
            TraceStep::Query {
                query: Query::Field { record, property },
            } => {
                ensure!(
                    self.property(record, property)?.kind != "relation",
                    "field query requires a non-relation property"
                );
            }
            TraceStep::Query {
                query: Query::Reference { record, property },
            } => {
                ensure!(
                    self.property(record, property)?.kind == "relation",
                    "reference query requires a relation property"
                );
            }
            TraceStep::Query {
                query: Query::RecordExists { record },
            } => {
                ensure!(
                    self.page_sources.get(&record.id) == Some(&record.data_source),
                    "existence query is outside exact disposable captured scope"
                );
            }
            TraceStep::Edit { edit } => {
                self.edit_payload(edit)?;
            }
        }
        Ok(())
    }

    fn edit_payload(&self, edit: &Edit) -> Result<(RecordRef, String, Value)> {
        let (record, property, value) = match edit {
            Edit::SetField {
                record,
                property,
                value,
            } => {
                let schema = self.property(record, property)?;
                let body = match schema.kind.as_str() {
                    "title" | "rich_text" => {
                        let text = value
                            .as_str()
                            .context("text edit must be a literal string")?;
                        ensure!(
                            text.len() <= 2000,
                            "text edit exceeds reviewed literal bound"
                        );
                        json!({schema.kind.clone():rich(text)})
                    }
                    "number" => {
                        ensure!(
                            value.is_number() || value.is_null(),
                            "number edit must be a JSON number or null"
                        );
                        json!({"number":value})
                    }
                    "checkbox" => {
                        ensure!(value.is_boolean(), "checkbox edit must be a JSON boolean");
                        json!({"checkbox":value})
                    }
                    _ => bail!("source property is read-only or outside reviewed scalar edits"),
                };
                (record, property, body)
            }
            Edit::SetReference {
                record,
                property,
                target,
            } => {
                ensure!(
                    self.profile.is_legacy(),
                    "legacy reference edit requires the legacy profile"
                );
                let schema = self.property(record, property)?;
                ensure!(
                    schema.kind == "relation",
                    "reference edit requires relation schema"
                );
                let mut values = Vec::new();
                if let Some(target) = target {
                    ensure!(
                        schema.target.as_ref() == Some(&target.data_source)
                            && self.page_sources.get(&target.id) == Some(&target.data_source),
                        "relation edit target is outside captured selected target source"
                    );
                    values.push(json!({"id":target.id}));
                }
                (record, property, json!({"relation":values}))
            }
            Edit::SetReferences {
                record,
                property,
                targets,
            } => {
                ensure!(
                    self.profile == BehaviorProfile::RefListV1,
                    "multi-target edits require the v1 profile"
                );
                let schema = self.property(record, property)?;
                ensure!(
                    schema.kind == "relation" && targets.len() <= 100,
                    "multi-target edit requires a bounded relation schema"
                );
                let mut seen = BTreeSet::new();
                let mut values = Vec::new();
                for target in targets {
                    ensure!(
                        schema.target.as_ref() == Some(&target.data_source)
                            && self.page_sources.get(&target.id) == Some(&target.data_source)
                            && seen.insert(target),
                        "relation edit target is duplicate or outside the captured target source"
                    );
                    values.push(json!({"id": target.id}));
                }
                (record, property, json!({"relation":values}))
            }
        };
        Ok((record.clone(), property.clone(), value))
    }
}

fn execute_trace(
    model: &CapturedFixture,
    http: &mut WriteTransport<'_>,
    journal: &SourceJournal,
    active: &mut ActiveTrace,
    obligation: &str,
    steps: &[TraceStep],
) -> Result<Vec<ObservationReceipt>> {
    let mut observations = Vec::new();
    let mut previous_ms = model.finished_ms;
    for (index, step) in steps.iter().enumerate() {
        let mut replies = match step {
            TraceStep::Edit { edit } => {
                let (record, property, value) = model.edit_payload(edit)?;
                patch(model, http, journal, active, &record, &property, value)?
            }
            TraceStep::Query {
                query: Query::Field { record, property } | Query::Reference { record, property },
            } => {
                guard_page(model, http, journal, active, &record.id)?;
                if model.profile == BehaviorProfile::RefListV1 {
                    crate::source_property::query(
                        http,
                        journal,
                        record,
                        property,
                        matches!(
                            model.property(record, property)?.kind.as_str(),
                            "title" | "rich_text" | "relation"
                        ),
                    )?
                } else {
                    let reply = http.request(
                        journal,
                        "declared-query",
                        "GET",
                        &format!("/v1/pages/{}/properties/{property}", record.id),
                        BTreeMap::new(),
                        None,
                    )?;
                    ensure!(
                        reply.receipt.response.status == 200,
                        "native declared property query failed"
                    );
                    complete_property(&reply.body, property)?;
                    vec![reply.receipt.step(obligation, index)]
                }
            }
            TraceStep::Query {
                query: Query::RecordExists { record },
            } => {
                guard_page(model, http, journal, active, &record.id)?;
                let reply = http.request(
                    journal,
                    &format!("trace:{obligation}:{index}"),
                    "GET",
                    &format!("/v1/pages/{}", record.id),
                    BTreeMap::new(),
                    None,
                )?;
                ensure!(
                    reply.receipt.response.status == 200
                        && page_identity(&reply.body, &record.data_source)? == record.id,
                    "native existence query failed"
                );
                same_page(&active.expected[&record.id], &reply.body, true)?;
                vec![reply.receipt.step(obligation, index)]
            }
        };
        for reply in &mut replies {
            ensure!(
                reply.observed_ms >= previous_ms,
                "source clock moved backward or trace predates capture completion"
            );
            previous_ms = reply.observed_ms;
            reply.kind = ObservationKind::SourceTrace {
                trace: obligation.into(),
                step: index,
            };
        }
        ensure!(
            observations.len() + replies.len() <= 640,
            "source trace exceeds its declared 640-receipt bound"
        );
        observations.extend(replies);
    }
    Ok(observations)
}

fn patch(
    model: &CapturedFixture,
    http: &mut WriteTransport<'_>,
    journal: &SourceJournal,
    active: &mut ActiveTrace,
    record: &RecordRef,
    property: &str,
    value: Value,
) -> Result<Vec<ObservationReceipt>> {
    model.verify_ancestry(journal, http)?;
    guard_page(model, http, journal, active, &record.id)?;
    let current = properties_by_id(&active.expected[&record.id])?;
    let schema = model.property(record, property)?;
    let list = schema.kind == "relation" && model.profile == BehaviorProfile::RefListV1;
    let original = if list {
        active
            .relations
            .get(&record.id)
            .and_then(|properties| properties.get(property))
            .context("complete original relation payload absent")?
            .clone()
    } else {
        writable_value(current[property], &schema.kind)?
    };
    active
        .originals
        .entry(record.id.clone())
        .or_default()
        .entry(property.into())
        .or_insert(original);
    let body = json!({"properties":{property:value}});
    http.validate_body(&body)?;
    active.pending_patch = true;
    journal.set("active_trace", &Some(&*active))?;
    journal.set("pending_patch_body", &body)?;
    let reply = http.request(
        journal,
        "source-page-patch",
        "PATCH",
        &format!("/v1/pages/{}", record.id),
        BTreeMap::new(),
        Some(body),
    )?;
    if matches!(
        reply.receipt.response.status,
        400 | 401 | 403 | 404 | 406 | 429
    ) {
        active.pending_patch = false;
        journal.set("active_trace", &Some(&*active))?;
    }
    ensure!(
        (200..300).contains(&reply.receipt.response.status),
        "native declared edit failed; an uncertain write remains stopped"
    );
    ensure!(
        page_identity(&reply.body, &record.data_source)? == record.id,
        "edit response has another page or source identity"
    );
    let actual = properties_by_id(&reply.body)?;
    let schema = model.property(record, property)?;
    let mut observations = vec![reply.receipt.step("pending-edit-binding", 0)];
    if list {
        let receipts = crate::source_property::query(http, journal, record, property, true)?;
        let complete = crate::source_property::relation_payload(&http.store, &receipts, property)?;
        ensure!(
            crate::source_property::same_relation(&complete, &value)?,
            "native paginated edit read does not confirm the declared payload"
        );
        crate::source_property::inline_agrees(
            actual
                .get(property)
                .context("edit response omitted edited property")?,
            &complete,
        )?;
        observations.extend(receipts);
    } else {
        ensure!(
            writable_value(
                actual
                    .get(property)
                    .context("edit response omitted edited property")?,
                &schema.kind
            )? == value,
            "native edit response does not confirm the declared payload"
        );
    }
    let prior = properties_by_id(&active.expected[&record.id])?;
    for (id, property_schema) in &model.properties[&record.data_source] {
        if id != property && property_schema.kind != "formula" {
            ensure!(
                actual.get(id) == prior.get(id),
                "another editable property changed during the source edit"
            );
        }
    }
    ensure!(
        actual.len() == prior.len(),
        "native edit changed the page property inventory"
    );
    active
        .expected
        .insert(record.id.clone(), reply.body.clone());
    if list {
        active
            .relations
            .entry(record.id.clone())
            .or_default()
            .insert(property.into(), value);
    }
    active.pending_patch = false;
    journal.set("active_trace", &Some(&*active))?;
    Ok(observations)
}

fn guard_page(
    model: &CapturedFixture,
    http: &mut WriteTransport<'_>,
    journal: &SourceJournal,
    active: &ActiveTrace,
    page: &str,
) -> Result<()> {
    let source = model
        .page_sources
        .get(page)
        .context("source guard page outside fixture")?;
    let reply = http.request(
        journal,
        "page-concurrency-guard",
        "GET",
        &format!("/v1/pages/{page}"),
        BTreeMap::new(),
        None,
    )?;
    ensure!(
        reply.receipt.response.status == 200 && page_identity(&reply.body, source)? == page,
        "source page unavailable before a declared operation"
    );
    same_page(&active.expected[page], &reply.body, true).context(
        "source page changed outside the recorded edit sequence; stop for manual reconciliation",
    )?;
    if let Some(relations) = active.relations.get(page) {
        guard_relations(model, http, journal, page, relations)?;
    }
    Ok(())
}

fn guard_relations(
    model: &CapturedFixture,
    http: &mut WriteTransport<'_>,
    journal: &SourceJournal,
    page: &str,
    expected: &BTreeMap<String, Value>,
) -> Result<()> {
    let record = RecordRef {
        data_source: model.page_sources[page].clone(),
        id: page.into(),
    };
    for (property, original) in expected {
        let receipts = crate::source_property::query(http, journal, &record, property, true)?;
        let actual = crate::source_property::relation_payload(&http.store, &receipts, property)?;
        ensure!(
            crate::source_property::same_relation(original, &actual)?,
            "complete relation changed outside the recorded edit sequence"
        );
    }
    Ok(())
}

fn restore_trace(
    model: &CapturedFixture,
    http: &mut WriteTransport<'_>,
    journal: &SourceJournal,
    active: &mut ActiveTrace,
) -> Result<()> {
    let originals = active.originals.clone();
    for (page, properties) in originals.iter().rev() {
        for (property, original) in properties.iter().rev() {
            let record = RecordRef {
                data_source: model.page_sources[page].clone(),
                id: page.clone(),
            };
            patch(
                model,
                http,
                journal,
                active,
                &record,
                property,
                original.clone(),
            )?;
        }
    }
    // Formula outputs are observed again; no computed result substitutes for this read.
    preflight(model, http, journal, &model.pages, false)?;
    for (page, expected) in &mut active.expected {
        let reply = http.request(
            journal,
            "restored-page-final",
            "GET",
            &format!("/v1/pages/{page}"),
            BTreeMap::new(),
            None,
        )?;
        ensure!(
            reply.receipt.response.status == 200,
            "restored source page cannot be read"
        );
        page_identity(&reply.body, &model.page_sources[page])?;
        same_page(&model.pages[page], &reply.body, false)?;
        // Preserve the final edit marker for safe same-journal resume.
        *expected = reply.body;
    }
    journal.set("active_trace", &Some(&*active))?;
    Ok(())
}

fn preflight(
    model: &CapturedFixture,
    http: &mut WriteTransport<'_>,
    journal: &SourceJournal,
    expected: &BTreeMap<String, Value>,
    markers: bool,
) -> Result<()> {
    model.verify_ancestry(journal, http)?;
    let mut total_rows = 0;
    for (source, schema) in &model.schemas {
        let reply = http.request(
            journal,
            "schema-preflight",
            "GET",
            &format!("/v1/data_sources/{source}"),
            BTreeMap::new(),
            None,
        )?;
        ensure!(
            reply.receipt.response.status == 200
                && reply.body.get("id").and_then(Value::as_str) == Some(source)
                && reply.body.get("properties") == Some(schema),
            "live fixture schema differs from captured schema"
        );
        let properties: Vec<_> = model.properties[source].keys().cloned().collect();
        let pages = if model.profile.is_legacy() {
            let reply = http.request(
                journal,
                "row-preflight",
                "POST",
                &format!("/v1/data_sources/{source}/query"),
                BTreeMap::from([("filter_properties".into(), properties)]),
                Some(json!({"page_size":100,"result_type":"page","archive_status":"active"})),
            )?;
            ensure!(
                reply.receipt.response.status == 200,
                "live fixture row inventory cannot be read"
            );
            complete_list(&reply.body)?;
            reply
                .body
                .get("results")
                .and_then(Value::as_array)
                .context("live row inventory absent")?
                .clone()
        } else {
            inventory::live(http, journal, source, &properties, &mut total_rows)?
        };
        let mut seen = BTreeSet::new();
        for page in &pages {
            let id = page_identity(page, source)?;
            ensure!(
                seen.insert(id.clone()) && model.page_sources.get(&id) == Some(source),
                "live fixture contains an ungranted or duplicate page"
            );
            same_page(
                expected
                    .get(&id)
                    .context("live source page outside frozen capture")?,
                page,
                markers,
            )
            .context(
                "live source rows differ from frozen fixture capture or prior verified restoration",
            )?;
        }
        ensure!(
            seen.len()
                == model
                    .page_sources
                    .values()
                    .filter(|parent| *parent == source)
                    .count(),
            "live fixture page inventory differs from exact captured scope"
        );
    }
    for (page, relations) in model.relations() {
        guard_relations(model, http, journal, &page, &relations)?;
    }
    Ok(())
}

fn page_identity(page: &Value, source: &str) -> Result<String> {
    ensure!(
        page.get("object").and_then(Value::as_str) == Some("page")
            && page
                .pointer("/parent/data_source_id")
                .and_then(Value::as_str)
                == Some(source)
            && page.get("archived").and_then(Value::as_bool) != Some(true)
            && page.get("in_trash").and_then(Value::as_bool) != Some(true),
        "page is unavailable or belongs to another source"
    );
    let id = page
        .get("id")
        .and_then(Value::as_str)
        .context("page identity absent")?;
    ensure!(uuid_id(id)? == id, "page identity is not canonical");
    ensure!(
        page.get("last_edited_time")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.is_empty()),
        "page edit marker absent"
    );
    Ok(id.into())
}

fn same_page(expected: &Value, actual: &Value, markers: bool) -> Result<()> {
    ensure!(
        expected.get("id") == actual.get("id")
            && expected.pointer("/parent/data_source_id")
                == actual.pointer("/parent/data_source_id"),
        "page identity changed"
    );
    ensure!(
        properties_by_id(expected)? == properties_by_id(actual)?,
        "page property values changed"
    );
    if markers {
        ensure!(
            expected.get("last_edited_time") == actual.get("last_edited_time"),
            "page edit marker changed"
        );
    }
    Ok(())
}

fn properties_by_id(page: &Value) -> Result<BTreeMap<String, &Value>> {
    let mut result = BTreeMap::new();
    for property in page
        .get("properties")
        .and_then(Value::as_object)
        .context("page properties absent")?
        .values()
    {
        let id = property
            .get("id")
            .and_then(Value::as_str)
            .context("page property identity absent")?;
        ensure!(
            valid_property_id(id) && result.insert(id.into(), property).is_none(),
            "invalid or repeated page property identity"
        );
    }
    Ok(result)
}

fn writable_value(property: &Value, kind: &str) -> Result<Value> {
    ensure!(
        property.get("type").and_then(Value::as_str) == Some(kind),
        "property kind changed"
    );
    let value = property.get(kind).context("property value absent")?;
    match kind {
        "number" => ensure!(
            value.is_number() || value.is_null(),
            "number value is malformed"
        ),
        "checkbox" => ensure!(value.is_boolean(), "checkbox value is malformed"),
        "title" | "rich_text" => {
            let items = value.as_array().context("text property is not an array")?;
            let mut parts = Vec::new();
            for item in items {
                ensure!(
                    item.get("type").and_then(Value::as_str) == Some("text"),
                    "only literal text is reviewed for disposable edits"
                );
                let text = item
                    .pointer("/text/content")
                    .and_then(Value::as_str)
                    .context("literal text content absent")?;
                ensure!(
                    item.pointer("/text/link").is_none_or(Value::is_null),
                    "linked text restoration is outside reviewed fixture scope"
                );
                if let Some(annotations) = item.get("annotations").and_then(Value::as_object) {
                    ensure!(
                        annotations.iter().all(|(key, value)| match key.as_str() {
                            "color" => value.as_str() == Some("default"),
                            "bold" | "italic" | "strikethrough" | "underline" | "code" =>
                                value.as_bool() == Some(false),
                            _ => false,
                        }),
                        "formatted text restoration is outside reviewed fixture scope"
                    );
                }
                parts.push(json!({"type":"text","text":{"content":text}}));
            }
            return Ok(json!({kind:parts}));
        }
        "relation" => {
            let items = value.as_array().context("relation is not an array")?;
            ensure!(
                items.len() <= 1 && property.get("has_more").and_then(Value::as_bool) != Some(true),
                "relation is incomplete or outside one-target fixture scope"
            );
            let mut ids = Vec::new();
            for item in items {
                ids.push(json!({"id":uuid_id(item.get("id").and_then(Value::as_str).context("relation target ID absent")?)?}));
            }
            return Ok(json!({"relation":ids}));
        }
        _ => bail!("property is not an editable fixture scalar or reference"),
    }
    Ok(json!({kind:value}))
}

fn complete_list(body: &Value) -> Result<()> {
    ensure!(
        body.get("object").and_then(Value::as_str) == Some("list")
            && body.get("has_more").and_then(Value::as_bool) == Some(false)
            && body.get("results").and_then(Value::as_array).is_some(),
        "fixture list is incomplete or malformed"
    );
    if let Some(status) = body.get("request_status") {
        ensure!(
            status.get("type").and_then(Value::as_str) == Some("complete"),
            "fixture query has an unresolved native completion status"
        );
    }
    Ok(())
}

fn complete_property(body: &Value, id: &str) -> Result<()> {
    if body.get("object").and_then(Value::as_str) == Some("list") {
        complete_list(body)?;
        for item in body
            .get("results")
            .and_then(Value::as_array)
            .expect("checked list")
        {
            ensure!(
                item.get("id").and_then(Value::as_str) == Some(id),
                "property list contains another property identity"
            );
        }
    } else {
        ensure!(
            body.get("object").and_then(Value::as_str) == Some("property_item")
                && body.get("id").and_then(Value::as_str) == Some(id),
            "native query omitted its property identity"
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "source_write_tests.rs"]
mod tests;
