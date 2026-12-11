mod jobs;
mod output;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use output::{Output, emit};
use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::ExitCode,
};
use uncede_artifact::{
    BehaviorContract, BehaviorProfile, CandidateManifest, ContractInputs, Digest, ObjectStore,
    SourceScope, SourceTraceEvidence, read_reference, write_reference,
};
use uncede_capture::{
    CaptureBounds, DisposableSourceSession, NotionCaptureRequest, NotionConnection,
    ParentPageGrant, ProvisionFixtureRequest, RecordSourceTracesRequest, open_capture,
};
use uncede_check::{DisposableDestinationSession, EvaluateRequest, GristReadConnection, Verdict};
use uncede_migrate::{
    AssessRequest, BackupRequest, DestinationRowOrder, GristConnection, MigrateRequest,
    RestoreRequest,
};

#[derive(Parser)]
#[command(
    name = "uncede",
    version,
    about = "Capture Notion evidence, reconstruct Grist, and independently check preservation"
)]
struct Cli {
    /// Indent JSON output for readability. Compact JSON is the default.
    #[arg(long, global = true)]
    pretty: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum RowOrderArgument {
    SourceId,
    ReverseSourceId,
}

#[derive(Subcommand)]
enum Command {
    /// Retain bounded, immutable source observations.
    Capture {
        #[command(subcommand)]
        command: CaptureCommand,
    },
    /// Create and operate an explicitly disposable native Notion fixture.
    Notion {
        #[command(subcommand)]
        command: NotionCommand,
    },
    /// Validate a retained capture without contacting either service.
    Inspect {
        #[arg(long)]
        capture: PathBuf,
    },
    /// Freeze an independent behavior contract and a deterministic direct plan.
    Assess {
        #[arg(long)]
        capture: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Explicit supported behavior. Omitted keeps the legacy single-reference profile.
        #[arg(long, default_value = "v0-single-ref-int32-double")]
        behavior_profile: BehaviorProfile,
        /// Disclose unsupported formulas as frozen values. Never certifies edit behavior.
        #[arg(long)]
        materialize_unsupported_formulas: bool,
        /// Literal customer title used by the independently frozen rename probe.
        #[arg(long)]
        reference_rename: Option<String>,
        /// Deterministic destination row allocation, bound into the plan.
        #[arg(long, value_enum, default_value = "source-id")]
        destination_row_order: RowOrderArgument,
    },
    /// Create or resume a private destination, then run independent read-only checking.
    Migrate {
        #[arg(long)]
        run: PathBuf,
        /// Return after starting a detached migration and check job.
        #[arg(long)]
        background: bool,
        #[command(flatten)]
        destination: DestinationArgs,
    },
    /// Read the current migration job state for a run.
    Jobs {
        #[command(subcommand)]
        command: JobsCommand,
    },
    /// Internal detached worker entry point.
    #[command(hide = true)]
    JobWorker {
        #[arg(long)]
        run: PathBuf,
        #[arg(long)]
        job_id: String,
        #[arg(long, hide = true)]
        wait_for_launch: bool,
        #[command(flatten)]
        destination: DestinationArgs,
    },
    /// Independently read the actual destination. Writes require an explicit disposable copy.
    Check {
        #[arg(long)]
        run: PathBuf,
        #[arg(long, default_value = "GRIST_API_KEY")]
        token_env: String,
        /// Digest or reference in the run's object store, repeatable.
        #[arg(long)]
        source_trace: Vec<String>,
        /// Grant writes only to this existing, owner-restricted disposable copy.
        #[arg(long)]
        probe_copy: Option<String>,
    },
    /// Export a native .grist document and its bound source evidence into a portable directory.
    Backup {
        #[arg(long)]
        run: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value = "GRIST_API_KEY")]
        token_env: String,
    },
    /// Import a portable backup into a new private document without the original run journal.
    Restore {
        #[arg(long)]
        backup: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        destination: DestinationArgs,
    },
}

#[derive(Subcommand)]
enum JobsCommand {
    Status {
        #[arg(long)]
        run: PathBuf,
    },
}

