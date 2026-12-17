//! Direct Notion-to-Grist reconstruction and recoverable destination writes.
//!
//! This crate stages candidates. Only the independent checking crate can issue a verdict.

mod create;
mod grist;
mod journal;
mod lower;
mod numeric;

pub use grist::GristConnection;
pub use lower::{Column, ColumnKind, DesiredRow, DestinationRowOrder, Plan, PlannedTable};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
use uncede_artifact::{
    BackupManifest, BehaviorContract, CandidateManifest, CaptureManifest, DestinationIdentity,
    Digest, FORMAT_VERSION, ObjectStore, now_ms, write_reference,
};

pub struct AssessRequest {
    pub capture_store: PathBuf,
    pub capture: Digest,
    pub contract: Digest,
    pub output: PathBuf,
    pub materialize_unsupported_formulas: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Assessment {
    pub plan: Digest,
    pub contract: Digest,
    pub ready: bool,
    pub blockers: Vec<String>,
    pub disclosures: Vec<String>,
}

/// Assessment freezes no expectations itself. The caller supplies a contract from Checking.
pub fn assess(request: AssessRequest) -> Result<Assessment> {
    let source = ObjectStore::new(&request.capture_store);
    let contract: BehaviorContract = source.read_json(&request.contract)?;
    assess_frozen(request, &contract)
}

/// Accepts an independently frozen contract without modifying sealed source evidence.
pub fn assess_frozen(request: AssessRequest, contract: &BehaviorContract) -> Result<Assessment> {
    assess_frozen_with_allocation(request, contract, DestinationRowOrder::SourceId)
}

/// Binds an explicit destination row allocation to the reconstructible migration plan.
pub fn assess_frozen_with_allocation(
    request: AssessRequest,
    contract: &BehaviorContract,
    destination_row_order: DestinationRowOrder,
) -> Result<Assessment> {
    let contract_bytes = serde_json::to_vec(contract)?;
    ensure!(
        Digest::of(&contract_bytes) == request.contract,
        "supplied contract differs from its digest"
    );
    let source = ObjectStore::new(&request.capture_store);
    let store = ObjectStore::new(&request.output);
    copy_capture_graph(&source, &store, &request.capture)?;
    ensure!(
        store.put(&contract_bytes)? == request.contract,
        "stored contract differs from its supplied digest"
    );
    drop(contract_bytes);
    let plan = lower::lower(
        &store,
        request.capture.clone(),
        request.contract.clone(),
        contract,
        request.materialize_unsupported_formulas,
        destination_row_order,
    )?;
    let digest = store.put_json(&plan)?;
    ensure_reference(
        &request.output.join("capture.ref"),
        "capture",
        request.capture,
    )?;
    ensure_reference(
        &request.output.join("contract.ref"),
        "contract",
        request.contract.clone(),
    )?;
    ensure_reference(&request.output.join("plan.ref"), "plan", digest.clone())?;
    Ok(Assessment {
        plan: digest,
        contract: request.contract,
        ready: plan.blockers.is_empty(),
        blockers: plan.blockers,
        disclosures: plan.disclosures,
    })
}

pub fn load_plan(run_dir: &Path, digest: &Digest) -> Result<Plan> {
    let store = ObjectStore::new(run_dir);
    let plan: Plan = store.read_json(digest)?;
    ensure!(
        plan.format_version == FORMAT_VERSION,
        "unsupported migration plan version"
    );
    let contract: BehaviorContract = store.read_json(&plan.contract)?;
    ensure!(
        Digest::of(&serde_json::to_vec(&contract)?) == plan.contract,
        "stored contract digest differs from plan"
    );
    let reconstructed = lower::lower(
        &store,
        plan.capture.clone(),
        plan.contract.clone(),
        &contract,
        plan.materialize_unsupported_formulas,
        plan.destination_row_order,
    )?;
    ensure!(
        serde_json::to_vec(&plan)? == serde_json::to_vec(&reconstructed)?,
        "plan does not match source evidence and this compiler build"
    );
    Ok(plan)
}

pub struct MigrateRequest<'a> {
    pub run_dir: &'a Path,
    pub plan: Digest,
    pub connection: &'a GristConnection,
    pub workspace_id: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CandidateResult {
    pub candidate: CandidateManifest,
    pub candidate_ref: Digest,
}

/// Creates or resumes the same new document. It never labels a candidate Checked.
/// Creation recovery trusts the owner not to copy its marker onto a replacement
/// document and reassign the alias. Owner-only ACLs do not prove that premise.
pub fn migrate_candidate(request: MigrateRequest<'_>) -> Result<CandidateResult> {
    let mut journal = journal::Journal::open(request.run_dir)?;
    let plan = load_plan(request.run_dir, &request.plan)?;
    ensure!(
        plan.blockers.is_empty(),
        "assessment is blocked: {}",
        plan.blockers.join("; ")
    );
    let effects = journal::effects(&plan)?;
    let owner = request.connection.owner()?;
    journal.prepare(
        &request.plan,
        request.connection.base_url(),
        request.workspace_id,
        owner,
        &effects,
    )?;
    let run_id = journal.run_id()?;
    let workspace_access = request
        .connection
        .private_workspace(request.workspace_id, owner)?;
    journal.set("workspace_access_before_creation", &workspace_access)?;
    let document = create::obtain_document(
        &mut journal,
        &ObjectStore::new(request.run_dir),
        request.connection,
        request.workspace_id,
        owner,
        &run_id,
        &request.plan,
    )?;
    let metadata =
        request
            .connection
            .json(reqwest::Method::GET, &["api", "docs", &document], None)?;
    ensure!(
        metadata.get("id").and_then(Value::as_str) == Some(&document),
        "destination document identity mismatch"
    );
    ensure!(
        metadata.pointer("/workspace/id").and_then(Value::as_i64) == Some(request.workspace_id),
        "destination moved to a different workspace"
    );
    let access = request.connection.private_document(&document, owner)?;
    journal.set("document_access_before_import", &access)?;
    journal.execute(request.connection, &document, owner, &effects)?;
    let candidate = CandidateManifest {
        format_version: FORMAT_VERSION,
        capture: plan.capture,
        contract: plan.contract,
        plan: request.plan,
        run_id,
        destination: DestinationIdentity {
            base_url: request.connection.base_url().into(),
            document_id: document,
        },
        tables: plan.tables.into_iter().map(|t| t.mapping).collect(),
        created_ms: journal
            .get("created_ms")?
            .context("run creation time missing")?,
    };
    let store = ObjectStore::new(request.run_dir);
    let candidate_ref = store.put_json(&candidate)?;
    ensure_reference(
        &request.run_dir.join("candidate.ref"),
        "candidate",
        candidate_ref.clone(),
    )?;
    journal.set("candidate", &candidate_ref)?;
    Ok(CandidateResult {
        candidate,
        candidate_ref,
    })
}

pub struct BackupRequest<'a> {
    pub run_dir: &'a Path,
    pub candidate: Digest,
    pub connection: &'a GristConnection,
    /// A native .grist file is published without overwriting an existing file.
    pub output: &'a Path,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupResult {
    pub backup: BackupManifest,
    pub backup_ref: Digest,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupEvidenceStats {
    pub objects: usize,
    pub bytes: u64,
}

/// Copies only the native backup and the evidence graph bound by its manifest.
pub fn export_backup_evidence(
    source: &ObjectStore,
    destination: &ObjectStore,
    root: &Digest,
) -> Result<BackupEvidenceStats> {
    let backup: BackupManifest = source.read_json(root)?;
    ensure!(
        backup.format_version == FORMAT_VERSION,
        "unsupported backup version"
    );
    let candidate: CandidateManifest = source.read_json(&backup.candidate)?;
    let mut objects = BTreeSet::from([
        root.clone(),
        backup.candidate,
        backup.document_blob,
        candidate.capture.clone(),
        candidate.contract,
        candidate.plan,
    ]);
    objects.extend(backup.evidence_roots);
    let mut pending = Some(candidate.capture);
    let mut seen = BTreeSet::new();
    while let Some(digest) = pending.take() {
        ensure!(seen.insert(digest.clone()), "capture ancestry cycle");
        let capture: CaptureManifest = source.read_json(&digest)?;
        capture.validate(source)?;
        objects.insert(digest);
        objects.extend(capture.observations.into_iter().map(|r| r.response.body));
        pending = capture.parent;
    }
    let mut bytes = 0;
    for digest in &objects {
        let body = source.read(digest)?;
        bytes += body.len() as u64;
        destination.put(&body)?;
    }
    Ok(BackupEvidenceStats {
        objects: objects.len(),
        bytes,
    })
}

pub fn backup(request: BackupRequest<'_>) -> Result<BackupResult> {
    let _lock = journal::Journal::open(request.run_dir)?;
    let store = ObjectStore::new(request.run_dir);
    let candidate: CandidateManifest = store.read_json(&request.candidate)?;
    ensure!(
        candidate.destination.base_url == request.connection.base_url(),
        "backup connection differs from candidate destination"
    );
    let owner = request.connection.owner()?;
    request
        .connection
        .private_document(&candidate.destination.document_id, owner)?;
    let before = request
        .connection
        .observe(&candidate.destination.document_id)?;
    let bytes = request
        .connection
        .download(&candidate.destination.document_id)?;
    let after = request
        .connection
        .observe(&candidate.destination.document_id)?;
    ensure!(
        before == after,
        "destination changed during backup; no backup was published"
    );
    validate_sqlite(request.run_dir, &bytes)?;
    let document_blob = store.put(&bytes)?;
    let state = store.put_json(&after)?;
    let backup = BackupManifest {
        format_version: FORMAT_VERSION,
        candidate: request.candidate,
        document_blob,
        destination_profile: "native Grist SQLite; server release not independently observed"
            .into(),
        created_ms: now_ms(),
        evidence_roots: vec![candidate.capture, candidate.contract, candidate.plan, state],
    };
    let backup_ref = store.put_json(&backup)?;
    publish_new_file(request.output, &bytes)?;
    Ok(BackupResult { backup, backup_ref })
}

pub struct RestoreRequest<'a> {
    pub backup_store: &'a Path,
    pub backup: Digest,
    pub output: &'a Path,
    pub connection: &'a GristConnection,
    pub workspace_id: i64,
}

