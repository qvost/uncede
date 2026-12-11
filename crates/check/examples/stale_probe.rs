//! Native stale-grant control. This does not accept or replay a saved verdict.

use anyhow::{Context, Result, ensure};
use clap::Parser;
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};
use std::{cell::RefCell, io::Read, path::PathBuf, process::ExitCode, time::Duration};
use uncede_artifact::*;
use uncede_check::{
    DisposableDestinationSession, EvaluateRequest, FindingStatus, GristReadConnection, Verdict,
    evaluate,
};
use url::Url;

#[derive(Parser)]
struct Args {
    #[arg(long)]
    store: PathBuf,
    #[arg(long)]
    probe_copy: String,
    #[arg(long)]
    source_trace: Vec<Digest>,
    #[arg(long)]
    formula_obligation: String,
}

struct Native<'a> {
    base: Url,
    token: &'a str,
    copy: &'a str,
    client: Client,
    receipts: RefCell<Vec<Digest>>,
}

impl Native<'_> {
    fn request(
        &self,
        store: &ObjectStore,
        method: Method,
        path: &[&str],
        body: Option<Value>,
    ) -> Result<Value> {
        ensure!(
            path.first() == Some(&"tables") || (method == Method::GET && path == ["states"]),
            "control request must address copy tables or read copy state"
        );
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid native base"))?
            .pop_if_empty()
            .extend(["api", "docs", self.copy])
            .extend(path.iter().copied());
        let request = self
            .client
            .request(method.clone(), url.clone())
            .bearer_auth(self.token);
        let request = if let Some(body) = &body {
            request.json(body)
        } else {
            request
        };
        let response = request
            .send()
            .context("native stale-control request failed")?;
        let status = response.status();
        let mut bytes = Vec::new();
        response
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= 16 * 1024 * 1024,
            "native control response too large"
        );
        let blob = store.put(&bytes)?;
        let receipt = store.put_json(
            &json!({"kind":"stale_probe_native_request", "method":method.as_str(),
            "path":url.path(),"request":body,"status":status.as_u16(),"body":blob}),
        )?;
        self.receipts.borrow_mut().push(receipt.clone());
        ensure!(
            status.is_success(),
            "native stale control returned HTTP {}; receipt {receipt}",
            status.as_u16()
        );
        serde_json::from_slice(&bytes).context("native control response is not JSON")
    }

    fn snapshot(&self, store: &ObjectStore, candidate: &CandidateManifest) -> Result<Value> {
        let before = self.request(store, Method::GET, &["states"], None)?;
        let mut tables = serde_json::Map::new();
        for table in &candidate.tables {
            let table = &table.destination_table;
            tables.insert(
                table.clone(),
                json!({
                    "columns": self.request(store, Method::GET, &["tables",table,"columns"], None)?,
                    "records": self.request(store, Method::GET, &["tables",table,"records"], None)?,
                }),
            );
        }
        let after = self.request(store, Method::GET, &["states"], None)?;
        ensure!(
            before["states"][0] == after["states"][0] && before["states"][0].is_object(),
            "native copy changed during control observation"
        );
        Ok(json!({"tables":tables,"head":after["states"][0]}))
    }
}

