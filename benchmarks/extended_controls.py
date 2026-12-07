"""Additional public synthetic controls without compiler-authored answers."""

from __future__ import annotations

import copy
from pathlib import Path
import time

from gap_controls import RELATION_QUERY, TASK_QUERY, fixture_payloads, raw_control_evidence
from support import (SOURCE_NORTH, SOURCE_SOUTH, SOURCE_TASK, SOURCE_TASKS,
                     encoded, file_sha, read_json, read_ref, sha)


VARIANTS = ("G06", "G07-fractional", "G07-out-of-range", "G08")
FORMULA_EDIT = f"edits:{SOURCE_TASKS}:{SOURCE_TASK}:calc"
FORMULA_SNAPSHOT = f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:calc"
RELATION_SNAPSHOT = f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:cust"


def prepare(source, destination, variant):
    """Author one finite source variant before invoking the public workflow."""
    if variant not in VARIANTS:
        raise ValueError("unknown extended public control")
    manifest, payloads = fixture_payloads(source)
    manifest = copy.deepcopy(manifest)
    modified, changed = [], 0
    # These are authored synthetic observations, not native Notion outcomes.
    operand_literals = {"G07-fractional": (3.5, 7),
                        "G07-out-of-range": (2147483648, 4294967296)}
    for observation, body in payloads:
        observation, body = copy.deepcopy(observation), copy.deepcopy(body)
        before = encoded([observation, body])
        path = observation["request"]["path"]
        if variant == "G06" and path == f"/v1/data_sources/{SOURCE_TASKS}":
            body["properties"]["Double"]["formula"]["expression"] = 'prop("Estimate") + 3'
        if path == TASK_QUERY:
            task = next(row for row in body["results"] if row["id"] == SOURCE_TASK)
            if variant in operand_literals:
                operand, observed = operand_literals[variant]
                task["properties"]["Estimate"]["number"] = operand
                task["properties"]["Double"]["formula"]["number"] = observed
            elif variant == "G08":
                task["properties"]["Customer"]["relation"] = [{"id": SOURCE_NORTH}, {"id": SOURCE_SOUTH}]
                task["properties"]["Customer"]["has_more"] = False
        if variant == "G08" and path == RELATION_QUERY:
            template = body["results"][0]
            body["results"] = [dict(copy.deepcopy(template), relation={"id": identity})
                               for identity in (SOURCE_NORTH, SOURCE_SOUTH)]
            body.update(has_more=False, next_cursor=None)
            body["property_item"]["next_url"] = None
        changed += before != encoded([observation, body])
        modified.append((observation, body))
    if not changed:
        raise ValueError("extended control did not change raw evidence")
    destination = Path(destination)
    destination.mkdir(parents=True, mode=0o700)
    manifest["fixture_name"] = "benchmark-extended-" + variant
    manifest["channel"]["source_instance"] = "synthetic:uncede-benchmark-extended-" + variant
    manifest["limitations"].append("Authored public development control. No native source equivalence is established.")
    manifest["transformations"].append("Extended public control " + variant + " authored before candidate evaluation")
    manifest["observations"] = []
    for observation, body in modified:
        raw = encoded(body) + b"\n"
        digest = sha(raw)
        relative = Path("objects") / (digest + ".json")
        target = destination / relative
        target.parent.mkdir(exist_ok=True, mode=0o700)
        if not target.exists():
            target.write_bytes(raw)
        observation["response"].update(body_path=str(relative), body_sha256=digest)
        manifest["observations"].append(observation)
    path = destination / "capture.json"
    path.write_bytes(encoded(manifest) + b"\n")
    return path


def has_formula_edit_obligation(contract):
    return any(item.get("id") == FORMULA_EDIT and item.get("required") is True
               and item.get("scenario", {}).get("type") == "edit_trace"
               for item in contract.get("obligations", []))


def inventory_observation(contract):
    items = [item for item in contract.get("inventory", [])
             if item.get("data_source") == SOURCE_TASKS and item.get("property") == "cust"]
    # A generic relation entry is retained separately. It does not explicitly
    # inventory the unsupported multiplicity required by this frozen case.
    explicit = any(item.get("feature") == "multi_target_relation" for item in items)
    return {"multi_target_relation": explicit, "actual_property_inventory": items,
            "criterion": "An explicit multi_target_relation inventory entry for this exact source property; generic relation alone is not relabeled"}


def submit_checker_subject(run, fixture, document, variant):
    """Bind changed source evidence to an unchanged run-owned native subject."""
    directory = run.root / "extended-controls" / variant
    path = prepare(fixture, directory / "input", variant)
    raw = run.evidence.put("extended-raw-" + variant, raw_control_evidence(path), "raw_capture")
    imported, imported_receipt, _ = run.cli_run("extended-" + variant + "-import", [
        "capture", "import", path, "--out", directory / "capture"])
    if imported.get("origin") != "synthetic":
        raise ValueError("extended control changed source authority")
    assessed, assessment_receipt, _ = run.cli_run("extended-" + variant + "-assess", [
        "assess", "--capture", directory / "capture", "--out", directory / "assessment"], allowed=(0, 1, 3))
    assessment = directory / "assessment"
    receipts = [raw, imported_receipt, assessment_receipt]
    if not isinstance(assessed, dict) or not (assessment / "contract.ref").is_file():
        return None, None, receipts
    original = read_ref(run.run_directory, "candidate")
    submitted = copy.deepcopy(original)
    submitted.update(capture=imported["capture"], contract=read_json(assessment / "contract.ref")["digest"],
                     plan=read_json(assessment / "plan.ref")["digest"])
    subject_digest = run.object_input(assessment, submitted, "candidate")
    before = run.client.snapshot(document)
    report, report_receipt, _ = run.cli_run("extended-" + variant + "-check", [
        "check", "--run", assessment], allowed=(0, 2), native=True)
    after = run.client.snapshot(document)
    if before != after:
        raise RuntimeError("checker-only extended submission changed native rows, access or revision")
    contract = read_ref(assessment, "contract")
    subject = run.evidence.put("extended-subject-" + variant, {
        "original_candidate": original, "submitted_candidate": submitted, "digest": subject_digest,
        "contract": contract, "assessment": assessed, "source_fixture_sha256": file_sha(path),
        "native_source_evidence": False,
        "boundary": "Checker-only subject using this invocation's unchanged destination and its existing mappings. Migration of this changed source was not attempted."}, "submitted_case")
    snapshot = run.evidence.put("extended-read-only-state-" + variant, {
        "before": before, "after": after, "unchanged": before == after}, "native_destination_snapshot")
    return report, contract, receipts + [subject, snapshot, report_receipt]