/// Imports a verified native backup into a new private workspace document.
/// This returns an unevaluated candidate; checking must inspect the restored state.
pub fn restore_backup(request: RestoreRequest<'_>) -> Result<CandidateResult> {
    let source = ObjectStore::new(request.backup_store);
    let backup: BackupManifest = source.read_json(&request.backup)?;
    ensure!(
        backup.format_version == FORMAT_VERSION,
        "unsupported backup format version"
    );
    let original: CandidateManifest = source.read_json(&backup.candidate)?;
    let bytes = source.read(&backup.document_blob)?;
    ensure!(
        bytes.len() <= 512 * 1024 * 1024,
        "backup exceeds v0 size bound"
    );
    ensure!(
        bytes.starts_with(b"SQLite format 3\0"),
        "backup is not a native Grist SQLite file"
    );
    let journal = journal::Journal::open(request.output)?;
    validate_sqlite(request.output, &bytes)?;
    let owner = request.connection.owner()?;
    journal.bind("restore_backup", &request.backup)?;
    journal.bind("base_url", &request.connection.base_url().to_owned())?;
    journal.bind("workspace", &request.workspace_id)?;
    journal.bind("owner", &owner)?;
    let run_id = journal.run_id()?;
    let access = request
        .connection
        .private_workspace(request.workspace_id, owner)?;
    journal.set("workspace_access_before_creation", &access)?;
    let document = if let Some(id) = journal.get::<String>("document_id")? {
        id
    } else {
        ensure!(
            !journal
                .get::<bool>("restore_creation_intent")?
                .unwrap_or(false),
            "restore document creation outcome is ambiguous; do not import again blindly"
        );
        journal.set("restore_creation_intent", &true)?;
        let id = request.connection.import(request.workspace_id, bytes)?;
        journal.set("document_id", &id)?;
        id
    };
    let metadata =
        request
            .connection
            .json(reqwest::Method::GET, &["api", "docs", &document], None)?;
    ensure!(
        metadata.get("id").and_then(Value::as_str) == Some(&document),
        "restored document identity mismatch"
    );
    ensure!(
        metadata.pointer("/workspace/id").and_then(Value::as_i64) == Some(request.workspace_id),
        "restored document belongs to a different workspace"
    );
    request.connection.private_document(&document, owner)?;
    let state = request.connection.observe(&document)?;
    if let Some(previous) = journal.get::<grist::RemoteState>("restored_state")? {
        ensure!(
            previous == state,
            "restored document changed; preserve edits and check its new state"
        );
    } else {
        journal.set("restored_state", &state)?;
    }
    let store = ObjectStore::new(request.output);
    copy_capture_graph(&source, &store, &original.capture)?;
    for digest in [
        &original.contract,
        &original.plan,
        &backup.candidate,
        &backup.document_blob,
        &request.backup,
    ] {
        store.copy_object_from(&source, digest)?;
    }
    for digest in &backup.evidence_roots {
        store.copy_object_from(&source, digest)?;
    }
    let candidate = CandidateManifest {
        format_version: FORMAT_VERSION,
        capture: original.capture,
        contract: original.contract,
        plan: original.plan,
        run_id,
        destination: DestinationIdentity {
            base_url: request.connection.base_url().into(),
            document_id: document,
        },
        tables: original.tables,
        created_ms: journal
            .get("created_ms")?
            .context("restore creation time missing")?,
    };
    let candidate_ref = store.put_json(&candidate)?;
    ensure_reference(
        &request.output.join("candidate.ref"),
        "candidate",
        candidate_ref.clone(),
    )?;
    journal.set("candidate", &candidate_ref)?;
    Ok(CandidateResult {
        candidate,
        candidate_ref,
    })
}

