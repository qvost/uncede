use anyhow::{Context, Result};
use clap::Parser;
use serde::Serialize;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use uncede_artifact::*;
use uncede_check::{
    DisposableDestinationSession, EvaluateRequest, EvaluatedCandidate, GristReadConnection,
    Verdict, evaluate,
};

#[derive(Parser)]
#[command(
    name = "exitcheck",
    about = "Independently inspect a migrated Grist document against original evidence"
)]
struct Args {
    /// Indent JSON output for readability. Compact JSON is the default.
    #[arg(long, global = true)]
    pretty: bool,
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

#[derive(Serialize)]
struct EvaluationOutput<'a> {
    evaluation: &'a Digest,
    result: &'a EvaluatedCandidate,
}

fn write_json<W: Write, T: Serialize + ?Sized>(writer: W, value: &T, pretty: bool) -> Result<()> {
    let mut writer = BufWriter::with_capacity(64 * 1024, writer);
    if pretty {
        serde_json::to_writer_pretty(&mut writer, value)
    } else {
        serde_json::to_writer(&mut writer, value)
    }
    .context("serialize JSON output")?;
    writer.write_all(b"\n").context("write JSON output")?;
    writer.flush().context("flush JSON output")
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
            DisposableDestinationSession::authorize_copy_with_profile(
                &store,
                connection.clone(),
                &candidate,
                copy,
                contract.behavior_profile,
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
    write_json(
        io::stdout().lock(),
        &EvaluationOutput {
            evaluation: &evaluation_ref,
            result: &evaluation,
        },
        args.pretty,
    )?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn compact_and_pretty_preserve_all_report_fields() {
        let report = json!({
            "evaluation": "sha256:retained-report",
            "result": {
                "verdict": "partial",
                "findings": [{"obligation":"edit:formula", "status":"unresolved", "detail":"Missing source trace", "evidence":["sha256:observation"]}],
                "limitations": ["Source sharing is not reconstructed"],
                "destination": {"base_url":"http://localhost", "document_id":"test"},
                "state_before": null,
                "number": 9_007_199_254_740_993_u64
            }
        });
        for pretty in [false, true] {
            let mut bytes = Vec::new();
            write_json(&mut bytes, &report, pretty).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), report);
            assert!(bytes.ends_with(b"\n"));
            assert_eq!(
                bytes.iter().filter(|byte| **byte == b'\n').count() > 1,
                pretty
            );
        }
    }

    struct BrokenWriter {
        fail_flush: bool,
    }

    impl Write for BrokenWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.fail_flush {
                Ok(bytes.len())
            } else {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "write rejected"))
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("flush rejected"))
        }
    }

    struct InvalidValue;

    impl Serialize for InvalidValue {
        fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("serialization rejected"))
        }
    }

    #[test]
    fn output_and_serialization_failures_are_errors() {
        for pretty in [false, true] {
            for fail_flush in [false, true] {
                for value in [
                    json!({"ok": true}),
                    json!({"large": "x".repeat(128 * 1024)}),
                ] {
                    let error =
                        write_json(BrokenWriter { fail_flush }, &value, pretty).unwrap_err();
                    assert!(format!("{error:#}").contains(if fail_flush {
                        "flush rejected"
                    } else {
                        "write rejected"
                    }));
                }
            }
            let error = write_json(Vec::new(), &InvalidValue, pretty).unwrap_err();
            assert!(format!("{error:#}").contains("serialization rejected"));
        }
    }
}
