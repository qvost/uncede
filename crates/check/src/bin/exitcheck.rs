use anyhow::{Context, Result};
use clap::Parser;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use uncede_artifact::*;
use uncede_check::{
    DisposableDestinationSession, EvaluateRequest, GristReadConnection, Verdict, evaluate,
};

#[derive(Parser)]
#[command(
    name = "exitcheck",
    about = "Independently inspect a migrated Grist document against original evidence"
)]
struct Args {
    #[arg(long)]
    store: PathBuf,
    #[arg(long)]
    capture: String,
    #[arg(long)]
    candidate: String,
    #[arg(long)]
    contract: Option<String>,
    #[arg(long, default_value = "GRIST_API_KEY")]
    token_env: String,
    #[arg(long)]
    source_trace: Vec<String>,
    /// Explicitly grant writes to this existing, owner-restricted disposable copy.
    #[arg(long)]
    probe_copy: Option<String>,
}

fn reference(value: &str, kind: &str) -> Result<Digest> {
    if Path::new(value).is_file() {
        Ok(read_reference(Path::new(value), kind)?)
    } else {
        Digest::try_from(value.to_owned()).map_err(anyhow::Error::msg)
    }
}

fn run(args: Args) -> Result<Verdict> {
    let store = ObjectStore::new(args.store);
    let capture = reference(&args.capture, "capture")?;
    let candidate: CandidateManifest =
        store.read_json(&reference(&args.candidate, "candidate")?)?;
    let contract_digest = match args.contract {
        Some(value) => reference(&value, "contract")?,
        None => candidate.contract.clone(),
    };
    let contract: BehaviorContract = store.read_json(&contract_digest)?;
    let token = match std::env::var(&args.token_env) {
        Ok(value) if !value.is_empty() => Some(value),
        Ok(_) | Err(std::env::VarError::NotPresent) => None,
        Err(_) => anyhow::bail!("runtime credential environment variable is not Unicode"),
    };
    let connection = GristReadConnection::new(&candidate.destination.base_url, token)?;
    let traces = args
        .source_trace
        .iter()
        .map(|value| {
            store.read_json::<SourceTraceEvidence>(
                &reference(value, "source_trace")
                    .map_err(|e| ArtifactError::Invalid(e.to_string()))?,
            )
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let session = args
        .probe_copy
        .as_deref()
        .map(|copy| {
            DisposableDestinationSession::authorize_copy(
                &store,
                connection.clone(),
                &candidate,
                copy,
            )
        })
        .transpose()?;
    let evaluation = evaluate(EvaluateRequest {
        store: &store,
        capture: &capture,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &traces,
        destination_probe: session.as_ref(),
    })
    .context("independent evaluation failed")?;
    let evaluation_ref = evaluation.persist(&store)?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"evaluation":evaluation_ref,"result":evaluation})
        )?
    );
    Ok(evaluation.verdict())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(Verdict::Checked) => ExitCode::SUCCESS,
        Ok(Verdict::Partial) => ExitCode::from(2),
        Err(error) => {
            eprintln!("exitcheck: {error:#}");
            ExitCode::from(1)
        }
    }
}