fn copy_capture_graph(
    source: &ObjectStore,
    destination: &ObjectStore,
    root: &Digest,
) -> Result<()> {
    let mut pending = vec![root.clone()];
    let mut seen = BTreeSet::new();
    let mut copied_bodies = BTreeSet::new();
    while let Some(digest) = pending.pop() {
        ensure!(seen.insert(digest.clone()), "capture ancestry cycle");
        let bytes = source.read(&digest)?;
        let capture: CaptureManifest = serde_json::from_slice(&bytes)?;
        // Reuse each verified body across receipts and ancestors in this copy.
        // A new traversal verifies it again, including when destination == source.
        capture.validate_with_body(|body| {
            if !copied_bodies.contains(body) {
                destination.put(&source.read(body)?)?;
                copied_bodies.insert(body.clone());
            }
            Ok(())
        })?;
        destination.put(&bytes)?;
        if let Some(parent) = capture.parent {
            pending.push(parent);
        }
    }
    Ok(())
}

fn ensure_reference(path: &Path, kind: &str, digest: Digest) -> Result<()> {
    if path.exists() {
        ensure!(
            uncede_artifact::read_reference(path, kind)? == digest,
            "existing {kind} reference differs; choose another output directory"
        );
    } else {
        write_reference(path, kind, digest)?;
    }
    Ok(())
}