fn run(args: Args) -> Result<()> {
    let store = ObjectStore::new(&args.store);
    let capture_ref = read_reference(&args.store.join("capture.ref"), "capture")?;
    let capture: CaptureManifest = store.read_json(&capture_ref)?;
    ensure!(
        capture.origin == EvidenceOrigin::Native,
        "native capture is required"
    );
    let candidate_ref = read_reference(&args.store.join("candidate.ref"), "candidate")?;
    let candidate: CandidateManifest = store.read_json(&candidate_ref)?;
    let contract: BehaviorContract = store.read_json(&candidate.contract)?;
    let traces = args
        .source_trace
        .iter()
        .map(|key| store.read_json::<SourceTraceEvidence>(key))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let trace_index = traces
        .iter()
        .position(|trace| trace.obligation == args.formula_obligation)
        .context("formula native trace is missing")?;
    let trace = &traces[trace_index];
    ensure!(
        trace.origin == EvidenceOrigin::Native && trace.capture == capture_ref,
        "formula trace capture differs"
    );
    let obligation = contract
        .obligations
        .iter()
        .find(|obligation| obligation.id == trace.obligation)
        .context("formula obligation is missing")?;
    ensure!(
        matches!(&obligation.scenario, Scenario::EditTrace{steps} if *steps == trace.steps),
        "formula sequence differs from frozen contract"
    );
    let Some(TraceStep::Edit {
        edit:
            Edit::SetField {
                record,
                property,
                value,
            },
    }) = trace.steps.first()
    else {
        anyhow::bail!("first formula step must be the declared scalar edit")
    };
    ensure!(
        *value == json!(7),
        "control only permits the declared Estimate=7 edit"
    );
    let table = candidate
        .tables
        .iter()
        .find(|table| table.source_data_source == record.data_source)
        .context("operand table is unmapped")?;
    let row = table
        .rows
        .iter()
        .find(|row| row.source_record == record.id)
        .context("operand row is unmapped")?
        .destination_row;
    let column = table
        .properties
        .iter()
        .find(|mapping| mapping.source_property == *property)
        .context("operand property is unmapped")?;
    ensure!(
        matches!(column.disposition, Disposition::Native),
        "operand is not native"
    );
    let token =
        std::env::var("GRIST_API_KEY").context("runtime destination credential is missing")?;
    let connection =
        GristReadConnection::new(&candidate.destination.base_url, Some(token.clone()))?;
    let positive_session = DisposableDestinationSession::authorize_copy_with_profile(
        &store,
        connection.clone(),
        &candidate,
        &args.probe_copy,
        contract.behavior_profile,
    )?;
    let positive = evaluate(EvaluateRequest {
        store: &store,
        capture: &capture_ref,
        contract: &contract,
        candidate: &candidate,
        connection: &connection,
        source_traces: &traces,
        destination_probe: Some(&positive_session),
    })?;
    ensure!(
        positive.verdict() == Verdict::Checked,
        "healthy positive control must be checked"
    );
    let positive_finding = positive
        .findings()
        .iter()
        .find(|finding| finding.obligation == trace.obligation)
        .context("positive formula finding is missing")?;
    ensure!(
        positive_finding.status == FindingStatus::Matched
            && positive_finding
                .evidence
                .contains(&args.source_trace[trace_index]),
        "positive control must bind the real native source trace"
    );
    let probe_receipts = positive_finding
        .evidence
        .iter()
        .filter_map(|key| {
            store
                .read_json::<Value>(key)
                .ok()
                .filter(|value| {
                    value.get("kind").and_then(Value::as_str) == Some("destination_probe_trace")
                })
                .map(|value| (key, value))
        })
        .collect::<Vec<_>>();
    ensure!(
        probe_receipts.len() == 1,
        "positive formula control requires one executed probe"
    );
    let (positive_probe, receipt) = &probe_receipts[0];
    ensure!(
        receipt["comparison"] == "admitted_native_source_trace"
            && receipt["steps"] == serde_json::to_value(&trace.steps)?
            && receipt["run_error"].is_null()
            && receipt["restoration_error"].is_null()
            && receipt["validation_error"].is_null(),
        "positive probe did not execute and restore the real sequence"
    );
    let positive_ref = positive.persist(&store)?;
    let stale_session = DisposableDestinationSession::authorize_copy_with_profile(
        &store,
        connection.clone(),
        &candidate,
        &args.probe_copy,
        contract.behavior_profile,
    )?;
    let native = Native {
        base: Url::parse(&candidate.destination.base_url)?,
        token: &token,
        copy: &args.probe_copy,
        client: Client::builder()
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        receipts: RefCell::new(Vec::new()),
    };
    let before = native.snapshot(&store, &candidate)?;
    let records = &before["tables"][&table.destination_table]["records"]["records"];
    let fields = records
        .as_array()
        .and_then(|rows| rows.iter().find(|item| item["id"].as_i64() == Some(row)))
        .and_then(|row| row.get("fields"))
        .context("native operand row is missing")?;
    let old = fields
        .get(&column.destination_column)
        .context("native operand cell is missing")?
        .clone();
    ensure!(
        old != *value,
        "stale control must actually change the admitted copy state"
    );
    let payload = |value: Value| json!({"records":[{"id":row,"fields":{column.destination_column.clone():value}}]});
    let mutation = native.request(
        &store,
        Method::PATCH,
        &["tables", &table.destination_table, "records"],
        Some(payload(value.clone())),
    );
    let outcome: Result<(EvaluatedCandidateOutput, Value, Value)> = (|| {
        mutation?;
        let mutated = native.snapshot(&store, &candidate)?;
        ensure!(
            before["tables"] != mutated["tables"] && before["head"] != mutated["head"],
            "native edit did not change actual copy state"
        );
        let stale = evaluate(EvaluateRequest {
            store: &store,
            capture: &capture_ref,
            contract: &contract,
            candidate: &candidate,
            connection: &connection,
            source_traces: &traces,
            destination_probe: Some(&stale_session),
        })?;
        let finding = stale
            .findings()
            .iter()
            .find(|finding| finding.obligation == trace.obligation)
            .context("stale formula finding is missing")?;
        ensure!(
            finding.status == FindingStatus::Unresolved
                && finding
                    .detail
                    .contains("disposable probe initial state is not the admitted candidate state"),
            "stale native state reused a match or failed for another reason"
        );
        let after = native.snapshot(&store, &candidate)?;
        ensure!(
            after == mutated,
            "rejected stale grant changed the external edit"
        );
        Ok((
            EvaluatedCandidateOutput {
                evaluation: stale.persist(&store)?,
                result: serde_json::to_value(&stale)?,
            },
            mutated,
            after,
        ))
    })();
    let restore = native.request(
        &store,
        Method::PATCH,
        &["tables", &table.destination_table, "records"],
        Some(payload(old)),
    );
    restore.context("stale control restoration request failed")?;
    let restored = native.snapshot(&store, &candidate)?;
    ensure!(
        restored["tables"] == before["tables"],
        "stale control did not restore actual data and schema"
    );
    let _restored_owner_restricted_copy =
        DisposableDestinationSession::authorize_copy_with_profile(
            &store,
            connection,
            &candidate,
            &args.probe_copy,
            contract.behavior_profile,
        )?;
    let (stale, mutated, after_stale) = outcome?;
    let state_binding = store.put_json(&json!({"kind":"stale_probe_state_binding", "candidate":candidate_ref,
        "disposable_document":args.probe_copy,"formula_obligation":trace.obligation,"source_trace":args.source_trace[trace_index],
        "positive_evaluation":positive_ref,"positive_destination_probe":positive_probe,"before":before,
        "mutated":mutated,"after_stale":after_stale,"restored":restored,"restoration_verified":true,
        "native_requests":native.receipts.borrow().as_slice(),
        "scope":"A real in-process disposable session bound before an external edit is rejected. No saved verdict or cached destination trace is accepted as an input. Restoration is not a fresh positive evaluation."}))?;
    println!(
        "{}",
        serde_json::to_string(&json!({"positive_evaluation":positive_ref,
        "positive_formula_finding":positive_finding,"positive_destination_probe":positive_probe,
        "stale":stale.result,"stale_evaluation":stale.evaluation,"state_binding":state_binding,
        "restoration_verified":true,"formula_obligation":trace.obligation}))?
    );
    Ok(())
}

struct EvaluatedCandidateOutput {
    evaluation: Digest,
    result: Value,
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("stale native control: {error:#}");
            ExitCode::from(1)
        }
    }
}
