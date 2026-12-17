//! Positive-only reconciliation for the pinned Grist workspace-create endpoint.
//!
//! Aliases and external markers are mutable metadata, not server idempotency keys.
//! A pending create is never repeated. Adoption requires positive, rechecked native
//! observations and remains subject to the exclusive owner premise and write guards.
//! The owner must not copy the marker and reassign its alias to another pristine
//! document. ACL reads do not establish this premise, and mutable metadata cannot
//! distinguish such a replacement from the original when its response ID was lost.

use crate::{
    grist::{GristConnection, RemoteState, verify_private_access},
    journal::Journal,
};
use anyhow::{Context, Result, ensure};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uncede_artifact::{Digest, ObjectStore, now_ms};

const CLAIM: &str = "document_creation_claim_v1";
const ADMISSION: &str = "document_creation_admission_v1";
const RESPONSE_ID: &str = "document_creation_response_id_v1";
const OBSERVATION: &str = "document_creation_observation_v1";
const REQUEST: &str = "document_creation_request_v1";
const UNRESOLVED: &str =
    "document creation recovery unresolved; no further create POST will be sent";
pub(crate) const RECOVERY_PREMISE: &str = "Create recovery assumes the owner does not copy its marker or reassign its alias to a pristine replacement. Access checks do not establish this premise. Aliases and markers are mutable correlation evidence and provide no server idempotency guarantee.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    base_url: String,
    workspace: i64,
    organization: i64,
    owner: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    version: u32,
    run_id: String,
    plan: Digest,
    scope: Scope,
    alias: String,
    external_marker: String,
}

impl Claim {
    fn marker(&self) -> Result<String> {
        let binding = json!({"version":self.version,"run_id":self.run_id,
            "plan":self.plan,"scope":self.scope,"alias":self.alias});
        Ok(format!(
            "uncede:create:v1:{}",
            Digest::of(&serde_json::to_vec(&binding)?)
        ))
    }

