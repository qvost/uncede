"""Explicit-null materialization through the public migration workflow."""

from __future__ import annotations

import copy
from pathlib import Path
import time

from extended_controls import FORMULA_EDIT, has_formula_edit_obligation
from gap_controls import TASK_QUERY, fixture_payloads, raw_control_evidence
from support import SOURCE_TASK, SOURCE_TASKS, encoded, read_ref, sha


def prepare(source, destination):
    """Retain a literal null operand and an authored synthetic result of zero."""
    manifest, payloads = fixture_payloads(source)
    manifest = copy.deepcopy(manifest)
    destination = Path(destination)
    destination.mkdir(parents=True, mode=0o700)
    manifest["fixture_name"] = "benchmark-explicit-null-operand"
    manifest["channel"]["source_instance"] = "synthetic:uncede-benchmark-explicit-null"
    manifest["limitations"].append(
        "The formula result zero is an authored synthetic observation, not native Notion empty-value semantics.")
    manifest["transformations"].append(
        "Explicit-null operand control authored before candidate generation; observed formula value is materialized.")
    manifest["observations"] = []
    changed = 0
    for observation, body in payloads:
        observation, body = copy.deepcopy(observation), copy.deepcopy(body)
        if observation["request"]["path"] == TASK_QUERY:
            task = next(row for row in body["results"] if row["id"] == SOURCE_TASK)
            task["properties"]["Estimate"]["number"] = None
            task["properties"]["Double"]["formula"]["number"] = 0
            changed += 1
        raw = encoded(body) + b"\n"
        digest = sha(raw)
        relative = Path("objects") / (digest + ".json")
        target = destination / relative
        target.parent.mkdir(exist_ok=True, mode=0o700)
        if not target.exists():
            target.write_bytes(raw)
        observation["response"].update(body_path=str(relative), body_sha256=digest)
        manifest["observations"].append(observation)
    if changed != 1:
        raise ValueError("explicit-null control requires exactly one task query")
    path = destination / "capture.json"
    path.write_bytes(encoded(manifest) + b"\n")
    return path


def collect(run, fixture):
    directory = run.root / "null-controls/G01"
    path = prepare(fixture, directory / "input")
    raw = run.evidence.put("null-raw-G01", raw_control_evidence(path), "raw_capture")
    imported, imported_receipt, _ = run.cli_run("null-G01-import", [
        "capture", "import", path, "--out", directory / "capture"])
    if imported.get("origin") != "synthetic":
        raise ValueError("explicit-null control changed source authority")
    assessed, assessment_receipt, _ = run.cli_run("null-G01-assess", [
        "assess", "--capture", directory / "capture", "--out", directory / "run",
        "--materialize-unsupported-formulas"], allowed=(0, 1, 3))
    if not assessed.get("assessment", {}).get("ready"):
        raise ValueError("explicit-null materialization assessment is blocked")
    _, migration_receipt, _ = run.cli_run("null-G01-migrate", [
        "migrate", "--run", directory / "run", "--grist-url", run.grist_url,
        "--workspace", run.workspace], allowed=(0, 2), native=True)
    candidate = read_ref(directory / "run", "candidate")
    if candidate["destination"]["base_url"].rstrip("/") != run.grist_url.rstrip("/"):
        raise ValueError("explicit-null candidate changed destination origin")
    document = candidate["destination"]["document_id"]
    run.client.register(document)
    run.created.append(document)
    before = run.client.snapshot(document)
    report, report_receipt, _ = run.cli_run("null-G01-check", [
        "check", "--run", directory / "run"], allowed=(0, 2), native=True)
    after = run.client.snapshot(document)
    if before != after:
        raise RuntimeError("explicit-null checking changed native state")
    contract = read_ref(directory / "run", "contract")
    if not has_formula_edit_obligation(contract):
        raise ValueError("explicit-null formula edit obligation is absent")
    table = next(item for item in candidate["tables"] if item["source_data_source"] == SOURCE_TASKS)
    mapping = {item["source_property"]: item for item in table["properties"]}
    row_id = next(item["destination_row"] for item in table["rows"] if item["source_record"] == SOURCE_TASK)
    actual = after["tables"][table["destination_table"]]
    fields = next(item["fields"] for item in actual["rows"] if item["id"] == row_id)
    operand_column = mapping["estM"]["destination_column"]
    if operand_column not in fields or fields[operand_column] is not None:
        raise ValueError("observed null became an absent or non-null native operand")
    formula = mapping["calc"]
    column = next(item for item in actual["columns"] if item["id"] == formula["destination_column"])
    if (formula["disposition"]["type"] != "materialized"
            or column["fields"].get("isFormula") is not False
            or column["fields"].get("formula", "").strip()
            or type(fields.get(formula["destination_column"])) not in (int, float)
            or fields[formula["destination_column"]] != 0):
        raise ValueError("materialized formula differs from its captured typed literal")
    binding = run.evidence.put("null-native-binding-G01", {
        "candidate": candidate, "contract": contract, "before": before, "after": after,
        "operand_knowledge": "observed_null", "native_operand_column": operand_column,
        "actual_formula_column": column, "native_source_evidence": False,
        "boundary": "Actual native Grist preserves null and the explicitly materialized synthetic result. No native Notion null formula semantics or edit equivalence is inferred."}, "native_destination_snapshot")
    return {"state": {"operand_knowledge": "observed_null"},
            "findings": run.findings(report, {"formula_edits": FORMULA_EDIT})}, [
                raw, imported_receipt, assessment_receipt, migration_receipt, report_receipt, binding]


def execute(run, fixture):
    if run.name != "uncede":
        return
    began, evidence_start = time.perf_counter_ns(), len(run.evidence.entries)
    try:
        observations, receipts = collect(run, fixture)
        run.set_case("G01", observations, receipts, time.perf_counter_ns() - began)
    except Exception as error:
        message = run.evidence.safe(str(error))
        failure = run.evidence.put("null-error-G01", {"error": message}, "runner_error")
        run.rows["G01"] = {"id": "G01", "status": "failed", "observations": {},
            "evidence": run.evidence.entries[evidence_start:] or [failure],
            "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}