#[derive(Subcommand)]
enum CaptureCommand {
    /// Read selected Notion data sources. The scope file contains instance and data_sources.
    Notion {
        #[arg(long, required_unless_present = "fixture", conflicts_with = "fixture")]
        scope: Option<PathBuf>,
        /// Use only the data sources returned by a completed notion setup.
        #[arg(long)]
        fixture: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
        /// Bounded property page size. Smaller pages exercise native continuation chains.
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=100))]
        property_page_size: u32,
        #[arg(long, default_value = "NOTION_TOKEN")]
        token_env: String,
    },
    /// Import a reproducible fixture. Synthetic origin is retained.
    Import {
        manifest: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum NotionCommand {
    /// Create Customers, Tasks, and fake records under exactly one empty test page.
    Setup {
        #[arg(long)]
        parent_page: String,
        #[arg(long)]
        out: PathBuf,
        /// Assert exclusive authority to create disposable fake data under this page.
        #[arg(long)]
        exclusive_disposable: bool,
        #[arg(long, default_value = "NOTION_TOKEN")]
        token_env: String,
    },
    /// Create an isolated task-owned child and one fixed development-native schema.
    SetupNative {
        #[arg(long)]
        parent_page: String,
        #[arg(long)]
        schema: uncede_capture::NativeFixtureSchema,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        exclusive_disposable: bool,
        #[arg(long, default_value = "NOTION_TOKEN")]
        token_env: String,
    },
    /// Record frozen edit steps in the exact collector-created fixture and restore them.
    Probe {
        #[arg(long)]
        capture: PathBuf,
        #[arg(long)]
        fixture: PathBuf,
        /// Existing assessed run. Native trace objects and a separate source journal go here.
        #[arg(long)]
        run: PathBuf,
        /// Assert exclusive writes to this disposable fixture during the trace session.
        #[arg(long)]
        exclusive_disposable: bool,
        #[arg(long, default_value = "NOTION_TOKEN")]
        token_env: String,
    },
}

#[derive(Args)]
struct DestinationArgs {
    #[arg(long)]
    grist_url: String,
    /// Existing workspace restricted to the authenticated owner.
    #[arg(long)]
    workspace: i64,
    #[arg(long, default_value = "GRIST_API_KEY")]
    token_env: String,
}

fn credential(name: &str) -> Result<String> {
    ensure!(
        !name.is_empty(),
        "credential environment variable name is empty"
    );
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(value),
        Ok(_) | Err(std::env::VarError::NotPresent) => {
            bail!("set runtime credential environment variable {name}")
        }
        Err(_) => bail!("runtime credential environment variable {name} is not Unicode"),
    }
}

fn reference(value: &str, kind: &str) -> Result<Digest> {
    if Path::new(value).is_file() {
        Ok(read_reference(Path::new(value), kind)?)
    } else {
        value.parse().map_err(anyhow::Error::msg)
    }
}

fn check_run(
    run: &Path,
    token_env: &str,
    traces: &[String],
    probe_copy: Option<&str>,
    pretty: bool,
) -> Result<u8> {
    let store = ObjectStore::new(run);
    let candidate_ref = read_reference(&run.join("candidate.ref"), "candidate")?;
    let candidate: CandidateManifest = store.read_json(&candidate_ref)?;
    let contract: BehaviorContract = store.read_json(&candidate.contract)?;
    let connection = GristReadConnection::new(
        &candidate.destination.base_url,
        Some(credential(token_env)?),
    )?;
    let source_traces = traces
        .iter()
        .map(|value| {
            store
                .read_json::<SourceTraceEvidence>(&reference(value, "source_trace")?)
                .map_err(Into::into)
        })
        .collect::<Result<Vec<_>>>()?;
    let probe = probe_copy
        .map(|copy| {
            DisposableDestinationSession::authorize_copy_with_profile(
                &store,
                connection.clone(),
                &candidate,
                copy,
                contract.behavior_profile,
            )
        })
        .transpose()?;
    let evaluation = uncede_check::evaluate(EvaluateRequest {
        store: &store,
        capture: &candidate.capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &source_traces,
        destination_probe: probe.as_ref(),
    })?;
    let evaluation_ref = evaluation.persist(&store)?;
    emit(
        &Output::Evaluation {
            evaluation: &evaluation_ref,
            result: &evaluation,
        },
        pretty,
    )?;
    Ok(match evaluation.verdict() {
        Verdict::Checked => 0,
        Verdict::Partial => 2,
    })
}