    fn validate(&self, scope: &Scope, run_id: &str, plan: &Digest) -> Result<()> {
        ensure!(
            self.version == 1
                && self.scope == *scope
                && self.run_id == run_id
                && self.plan == *plan,
            "creation claim differs from the bound run, plan, or destination scope"
        );
        let random = self.alias.strip_prefix("uncede-").unwrap_or("");
        ensure!(
            random.len() == 32
                && random
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && random.as_bytes()[12] == b'4'
                && matches!(random.as_bytes()[16], b'8' | b'9' | b'a' | b'b'),
            "invalid durable creation alias"
        );
        ensure!(
            self.external_marker == self.marker()?,
            "creation marker binding mismatch"
        );
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Admission {
    version: u32,
    claim: Digest,
    document_id: String,
    pristine: RemoteState,
    observations: Digest,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    version: u32,
    claim: Digest,
    previous: Option<Digest>,
    observed_ms: u64,
    method: String,
    path: String,
    result: ObservationResult,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ObservationResult {
    PreparedRequest { body: Digest },
    SuccessfulJson { body: Digest },
    StateProjection { body: Digest },
    Failed,
}

fn validate_observations(store: &ObjectStore, latest: &Digest, claim: &Digest) -> Result<()> {
    let mut cursor = Some(latest.clone());
    let mut seen = std::collections::BTreeSet::new();
    while let Some(digest) = cursor {
        ensure!(
            seen.len() < 10_000 && seen.insert(digest.to_string()),
            "creation observation chain is cyclic or exceeds its 10,000-observation bound"
        );
        let observation: Observation = store.read_json(&digest)?;
        ensure!(
            observation.version == 1 && observation.claim == *claim,
            "creation observation binding mismatch"
        );
        match observation.result {
            ObservationResult::PreparedRequest { body }
            | ObservationResult::SuccessfulJson { body }
            | ObservationResult::StateProjection { body } => {
                let _: Value = store.read_json(&body)?;
            }
            ObservationResult::Failed => {}
        }
        cursor = observation.previous;
    }
    Ok(())
}

struct Probe<'a> {
    journal: &'a Journal,
    store: &'a ObjectStore,
    connection: &'a GristConnection,
    claim: Digest,
}

impl Probe<'_> {
    fn record(&self, method: &str, path: &str, result: ObservationResult) -> Result<Digest> {
        let receipt = self.store.put_json(&Observation {
            version: 1,
            claim: self.claim.clone(),
            previous: self.journal.get(OBSERVATION)?,
            observed_ms: now_ms(),
            method: method.into(),
            path: path.into(),
            result,
        })?;
        self.journal.set(OBSERVATION, &receipt)?;
        Ok(receipt)
    }

    fn get(&self, path: &[&str]) -> Result<Value> {
        let value = self.connection.json(Method::GET, path, None);
        self.record(
            "GET",
            &format!("/{}", path.join("/")),
            match &value {
                Ok(value) => ObservationResult::SuccessfulJson {
                    body: self.store.put_json(value)?,
                },
                Err(_) => ObservationResult::Failed,
            },
        )?;
        value
    }

    fn access(&self, path: &[&str], owner: i64) -> Result<()> {
        verify_private_access(&self.get(path)?, owner)
    }

    fn metadata(&self, lookup: &str, claim: &Claim, actual: Option<&str>) -> Result<String> {
        let value = self.get(&["api", "docs", lookup])?;
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .context("missing primary document ID")?;
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|b| b.is_ascii_alphanumeric())
                && id != claim.alias,
            "lookup did not return a primary document ID"
        );
        if let Some(actual) = actual {
            ensure!(
                id == actual,
                "creation alias was reassigned or document identity changed"
            );
        }
        ensure!(
            value.get("urlId").and_then(Value::as_str) == Some(&claim.alias),
            "creation alias is not the document's active alias"
        );
        ensure!(
            value.pointer("/options/externalId").and_then(Value::as_str)
                == Some(&claim.external_marker),
            "creation marker is absent or conflicting"
        );
        ensure!(
            value.pointer("/workspace/id").and_then(Value::as_i64) == Some(claim.scope.workspace),
            "creation document is outside the bound workspace"
        );
        ensure!(
            value.pointer("/workspace/org/id").and_then(Value::as_i64)
                == Some(claim.scope.organization),
            "creation document is outside the bound organization"
        );
        ensure!(
            value.get("removedAt").is_none_or(Value::is_null)
                && value.get("trunkId").is_none_or(Value::is_null),
            "creation document is removed or a fork"
        );
        Ok(id.into())
    }

    fn scope_and_access(&self, claim: &Claim, document: &str) -> Result<()> {
        let workspace = claim.scope.workspace.to_string();
        let value = self.get(&["api", "workspaces", &workspace])?;
        ensure!(
            workspace_scope(&value, claim.scope.workspace)? == claim.scope.organization,
            "creation workspace organization changed"
        );
        self.access(
            &["api", "workspaces", &workspace, "access"],
            claim.scope.owner,
        )?;
        self.access(&["api", "docs", document, "access"], claim.scope.owner)
    }

    fn pristine(&self, document: &str) -> Result<RemoteState> {
        let before = self.get(&["api", "docs", document, "states"])?;
        let history = before
            .get("states")
            .and_then(Value::as_array)
            .context("creation history is unobserved")?;
        ensure!(
            history.len() == 1 && history[0].get("n").and_then(Value::as_u64) == Some(1),
            "creation history is not pristine"
        );
        let inventory = self.get(&["api", "docs", document, "tables"])?;
        ensure!(
            inventory
                .get("tables")
                .and_then(Value::as_array)
                .is_some_and(|tables| tables.len() == 1
                    && tables[0].get("id").and_then(Value::as_str) == Some("Table1")),
            "creation table inventory is not pristine"
        );
        let observed = self.connection.observe(document);
        let projection = match &observed {
            Ok(state) => ObservationResult::StateProjection {
                body: self.store.put_json(state)?,
            },
            Err(_) => ObservationResult::Failed,
        };
        self.record(
            "GET",
            "native full-state projection; tables, hidden columns and records",
            projection,
        )?;
        let state = observed?;
        pristine_state(&state)?;
        let after = self.get(&["api", "docs", document, "states"])?;
        ensure!(before == after, "creation history changed during admission");
        let history = after
            .get("states")
            .and_then(Value::as_array)
            .context("creation history is unobserved")?;
        ensure!(
            history.len() == 1
                && history[0].get("n").and_then(Value::as_u64) == Some(1)
                && history[0].get("h").and_then(Value::as_str) == Some(&state.head.hash),
            "creation history is not pristine"
        );
        Ok(state)
    }
}

