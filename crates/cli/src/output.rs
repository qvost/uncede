use crate::jobs;
use anyhow::{Context, Result};
use serde::Serialize;
use std::{
    io::{self, BufWriter, Write},
    path::Path,
};
use uncede_artifact::{CaptureLimit, CaptureManifest, DestinationIdentity, Digest, EvidenceOrigin};
use uncede_capture::{ProvisionedFixture, ProvisionedNativeFixture, RecordedSourceTraces};
use uncede_check::EvaluatedCandidate;
use uncede_migrate::Assessment;

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Output<'a> {
    Capture {
        capture: &'a Digest,
        origin: &'a EvidenceOrigin,
        store: &'a Path,
        observations: usize,
        limits: &'a [CaptureLimit],
        assumptions: &'a [String],
    },
    NotionSetup {
        fixture: &'a ProvisionedFixture,
        directory: &'a Path,
        preservation: &'static str,
    },
    NotionNativeSetup {
        fixture: &'a ProvisionedNativeFixture,
        directory: &'a Path,
        preservation: &'static str,
    },
    NotionProbe {
        source_traces: &'a RecordedSourceTraces,
        preservation: &'static str,
    },
    Inspect {
        capture: &'a Digest,
        manifest: &'a CaptureManifest,
        integrity: &'static str,
        behavior: &'static str,
    },
    Assess {
        run: &'a Path,
        assessment: &'a Assessment,
    },
    Evaluation {
        evaluation: &'a Digest,
        result: &'a EvaluatedCandidate,
    },
    Backup {
        backup: &'a Digest,
        directory: &'a Path,
        document: &'a Path,
        objects: usize,
        object_bytes: u64,
        scope: &'static str,
    },
    Restore {
        candidate: &'a Digest,
        destination: &'a DestinationIdentity,
        run: &'a Path,
        restoration: &'static str,
        preservation: &'static str,
    },
    MigrationJob {
        job: &'a jobs::Record,
        state: &'static str,
        worker_alive: bool,
        result: &'a Path,
        error: &'a Path,
    },
}

pub(crate) fn emit(value: &Output<'_>, pretty: bool) -> Result<()> {
    write_json(io::stdout().lock(), value, pretty)
}

fn write_json<W: Write, T: Serialize + ?Sized>(writer: W, value: &T, pretty: bool) -> Result<()> {
    // Buffer the serializer's small writes without copying the complete report.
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[derive(Serialize)]
    struct Report<'a> {
        evaluation: &'a Digest,
        result: &'a Value,
    }

    #[test]
    fn compact_and_pretty_preserve_the_complete_borrowed_report() {
        let evaluation = Digest::of(b"evaluation");
        let result = json!({
            "format_version": 1,
            "verdict": "partial",
            "findings": [
                {"obligation":"reference:acme", "status":"changed", "detail":"Wrong customer", "evidence":["sha256:source", "sha256:destination"]},
                {"obligation":"formula:estimate", "status":"unresolved", "detail":"Missing native source trace", "evidence":[]}
            ],
            "limitations": ["Synthetic source evidence", "Source sharing is not reconstructed"],
            "state_before": null,
            "state_after": "unchanged",
            "checker_build": "independent-build",
            "unicode": "Acme \u{2603}",
            "escaped": "line one\nline two\t\"quoted\"",
            "number": 9_007_199_254_740_993_u64
        });
        let report = Report {
            evaluation: &evaluation,
            result: &result,
        };
        let expected = json!({"evaluation": evaluation, "result": result});
        let mut compact = Vec::new();
        let mut pretty = Vec::new();
        write_json(&mut compact, &report, false).unwrap();
        write_json(&mut pretty, &report, true).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&compact).unwrap(), expected);
        assert_eq!(serde_json::from_slice::<Value>(&pretty).unwrap(), expected);
        assert_eq!(compact.iter().filter(|byte| **byte == b'\n').count(), 1);
        assert!(pretty.len() > compact.len());
        assert!(compact.ends_with(b"\n"));
        assert!(pretty.ends_with(b"\n"));
    }

    struct FailingWriter {
        fail_flush: bool,
    }

    impl Write for FailingWriter {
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

    #[test]
    fn output_write_and_flush_failures_are_errors() {
        for pretty in [false, true] {
            for fail_flush in [false, true] {
                for value in [
                    json!({"ok": true}),
                    json!({"large": "x".repeat(128 * 1024)}),
                ] {
                    let error =
                        write_json(FailingWriter { fail_flush }, &value, pretty).unwrap_err();
                    let message = format!("{error:#}");
                    assert!(message.contains(if fail_flush {
                        "flush rejected"
                    } else {
                        "write rejected"
                    }));
                }
            }
        }
    }

    struct InvalidValue;

    impl Serialize for InvalidValue {
        fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("serialization rejected"))
        }
    }

    #[test]
    fn serialization_failures_are_errors() {
        for pretty in [false, true] {
            let error = write_json(Vec::new(), &InvalidValue, pretty).unwrap_err();
            assert!(format!("{error:#}").contains("serialization rejected"));
        }
    }
}