fn private_empty_directory(path: &Path) -> Result<()> {
    if path.exists() {
        ensure!(
            fs::symlink_metadata(path)?.file_type().is_dir(),
            "output must be a regular directory"
        );
        ensure!(
            fs::read_dir(path)?.next().is_none(),
            "output directory must be empty"
        );
    } else {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(path)?;
    }
    Ok(())
}

fn portable_backup(run: &Path, output: &Path, token_env: &str, pretty: bool) -> Result<u8> {
    private_empty_directory(output)?;
    let source = ObjectStore::new(run);
    let candidate_ref = read_reference(&run.join("candidate.ref"), "candidate")?;
    let candidate: CandidateManifest = source.read_json(&candidate_ref)?;
    let connection = GristConnection::new(&candidate.destination.base_url, credential(token_env)?)?;
    let result = uncede_migrate::backup(BackupRequest {
        run_dir: run,
        candidate: candidate_ref.clone(),
        connection: &connection,
        output: &output.join("document.grist"),
    })?;
    // Seal the bundle only after copying its immutable evidence. The recovery
    // journal and runtime credentials are never part of a portable backup.
    let destination = ObjectStore::new(output);
    let evidence =
        uncede_migrate::export_backup_evidence(&source, &destination, &result.backup_ref)?;
    for (kind, digest) in [
        ("capture", candidate.capture),
        ("contract", candidate.contract),
        ("plan", candidate.plan),
        ("candidate", candidate_ref),
    ] {
        write_reference(&output.join(format!("{kind}.ref")), kind, digest)?;
    }
    write_reference(
        &output.join("backup.ref"),
        "backup",
        result.backup_ref.clone(),
    )?;
    emit(
        &Output::Backup {
            backup: &result.backup_ref,
            directory: output,
            document: &output.join("document.grist"),
            objects: evidence.objects,
            object_bytes: evidence.bytes,
            scope: "Native destination document and manifest-bound capture, contract, plan, candidate, and backup state. Run journals, unreferenced objects, and separate checker reports are excluded. Source sharing is not reconstructed. No checker verdict is implied by backup success.",
        },
        pretty,
    )?;
    Ok(0)
}

fn migrate_and_check(run: &Path, destination: &DestinationArgs, pretty: bool) -> Result<u8> {
    let connection =
        GristConnection::new(&destination.grist_url, credential(&destination.token_env)?)?;
    uncede_migrate::migrate_candidate(MigrateRequest {
        run_dir: run,
        plan: read_reference(&run.join("plan.ref"), "plan")?,
        connection: &connection,
        workspace_id: destination.workspace,
    })?;
    check_run(run, &destination.token_env, &[], None, pretty)
}

fn launch_migration_job(run: &Path, destination: &DestinationArgs, pretty: bool) -> Result<u8> {
    let run = run
        .canonicalize()
        .context("resolve migration run directory")?;
    ensure!(run.is_dir(), "migration run path is not a directory");
    let token = credential(&destination.token_env)?;
    GristConnection::new(&destination.grist_url, token)?;
    let plan = read_reference(&run.join("plan.ref"), "plan")?;
    let binding = jobs::Binding {
        plan,
        destination: destination.grist_url.clone(),
        workspace: destination.workspace,
        token_env: destination.token_env.clone(),
    };
    let executable = std::env::current_exe().context("resolve Uncede executable")?;
    let worker_args = vec![
        OsString::from("job-worker"),
        OsString::from("--run"),
        run.as_os_str().to_owned(),
        OsString::from("--grist-url"),
        OsString::from(&destination.grist_url),
        OsString::from("--workspace"),
        OsString::from(destination.workspace.to_string()),
        OsString::from("--token-env"),
        OsString::from(&destination.token_env),
        OsString::from("--wait-for-launch"),
    ];
    let (initial_record, _launch_state) = jobs::launch(&run, binding, &executable, &worker_args)?;
    let (record, worker_alive) = jobs::status(&run)?.unwrap_or((initial_record, false));
    let state = match (&record.phase, worker_alive) {
        (jobs::Phase::Queued, true) => "queued",
        (jobs::Phase::Running, true) => "running",
        (jobs::Phase::Completed, _) => "completed",
        (jobs::Phase::Failed, _) => "failed",
        (jobs::Phase::Queued | jobs::Phase::Running, false) => "interrupted",
    };
    let directory = run.join(".uncede-jobs").join(&record.id);
    emit(
        &Output::MigrationJob {
            job: &record,
            state,
            worker_alive,
            result: &directory.join("result.json"),
            error: &directory.join("error.log"),
        },
        pretty,
    )?;
    Ok(0)
}