fn publish_new_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".uncede-{}.partial", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<()> {
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // link is atomic and fails if the destination exists, unlike rename-overwrite.
        fs::hard_link(&temporary, path)
            .context("backup output already exists or cannot be published atomically")?;
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    let _ = fs::remove_file(&temporary);
    result
}

fn validate_sqlite(directory: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = directory.join(format!(".validate-{}.sqlite", uuid::Uuid::new_v4()));
    publish_new_file(&temporary, bytes)?;
    let result = (|| -> Result<()> {
        let db = rusqlite::Connection::open_with_flags(
            &temporary,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let check: String = db.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        ensure!(check == "ok", "native backup failed SQLite integrity check");
        for table in ["_grist_Tables", "_grist_Tables_column", "_grist_DocInfo"] {
            let exists: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
                [table],
                |row| row.get(0),
            )?;
            ensure!(exists, "native backup is missing Grist metadata");
        }
        Ok(())
    })();
    let _ = fs::remove_file(temporary);
    result
}

#[cfg(test)]
mod protocol_tests;

#[cfg(test)]
mod assessment_tests;

#[cfg(test)]
mod capture_graph_tests {
    use super::*;
    use serde_json::json;

    fn capture(store: &ObjectStore, body: &Digest, parent: Option<Digest>) -> Digest {
        let receipt = |id: &str| {
            json!({
                "id": id,
                "kind": {"type": "rows", "data_source": "source"},
                "observed_ms": 1,
                "request": {"method": "POST", "path": "/query", "body": null},
                "response": {"status": 200, "body": body},
                "enumeration": null
            })
        };
        let manifest: CaptureManifest = serde_json::from_value(json!({
            "format_version": 1,
            "origin": "synthetic",
            "api_version": "test",
            "scope": {"instance": "test", "data_sources": ["source"]},
            "interval": {"started_ms": 1, "finished_ms": 1},
            "observations": [receipt("one"), receipt("two")],
            "parent": parent
        }))
        .unwrap();
        store.put_json(&manifest).unwrap()
    }

