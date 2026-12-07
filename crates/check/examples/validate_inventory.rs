//! Exercise the production inventory validator without accepting a saved verdict.

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::fs::File;
use std::io::{Read, Write};
use std::process::ExitCode;
use uncede_artifact::BehaviorContract;
use uncede_check::validate_finding_inventory;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    contract: BehaviorContract,
    finding_ids: Vec<String>,
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().context("pass one inventory submission path")?;
    ensure!(args.next().is_none(), "pass one inventory submission path");
    let mut bytes = Vec::new();
    File::open(path)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        "inventory submission exceeds 1 MiB"
    );
    let submission: Submission = serde_json::from_slice(&bytes)?;
    validate_finding_inventory(
        &submission.contract,
        submission.finding_ids.iter().map(String::as_str),
    )?;
    std::io::stdout()
        .lock()
        .write_all(b"{\"inventory\":\"valid\",\"preservation\":\"not evaluated\"}\n")?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("inventory rejected: {error:#}");
            ExitCode::from(1)
        }
    }
}