fn run(cli: Cli) -> Result<u8> {
    let pretty = cli.pretty;
    match cli.command {
        Command::Capture { command } => {
            let capture = match command {
                CaptureCommand::Notion {
                    scope,
                    fixture,
                    out,
                    property_page_size,
                    token_env,
                } => {
                    let (scope, profile): (SourceScope, BehaviorProfile) = match (scope, fixture) {
                        (Some(path), None) => (
                            serde_json::from_slice(&fs::read(path).context("read source scope")?)?,
                            BehaviorProfile::LegacyV0,
                        ),
                        (None, Some(path)) => {
                            if path.join("native-fixture.ref").exists() {
                                let fixture = uncede_capture::load_native_fixture(path)?;
                                (fixture.scope, fixture.behavior_profile)
                            } else {
                                (
                                    uncede_capture::load_provisioned_fixture(path)?.scope,
                                    BehaviorProfile::LegacyV0,
                                )
                            }
                        }
                        _ => bail!("select exactly one scope file or completed Notion fixture"),
                    };
                    let connection = NotionConnection::new(credential(&token_env)?)?;
                    uncede_capture::capture_notion_with_profile(
                        NotionCaptureRequest {
                            scope,
                            output: out,
                            bounds: CaptureBounds {
                                property_page_size,
                                ..CaptureBounds::default()
                            },
                        },
                        &connection,
                        profile,
                    )?
                }
                CaptureCommand::Import { manifest, out } => {
                    uncede_capture::import_fixture(manifest, out)?
                }
            };
            emit(
                &Output::Capture {
                    capture: &capture.root,
                    origin: &capture.manifest.origin,
                    store: capture.store.root(),
                    observations: capture.manifest.observations.len(),
                    limits: &capture.manifest.limits,
                    assumptions: &capture.manifest.assumptions,
                },
                pretty,
            )?;
            Ok(0)
        }
        Command::Notion { command } => match command {
            NotionCommand::SetupNative {
                parent_page,
                schema,
                out,
                exclusive_disposable,
                token_env,
            } => {
                let grant = ParentPageGrant::authorize(&parent_page, exclusive_disposable)?;
                let connection = NotionConnection::new(credential(&token_env)?)?;
                let fixture = uncede_capture::provision_native_fixture(
                    ProvisionFixtureRequest {
                        grant,
                        output: out.clone(),
                        bounds: CaptureBounds::default(),
                    },
                    schema,
                    &connection,
                )?;
                emit(
                    &Output::NotionNativeSetup {
                        fixture: &fixture,
                        directory: &out,
                        preservation: "not evaluated",
                    },
                    pretty,
                )?;
                Ok(0)
            }
            NotionCommand::Setup {
                parent_page,
                out,
                exclusive_disposable,
                token_env,
            } => {
                let grant = ParentPageGrant::authorize(&parent_page, exclusive_disposable)?;
                let connection = NotionConnection::new(credential(&token_env)?)?;
                let fixture = uncede_capture::provision_customers_tasks(
                    ProvisionFixtureRequest {
                        grant,
                        output: out.clone(),
                        bounds: CaptureBounds::default(),
                    },
                    &connection,
                )?;
                emit(
                    &Output::NotionSetup {
                        fixture: &fixture,
                        directory: &out,
                        preservation: "not evaluated",
                    },
                    pretty,
                )?;
                Ok(0)
            }
            NotionCommand::Probe {
                capture,
                fixture,
                run,
                exclusive_disposable,
                token_env,
            } => {
                let sealed = open_capture(capture)?;
                let store = ObjectStore::new(&run);
                let digest = read_reference(&run.join("contract.ref"), "contract")?;
                let contract: BehaviorContract = store.read_json(&digest)?;
                let frozen = uncede_check::freeze_with_profile(
                    &sealed.store,
                    &sealed.root,
                    &contract.inputs,
                    contract.behavior_profile,
                )?;
                ensure!(
                    serde_json::to_vec(&contract)? == serde_json::to_vec(&frozen)?,
                    "run contract differs from independent frozen obligations"
                );
                let session = DisposableSourceSession::authorize_fixture(
                    fixture,
                    &sealed,
                    exclusive_disposable,
                )?;
                let connection = NotionConnection::new(credential(&token_env)?)?;
                let result = uncede_capture::record_source_traces(
                    RecordSourceTracesRequest {
                        capture: &sealed,
                        contract: &contract,
                        session: &session,
                        output: run,
                        bounds: CaptureBounds::default(),
                    },
                    &connection,
                )?;
                let code = if !result.restoration_verified {
                    1
                } else if result.complete {
                    0
                } else {
                    2
                };
                emit(
                    &Output::NotionProbe {
                        source_traces: &result,
                        preservation: "not evaluated; supply retained traces to independent checking",
                    },
                    pretty,
                )?;
                Ok(code)
            }
        },
        Command::Inspect { capture } => {
            let sealed = open_capture(capture)?;
            emit(
                &Output::Inspect {
                    capture: &sealed.root,
                    manifest: &sealed.manifest,
                    integrity: "verified",
                    behavior: "not evaluated",
                },
                pretty,
            )?;
            Ok(0)
        }
        Command::Assess {
            capture,
            out,
            behavior_profile,
            materialize_unsupported_formulas,
            reference_rename,
            destination_row_order,
        } => {
            let sealed = open_capture(&capture)?;
            let contract = uncede_check::freeze_with_profile(
                &sealed.store,
                &sealed.root,
                &ContractInputs { reference_rename },
                behavior_profile,
            )?;
            let contract_ref = Digest::of(&serde_json::to_vec(&contract)?);
            let assessment = uncede_migrate::assess_frozen_with_allocation(
                AssessRequest {
                    capture_store: capture,
                    capture: sealed.root,
                    contract: contract_ref,
                    output: out.clone(),
                    materialize_unsupported_formulas,
                },
                &contract,
                match destination_row_order {
                    RowOrderArgument::SourceId => DestinationRowOrder::SourceId,
                    RowOrderArgument::ReverseSourceId => DestinationRowOrder::ReverseSourceId,
                },
            )?;
            emit(
                &Output::Assess {
                    run: &out,
                    assessment: &assessment,
                },
                pretty,
            )?;
            Ok(if assessment.ready { 0 } else { 3 })
        }
        Command::Migrate {
            run,
            background,
            destination,
        } => {
            if background {
                launch_migration_job(&run, &destination, pretty)
            } else {
                migrate_and_check(&run, &destination, pretty)
            }
        }
        Command::Jobs { command } => match command {
            JobsCommand::Status { run } => {
                let run = run
                    .canonicalize()
                    .context("resolve migration run directory")?;
                match jobs::status(&run)? {
                    Some((record, worker_alive)) => {
                        let state = match (&record.phase, worker_alive) {
                            (jobs::Phase::Queued, true) => "queued",
                            (jobs::Phase::Running, true) => "running",
                            (jobs::Phase::Completed, _) => "completed",
                            (jobs::Phase::Failed, _) => "failed",
                            (jobs::Phase::Queued | jobs::Phase::Running, false) => "interrupted",
                        };
                        let directory = run.join(".uncede-jobs").join(&record.id);
                        emit(
                            &Output::MigrationJob {
                                job: &record,
                                state,
                                worker_alive,
                                result: &directory.join("result.json"),
                                error: &directory.join("error.log"),
                            },
                            pretty,
                        )?;
                        Ok(if state == "failed" || state == "interrupted" {
                            1
                        } else {
                            0
                        })
                    }
                    None => bail!("no background migration job exists for this run"),
                }
            }
        },
        Command::JobWorker {
            run,
            job_id,
            wait_for_launch,
            destination,
        } => {
            if wait_for_launch {
                let mut ready = [0_u8; 1];
                std::io::stdin()
                    .read_exact(&mut ready)
                    .context("migration worker launch handshake interrupted")?;
            }
            jobs::worker_start(&run, &job_id)?;
            let code = match migrate_and_check(&run, &destination, false) {
                Ok(code) => code,
                Err(error) => {
                    eprintln!("uncede: {error:#}");
                    1
                }
            };
            jobs::worker_finish(&run, &job_id, code)?;
            Ok(code)
        }
        Command::Check {
            run,
            token_env,
            source_trace,
            probe_copy,
        } => check_run(
            &run,
            &token_env,
            &source_trace,
            probe_copy.as_deref(),
            pretty,
        ),
        Command::Backup {
            run,
            out,
            token_env,
        } => portable_backup(&run, &out, &token_env, pretty),
        Command::Restore {
            backup,
            out,
            destination,
        } => {
            let connection =
                GristConnection::new(&destination.grist_url, credential(&destination.token_env)?)?;
            let result = uncede_migrate::restore_backup(RestoreRequest {
                backup_store: &backup,
                backup: read_reference(&backup.join("backup.ref"), "backup")?,
                output: &out,
                connection: &connection,
                workspace_id: destination.workspace,
            })?;
            for (kind, digest) in [
                ("capture", &result.candidate.capture),
                ("contract", &result.candidate.contract),
                ("plan", &result.candidate.plan),
            ] {
                write_reference(&out.join(format!("{kind}.ref")), kind, digest.clone())?;
            }
            // A later owner edit may legitimately differ from the historical
            // source. Restoration alone must not mint a preservation verdict.
            emit(
                &Output::Restore {
                    candidate: &result.candidate_ref,
                    destination: &result.candidate.destination,
                    run: &out,
                    restoration: "native import completed",
                    preservation: "not evaluated",
                },
                pretty,
            )?;
            Ok(0)
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("uncede: {error:#}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_is_default_and_pretty_is_global() {
        let base = ["uncede", "inspect", "--capture", "capture"];
        assert!(!Cli::try_parse_from(base).unwrap().pretty);
        assert!(
            Cli::try_parse_from(["uncede", "--pretty", "inspect", "--capture", "capture"])
                .unwrap()
                .pretty
        );
        assert!(
            Cli::try_parse_from([
                "uncede",
                "migrate",
                "--run",
                "run",
                "--background",
                "--grist-url",
                "http://127.0.0.1:8484",
                "--workspace",
                "1"
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["uncede", "jobs", "status", "--run", "run"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "uncede",
                "job-worker",
                "--run",
                "run",
                "--job-id",
                "a17f9538-91fb-4683-8570-e418313f650d",
                "--grist-url",
                "http://127.0.0.1:8484",
                "--workspace",
                "1",
                "--wait-for-launch",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["uncede", "inspect", "--capture", "capture", "--pretty"])
                .unwrap()
                .pretty
        );
        assert!(
            Cli::try_parse_from([
                "uncede", "capture", "import", "fixture", "--out", "capture", "--pretty",
            ])
            .unwrap()
            .pretty
        );
    }

    #[test]
    fn assessment_accepts_declared_probe_input_and_allocation() {
        let cli = Cli::try_parse_from([
            "uncede",
            "assess",
            "--capture",
            "capture",
            "--out",
            "run",
            "--reference-rename",
            "South renamed",
            "--destination-row-order",
            "reverse-source-id",
        ])
        .unwrap();
        let Command::Assess {
            reference_rename,
            destination_row_order,
            ..
        } = cli.command
        else {
            panic!("expected assessment");
        };
        assert_eq!(reference_rename.as_deref(), Some("South renamed"));
        assert!(matches!(
            destination_row_order,
            RowOrderArgument::ReverseSourceId
        ));
        assert!(
            Cli::try_parse_from([
                "uncede",
                "assess",
                "--capture",
                "capture",
                "--out",
                "run",
                "--destination-row-order",
                "random",
            ])
            .is_err()
        );
    }
}