def materialize(run, fixture):
    """Use the actual public materialization option and retain its limitations."""
    directory = run.root / "extended-controls/G06"
    path = prepare(fixture, directory / "input", "G06")
    raw = run.evidence.put("extended-raw-G06", raw_control_evidence(path), "raw_capture")
    imported, imported_receipt, _ = run.cli_run("extended-G06-import", [
        "capture", "import", path, "--out", directory / "capture"])
    if imported.get("origin") != "synthetic":
        raise ValueError("materialization control changed source authority")
    assessed, assessment_receipt, _ = run.cli_run("extended-G06-assess", [
        "assess", "--capture", directory / "capture", "--out", directory / "run",
        "--materialize-unsupported-formulas"], allowed=(0, 1, 3))
    receipts = [raw, imported_receipt, assessment_receipt]
    if not isinstance(assessed, dict) or not assessed.get("assessment", {}).get("ready"):
        return {"findings": {}, "outcome": "materialization_assessment_blocked"}, receipts
    report, report_receipt, _ = run.cli_run("extended-G06-migrate", [
        "migrate", "--run", directory / "run", "--grist-url", run.grist_url,
        "--workspace", run.workspace], allowed=(0, 2), native=True)
    candidate = read_ref(directory / "run", "candidate")
    if candidate["destination"]["base_url"].rstrip("/") != run.grist_url.rstrip("/"):
        raise ValueError("materialized candidate changed destination origin")
    document = candidate["destination"]["document_id"]
    run.client.register(document)
    run.created.append(document)
    snapshot = run.client.snapshot(document)
    contract = read_ref(directory / "run", "contract")
    table = next(item for item in candidate["tables"] if item["source_data_source"] == SOURCE_TASKS)
    mapping = next(item for item in table["properties"] if item["source_property"] == "calc")
    column = next(item for item in snapshot["tables"][table["destination_table"]]["columns"]
                  if item["id"] == mapping["destination_column"])
    disposition = mapping["disposition"]["type"]
    if disposition == "materialized" and column["fields"].get("isFormula") is not False:
        disposition = "materialization_claim_disagrees_with_native_column"
    findings = run.findings(report, {"formula_snapshot": FORMULA_SNAPSHOT})
    present = has_formula_edit_obligation(contract)
    if present:
        findings.update(run.findings(report, {"formula_edits": FORMULA_EDIT}))
    binding = run.evidence.put("extended-materialization-G06", {
        "candidate": candidate, "contract": contract, "native_snapshot": snapshot,
        "actual_column": column, "required_formula_edit_obligation_present": present,
        "boundary": "The unsupported_formula capability is not relabeled as an edit-trace obligation. A missing edit obligation leaves the frozen formula_edits assertion missing.",
        "native_source_evidence": False}, "native_destination_snapshot")
    return {"dispositions": {"formula": disposition}, "findings": findings,
            "inventory": {"formula_edit_obligation_present": present},
            "actual_unsupported_formula_finding": run.finding(report, f"formula:{SOURCE_TASKS}:{SOURCE_TASK}:calc")}, receipts + [report_receipt, binding]


def execute(run, fixture, document):
    if run.name != "uncede":
        return
    for case in ("G06", "G07", "G08"):
        began, evidence_start = time.perf_counter_ns(), len(run.evidence.entries)
        try:
            if case == "G06":
                observations, receipts = materialize(run, fixture)
            elif case == "G07":
                findings, receipts = {}, []
                for variant, label in (("G07-fractional", "fractional_formula_edits"),
                                       ("G07-out-of-range", "out_of_range_formula_edits")):
                    report, contract, retained = submit_checker_subject(run, fixture, document, variant)
                    receipts.extend(retained)
                    if contract is not None and has_formula_edit_obligation(contract):
                        findings.update(run.findings(report, {label: FORMULA_EDIT}))
                observations = {"findings": findings, "execution_scope": "checker_only_separate_out_of_domain_source_variants"}
            else:
                report, contract, receipts = submit_checker_subject(run, fixture, document, "G08")
                observations = {"findings": run.findings(report, {"multi_target_relation": RELATION_SNAPSHOT}),
                                "inventory": inventory_observation(contract) if contract else {}}
            run.set_case(case, observations, receipts, time.perf_counter_ns() - began)
        except Exception as error:
            message = run.evidence.safe(str(error))
            failure = run.evidence.put("extended-error-" + case, {"case": case, "error": message}, "runner_error")
            run.rows[case] = {"id": case, "status": "failed", "observations": {},
                "evidence": run.evidence.entries[evidence_start:] or [failure],
                "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}