    #[test]
    fn shared_bodies_copy_with_complete_ancestry_and_reverify_on_each_operation() {
        let directory = std::env::temp_dir().join(format!("uncede-graph-{}", uuid::Uuid::new_v4()));
        let source = ObjectStore::new(directory.join("source"));
        let destination = ObjectStore::new(directory.join("destination"));
        let body = source.put(b"shared response").unwrap();
        let parent = capture(&source, &body, None);
        let child = capture(&source, &body, Some(parent.clone()));

        copy_capture_graph(&source, &destination, &child).unwrap();
        let actual: BTreeSet<_> = fs::read_dir(destination.root().join("objects"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        let expected: BTreeSet<_> = [&body, &parent, &child]
            .into_iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(destination.read(&body).unwrap(), b"shared response");

        let destination_body = destination.root().join("objects").join(body.as_str());
        fs::write(&destination_body, b"corrupt destination").unwrap();
        assert!(copy_capture_graph(&source, &destination, &child).is_err());
        fs::write(&destination_body, b"shared response").unwrap();
        fs::write(
            source.root().join("objects").join(body.as_str()),
            b"corrupt source",
        )
        .unwrap();
        assert!(copy_capture_graph(&source, &destination, &child).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shared_body_does_not_skip_later_receipt_envelope_validation() {
        let directory = std::env::temp_dir().join(format!("uncede-graph-{}", uuid::Uuid::new_v4()));
        let source = ObjectStore::new(directory.join("source"));
        let destination = ObjectStore::new(directory.join("destination"));
        let body = source.put(b"shared response").unwrap();
        let root = capture(&source, &body, None);
        let mut manifest: CaptureManifest = source.read_json(&root).unwrap();
        manifest.observations[1]
            .response
            .headers
            .insert("Authorization".into(), "test".into());
        let invalid = source.put_json(&manifest).unwrap();
        assert!(copy_capture_graph(&source, &destination, &invalid).is_err());
        assert!(destination.read(&invalid).is_err());
        fs::remove_dir_all(directory).unwrap();
    }
}