fn workspace_scope(value: &Value, workspace: i64) -> Result<i64> {
    ensure!(
        value.get("id").and_then(Value::as_i64) == Some(workspace),
        "workspace metadata identity mismatch"
    );
    value
        .pointer("/org/id")
        .and_then(Value::as_i64)
        .filter(|v| *v > 0)
        .context("workspace organization is unobserved")
}

fn pristine_state(state: &RemoteState) -> Result<()> {
    ensure!(
        state.head.number == 1 && !state.head.hash.is_empty(),
        "creation head is not pristine"
    );
    ensure!(
        state.tables.len() == 1,
        "creation table inventory is not pristine"
    );
    let table = state
        .tables
        .get("Table1")
        .context("creation default table is missing")?;
    ensure!(
        table.rows.is_empty() && table.columns.len() == 4,
        "creation data or schema is not pristine"
    );
    for id in ["A", "B", "C", "manualSort"] {
        let column = table
            .columns
            .get(id)
            .context("creation default column is missing")?;
        ensure!(
            column.label == id
                && column.formula.is_empty()
                && column.is_formula == (id != "manualSort")
                && column.kind
                    == if id == "manualSort" {
                        "ManualSortPos"
                    } else {
                        "Any"
                    },
            "creation default column is not pristine"
        );
    }
    Ok(())
}

// obtain_document validates the admission and its evidence before execute runs.
// Reuse is limited to that exact pristine projection and document identity.
pub(crate) fn admitted_pristine_matches(
    journal: &Journal,
    document: &str,
    state: &RemoteState,
) -> Result<bool> {
    let Some(admission) = journal.get::<Admission>(ADMISSION)? else {
        return Ok(false);
    };
    Ok(admission.version == 1 && admission.document_id == document && admission.pristine == *state)
}

/// A pending intent is deliberately terminal unless a positive native claim can
/// be admitted. Neither a missing alias nor a failed read authorizes another POST.
pub(crate) fn obtain_document(
    journal: &mut Journal,
    store: &ObjectStore,
    connection: &GristConnection,
    workspace: i64,
    owner: i64,
    run_id: &str,
    plan: &Digest,
) -> Result<String> {
    let pending = journal
        .get::<bool>("document_creation_intent")?
        .unwrap_or(false);
    let existing_claim: Option<Claim> = journal.get(CLAIM)?;
    let known_id: Option<String> = journal.get("document_id")?;
    ensure!(
        existing_claim.is_some() || (!pending && known_id.is_none()),
        "{UNRESOLVED}: legacy journal has no durable creation claim"
    );
    let workspace_value = connection.json(
        Method::GET,
        &["api", "workspaces", &workspace.to_string()],
        None,
    )?;
    let scope = Scope {
        base_url: connection.base_url().into(),
        workspace,
        organization: workspace_scope(&workspace_value, workspace)?,
        owner,
    };
    let claim = match existing_claim {
        Some(claim) => {
            claim.validate(&scope, run_id, plan)?;
            claim
        }
        None => {
            let mut claim = Claim {
                version: 1,
                run_id: run_id.into(),
                plan: plan.clone(),
                scope,
                alias: format!("uncede-{}", uuid::Uuid::new_v4().simple()),
                external_marker: String::new(),
            };
            claim.external_marker = claim.marker()?;
            journal.set(CLAIM, &claim)?;
            claim
        }
    };
    let claim_digest = store.put_json(&claim)?;
    if let Some(latest) = journal.get::<Digest>(OBSERVATION)? {
        validate_observations(store, &latest, &claim_digest)?;
    }
    let probe = Probe {
        journal,
        store,
        connection,
        claim: claim_digest.clone(),
    };
    probe.record(
        "GET",
        &format!("/api/workspaces/{workspace}"),
        ObservationResult::SuccessfulJson {
            body: store.put_json(&workspace_value)?,
        },
    )?;
    let mut response_id: Option<String> = journal.get(RESPONSE_ID)?;
    let admission: Option<Admission> = journal.get(ADMISSION)?;
    let body = json!({"name":format!("Uncede {run_id}"),"urlId":claim.alias,
        "options":{"externalId":claim.external_marker}});
    if pending {
        let retained: Digest = journal
            .get(REQUEST)?
            .context("pending creation has no retained exact request")?;
        ensure!(
            retained == Digest::of(&serde_json::to_vec(&body)?)
                && store.read_json::<Value>(&retained)? == body,
            "pending creation request differs from its durable claim"
        );
    }
    if !pending {
        ensure!(
            known_id.is_none() && admission.is_none() && response_id.is_none(),
            "creation state exists without a durable intent"
        );
        let path = ["api", "workspaces", &workspace.to_string(), "docs"];
        let body_digest = store.put_json(&body)?;
        journal.bind(REQUEST, &body_digest)?;
        probe.record(
            "POST",
            &format!("/{}", path.join("/")),
            ObservationResult::PreparedRequest { body: body_digest },
        )?;
        // One autocommitted intent precedes the one non-idempotent request.
        journal.set("document_creation_intent", &true)?;
        let response = connection.json(Method::POST, &path, Some(&body));
        probe.record(
            "POST",
            &format!("/{}", path.join("/")),
            match &response {
                Ok(value) => ObservationResult::SuccessfulJson {
                    body: store.put_json(value)?,
                },
                Err(_) => ObservationResult::Failed,
            },
        )?;
        let response = response.context(UNRESOLVED)?;
        let id = response
            .as_str()
            .filter(|id| !id.is_empty())
            .context("creation response has no primary document ID")?
            .to_owned();
        journal.set(RESPONSE_ID, &id)?;
        response_id = Some(id);
    }
    let verify = || -> Result<String> {
        let expected = admission
            .as_ref()
            .map(|a| a.document_id.as_str())
            .or(response_id.as_deref())
            .or(known_id.as_deref());
        let id = probe.metadata(&claim.alias, &claim, expected)?;
        probe.metadata(&id, &claim, Some(&id))?;
        probe.scope_and_access(&claim, &id)?;
        if let Some(admission) = &admission {
            ensure!(
                admission.version == 1
                    && admission.claim == claim_digest
                    && admission.document_id == id,
                "creation admission binding mismatch"
            );
            pristine_state(&admission.pristine)?;
            validate_observations(store, &admission.observations, &claim_digest)?;
            ensure!(
                journal
                    .get::<RemoteState>("expected_destination_state")?
                    .is_some(),
                "creation admission has no guarded destination state"
            );
            if known_id.is_none() {
                ensure!(
                    probe.pristine(&id)? == admission.pristine,
                    "creation changed before its ID was durably admitted"
                );
            }
        } else {
            let pristine = probe.pristine(&id)?;
            probe.metadata(&claim.alias, &claim, Some(&id))?;
            probe.metadata(&id, &claim, Some(&id))?;
            probe.scope_and_access(&claim, &id)?;
            let final_history = probe.get(&["api", "docs", &id, "states"])?;
            ensure!(
                final_history
                    .get("states")
                    .and_then(Value::as_array)
                    .is_some_and(|states| states.len() == 1
                        && states[0].get("n").and_then(Value::as_u64) == Some(1)
                        && states[0].get("h").and_then(Value::as_str) == Some(&pristine.head.hash)),
                "creation head changed before adoption"
            );
            // This seed makes execute reject edits between admission and its first effect.
            journal.bind("expected_destination_state", &pristine)?;
            journal.set(
                ADMISSION,
                &Admission {
                    version: 1,
                    claim: claim_digest.clone(),
                    document_id: id.clone(),
                    pristine,
                    observations: journal
                        .get(OBSERVATION)?
                        .context("creation observations missing")?,
                },
            )?;
        }
        if let Some(known) = &known_id {
            ensure!(*known == id, "admitted document identity changed");
        }
        Ok(id)
    };
    let id = verify().context(UNRESOLVED)?;
    journal.set("document_id", &id)?;
    Ok(id)
}
