#!/usr/bin/env python3
"""Execute fixed public development cases with honest synthetic/native boundaries."""

from __future__ import annotations

import argparse
import copy
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.dont_write_bytecode = True
from score import equal_json, score, validate_suite
from gap_controls import CONTROLS, gap_observations, prepare_gap_control, raw_control_evidence
from fault_controls import FaultProxy, creation_claim_binding, journal_metadata, journal_snapshot
from offline_control import execute as execute_offline_restore
from extended_controls import execute as execute_extended_controls
from operational_controls import execute as execute_operational_controls
from permission_controls import execute as execute_permission_controls
from inventory_controls import execute as execute_inventory_controls
from null_controls import execute as execute_null_controls
from allocation_controls import execute as execute_allocation_controls
from restart_controls import execute as execute_restart_controls
from native_trace_controls import execute as execute_native_trace_controls
from stale_trace_controls import execute as execute_stale_trace_controls
from support import (ROOT, Evidence, Grist, SOURCE_CUSTOMERS, SOURCE_NORTH,
                     SOURCE_SOUTH, SOURCE_TASK, SOURCE_TASKS, encoded, file_sha,
                     host_metadata, independent_state, make_baseline,
                     prepare_fixture, read_json, read_object, read_ref, sha)

HERE = Path(__file__).resolve().parent
DEFAULT_SYSTEMS = ("uncede", "manual-native", "csv-frozen")


def frozen_protocol():
    provenance = read_json(HERE / "provenance.json")
    for item in provenance["files"]:
        if file_sha(HERE / item["retained"]) != item["sha256"]:
            raise ValueError("retained public contract or scorer has changed")
    suite = read_json(HERE / "suite.json")
    cases = validate_suite(suite)
    if len(cases) != 39 or sum(len(c["assertions"]) for c in cases) != 92:
        raise ValueError("the public development denominator must remain 39 cases and 92 assertions")
    return suite


def absent_reason(case):
    category = case["category"]
    if case["id"] == "O01":
        return "Full managed backend restart requires disposable workspace 4 and explicit matching lifecycle session and owner PID"
    if case["id"] == "O02":
        return "Clean isolated restore requires Uncede, native access, bwrap/iproute2 and explicit workspace 4 selection"
    if category == "offline":
        return "No enforced source/inference egress-denial boundary or destination restart is implemented by this runner"
    if category == "isolation":
        return "This invocation does not weaken access or stage sensitive data under an unknown access grant"
    if case["id"] in {"R01", "R02", "R03"}:
        return "Native recovery controls require an actual disposable destination run and a compiler with the recorded create-alias protocol"
    if case["id"] in {"R05", "R07"}:
        return "Required remote-effect fault injection, concurrent actor, dependency mutation or interruption evidence is not implemented here"
    if case["id"] == "V02":
        return "Finding inventory controls require the built checker validate_inventory example and a fresh frozen contract"
    if case["id"] == "V01":
        return "The runner has no independently instrumented destination-attempt path for both malformed and nonfinite public submissions; no zero-write claim is invented from unobserved CLI traffic"
    if case["id"] == "M08":
        return "This synthetic-source run has no new admissible real native source trace to bind to a different candidate state; synthetic traces and historical receipts cannot substitute"
    if case["id"] == "G01":
        return "Explicit-null controls require a disposable native destination and explicit formula materialization"
    if case["id"] == "P05":
        return "Source enumeration and actual destination allocation permutations require a disposable native destination"
    return "This exact frozen scenario was not executed; available product evidence cannot replace it"


class SystemRun:
    def __init__(self, name, directory, suite, cli, grist_url, token, workspace, live):
        self.name, self.root, self.suite = name, directory, suite
        self.cli, self.grist_url, self.workspace = cli, grist_url, workspace
        self.evidence = Evidence(directory, token)
        self.client = Grist(grist_url, token, workspace, self.evidence) if live else None
        self.rows = {c["id"]: {"id": c["id"], "status": "unavailable", "observations": {},
                                   "evidence": [], "elapsed_ns": 0, "errors": [],
                                   "reason": absent_reason(c)} for c in suite["cases"]}
        self.experiments = []
        self.timing = []
        self.command_count = 0
        self.created = []
        self.run_directory = directory / "candidate-run"
        self.report = None
        self.capture_manifest = None
        self.phase_error = None
        self.baseline_build = "reviewed-python-baseline-sha256:" + file_sha(HERE / "support.py")

    def cli_run(self, label, arguments, allowed=(0,), native=False):
        self.command_count += 1
        environment = os.environ.copy()
        for key in list(environment):
            upper = key.upper()
            if (upper.endswith(("_TOKEN", "_API_KEY", "_SECRET")) and key != "GRIST_API_KEY") or "PROXY" in upper:
                environment.pop(key, None)
        if not native:
            environment.pop("GRIST_API_KEY", None)
            environment.pop("GRIST_URL", None)
        began = time.perf_counter_ns()
        try:
            process = subprocess.run([str(self.cli), *map(str, arguments)], cwd=ROOT,
                                     env=environment, stdin=subprocess.DEVNULL,
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                     timeout=180, check=False)
            stdout = process.stdout[:16 * 1024 * 1024].decode("utf-8", errors="replace")
            stderr = process.stderr[:1024 * 1024].decode("utf-8", errors="replace")
            elapsed = time.perf_counter_ns() - began
            try:
                result = json.loads(stdout)
            except ValueError:
                result = None
            evidence = self.evidence.put("cli-" + label, {
                "command": [str(self.cli), *map(str, arguments)], "returncode": process.returncode,
                "stdout": stdout, "stderr": stderr, "parsed": result,
                "elapsed_ns": elapsed, "native_destination_credential_enabled": native,
                "source_evidence": "synthetic", "source_native_access_enabled": False}, "candidate_report")
            self.timing.append({"phase": label, "elapsed_ns": elapsed, "returncode": process.returncode})
            if process.returncode not in allowed:
                raise RuntimeError(f"CLI {label} returned {process.returncode}; see retained receipt")
            return result, evidence, elapsed
        except subprocess.TimeoutExpired:
            self.evidence.put("cli-" + label + "-timeout", {
                "command": [str(self.cli), *map(str, arguments)], "timeout_seconds": 180,
                "elapsed_ns": time.perf_counter_ns() - began}, "candidate_report")
            raise RuntimeError(f"CLI {label} exceeded the bounded deadline") from None

    def set_case(self, case_id, observations, evidence, elapsed=0, errors=None):
        self.rows[case_id] = {"id": case_id, "status": "executed", "observations": observations,
                              "evidence": evidence, "elapsed_ns": elapsed,
                              "errors": errors or []}

    def finding(self, report, obligation):
        if report is None:
            return None
        return next((f["status"] for f in report.get("result", {}).get("findings", [])
                     if f["obligation"] == obligation), None)

    def findings(self, report, mapping):
        return {label: value for label, obligation in mapping.items()
                if (value := self.finding(report, obligation)) is not None}

    def finding_consensus(self, report, obligations):
        statuses = [self.finding(report, obligation) for obligation in obligations]
        return statuses[0] if statuses and statuses[0] is not None and len(set(statuses)) == 1 else None

    def check(self, label):
        if self.name != "uncede":
            return None, []
        result, receipt, _ = self.cli_run(label, ["check", "--run", self.run_directory],
                                         allowed=(0, 2), native=True)
        return result, [receipt]

    def setup(self, fixture):
        imported, import_receipt, _ = self.cli_run("capture-import", [
            "capture", "import", fixture, "--out", self.root / "capture"])
        inspected, inspect_receipt, _ = self.cli_run("capture-inspect", [
            "inspect", "--capture", self.root / "capture"])
        self.capture_manifest = inspected["manifest"]
        if imported["origin"] != "synthetic" or self.capture_manifest["origin"] != "synthetic":
            raise ValueError("synthetic fixture import changed evidence origin")
        source_evidence = self.evidence.put("synthetic-source", {
            "manifest_sha256": file_sha(fixture), "manifest": read_json(fixture),
            "capture": imported["capture"], "origin": "synthetic",
            "native_source_snapshot": False, "native_source_trace": False}, "synthetic_source_snapshot")
        self.source_evidence = [import_receipt, inspect_receipt, source_evidence]
        self.execute_local_disclosure(inspected, inspect_receipt)
        if self.client is None:
            for row in self.rows.values():
                if row["status"] == "unavailable":
                    row["reason"] = "Native destination access unavailable or --execute-disposable not supplied. " + row["reason"]
            return None
        self.client.preflight()
        if self.name == "uncede":
            _, _, _ = self.cli_run("assess", ["assess", "--capture", self.root / "capture",
                                                 "--out", self.run_directory])
            self.report, report_receipt, _ = self.cli_run("migrate", [
                "migrate", "--run", self.run_directory, "--grist-url", self.grist_url,
                "--workspace", self.workspace], allowed=(0, 2), native=True)
            candidate = read_ref(self.run_directory, "candidate")
            document = candidate["destination"]["document_id"]
            if candidate["destination"]["base_url"].rstrip("/") != self.grist_url.rstrip("/"):
                raise ValueError("candidate destination differs from the configured origin")
            self.client.register(document)
            self.created.append(document)
            self.initial_report_evidence = [report_receipt]
        else:
            before = time.perf_counter_ns()
            document = make_baseline(self.client, self.name, fixture, self.evidence)
            self.timing.append({"phase": "baseline-create", "elapsed_ns": time.perf_counter_ns() - before,
                                "report_metrics": "unavailable"})
            self.created.append(document)
            self.initial_report_evidence = []
        self.execute_local_disclosure(inspected, inspect_receipt)
        return document

    def execute_local_disclosure(self, inspected, inspect_receipt):
        manifest = inspected["manifest"]
        changed = any("redact" in str(item).lower() for item in manifest["observations"]
                      for item in item.get("transformations", []))
        transformation_receipt = self.evidence.put("source-transformations", {
            "capture": inspected.get("capture"),
            "observations": [{"id": item["id"], "transformations": item["transformations"]}
                             for item in manifest["observations"] if item.get("transformations")],
            "basis": "Actual retained capture receipt transformations. Digests bind retained bytes and do not establish equality with original native channel bytes."},
            "redaction_manifest")
        self.set_case("D01", {"disclosure": {"transformed_observations": changed},
                              "findings": self.findings(self.report, {
                                  "native_channel_byte_equality": "source:native_channel_byte_equality"})},
                      [inspect_receipt, transformation_receipt] + getattr(self, "initial_report_evidence", []))

    def source_gap_controls(self, fixture, document):
        """Submit incomplete evidence to Checking without asking Migration to stage it."""
        if self.name != "uncede":
            return
        original = read_ref(self.run_directory, "candidate")
        baseline = self.client.snapshot(document)
        subjects = {
            "G02": ("property", [f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:estM"]),
            "G03": ("relation", [f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:cust"]),
            "G04": ("relation", [f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:cust"]),
            "G05": ("consistent_snapshot", ["capture:scope"]),
            "G09": ("required_properties", [f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:estM",
                                             f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:calc"]),
            "G10": ("enumeration", ["capture:scope"]),
        }
        for control in CONTROLS:
            began = time.perf_counter_ns()
            evidence_start = len(self.evidence.entries)
            try:
                directory = self.root / "source-gap-controls" / control
                variant = prepare_gap_control(fixture, directory / "input", control)
                capture, assessment = directory / "capture", directory / "assessment"
                imported, imported_receipt, _ = self.cli_run("gap-" + control + "-import", [
                    "capture", "import", variant, "--out", capture])
                if imported["origin"] != "synthetic":
                    raise ValueError("checker gap input changed source provenance")
                raw = self.evidence.put("source-gap-" + control, raw_control_evidence(variant), "raw_capture")
                assessed, assessed_receipt, _ = self.cli_run("gap-" + control + "-assess", [
                    "assess", "--capture", capture, "--out", assessment], allowed=(0, 1, 3))
                if not isinstance(assessed, dict) or not (assessment / "contract.ref").is_file():
                    self.set_case(control, {"state": gap_observations(variant, control), "findings": {},
                                           "execution_scope": "public_assessment_rejected_incomplete_source",
                                           "outcome": "blocked_without_frozen_finding_inventory"},
                                  [raw, imported_receipt, assessed_receipt], time.perf_counter_ns() - began)
                    self.experiments.append({"name": "source-gap-" + control,
                                             "coverage": "executed public assessment; expected finding unavailable",
                                             "classification": "public_workflow_gap",
                                             "native_source_evidence": False})
                    continue
                submitted = copy.deepcopy(original)
                submitted["capture"] = imported["capture"]
                submitted["contract"] = read_json(assessment / "contract.ref")["digest"]
                submitted["plan"] = read_json(assessment / "plan.ref")["digest"]
                submitted_digest = self.object_input(assessment, submitted, "candidate")
                report, report_receipt, _ = self.cli_run("gap-" + control + "-check", [
                    "check", "--run", assessment], allowed=(0, 2), native=True)
                actual = self.client.snapshot(document)
                if actual != baseline:
                    raise RuntimeError("checker-only gap submission changed the native destination state")
                submission = self.evidence.put("source-gap-submission-" + control, {
                    "original_candidate": original, "candidate": submitted, "candidate_digest": submitted_digest,
                    "independent_frozen_contract": read_ref(assessment, "contract"),
                    "assessment": assessed, "destination_snapshot": actual,
                    "boundary": "Observer-submitted checker subject. No migration of the incomplete input was attempted; source knowledge and checker findings are separate observations.",
                    "source_fixture_sha256": file_sha(fixture), "variant_sha256": file_sha(variant),
                    "native_source_evidence": False}, "submitted_case")
                label, obligations = subjects[control]
                status = self.finding_consensus(report, obligations)
                self.set_case(control, {"state": gap_observations(variant, control),
                                       "findings": {label: status} if status is not None else {},
                                       "execution_scope": "checker_only_incomplete_source_submission"},
                              [raw, submission, imported_receipt, assessed_receipt, report_receipt],
                              time.perf_counter_ns() - began)
            except Exception as error:
                message = self.evidence.safe(str(error))
                failure = self.evidence.put("source-gap-error-" + control, {
                    "case": control, "error": message, "native_source_evidence": False}, "runner_error")
                self.rows[control] = {"id": control, "status": "failed", "observations": {},
                                      "evidence": self.evidence.entries[evidence_start:] or [failure],
                                      "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}

    def base_cases(self, document):
        began = time.perf_counter_ns()
        initial = self.client.snapshot(document)
        state, bindings = independent_state(initial)
        snapshot_receipt = self.evidence.put("initial-observation", {
            "snapshot": initial, "adapted_state": state,
            "identity_check": "Code, Active, Name and actual native reference target; candidate labels are insufficient"},
            "native_destination_snapshot")
        self.set_case("P01", {"state": state, "findings": self.findings(self.report, {
            "reference": f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:cust"})},
            self.source_evidence + [snapshot_receipt] + self.initial_report_evidence,
            time.perf_counter_ns() - began)
        if self.name == "uncede":
            original_candidate = read_ref(self.run_directory, "candidate")
            repeated, receipt, elapsed = self.cli_run("repeat-migrate", [
                "migrate", "--run", self.run_directory, "--grist-url", self.grist_url,
                "--workspace", self.workspace], allowed=(0, 2), native=True)
            after = self.client.snapshot(document)
            after_state, _ = independent_state(after)
            candidate = read_ref(self.run_directory, "candidate")
            inventory = self.client.inventory()
            repeat = {"state": {"run_owned_documents": len(set(self.created) & inventory),
                                 "candidate_identity_unchanged": candidate["destination"] == original_candidate["destination"]},
                      "effects": {"duplicate_rows": max(0, after_state["customers"]["count"] - 2)
                                  + max(0, after_state["tasks"]["count"] - 1)}}
            repeat_receipt = self.evidence.put("repeat-migration", {
                "before": initial, "after": after, "candidate_before": original_candidate,
                "candidate_after": candidate, "workspace_document_ids": sorted(inventory),
                "observation": repeat}, "journal_transition_log")
            repeat_snapshot = self.evidence.put("repeat-native-snapshot", after, "native_destination_snapshot")
            repeat_inventory = self.evidence.put("repeat-document-inventory", {
                "workspace": self.workspace, "documents": sorted(inventory),
                "run_created_documents": self.created}, "destination_document_inventory")
            self.set_case("R04", repeat, [receipt, repeat_receipt, repeat_snapshot, repeat_inventory], elapsed)
        return initial, bindings

    def native_edits(self, document, initial, bindings):
        cc, tc = bindings["customer_columns"], bindings["task_columns"]
        task_id = bindings["task"]["id"]
        customers = bindings["customers_by_code"]
        if not {"north", "south"}.issubset(customers):
            raise ValueError("independent north/south customer identities are absent")
        name_col = cc["Name"]["id"]
        customer_col, estimate_col, double_col = (tc[label]["id"] for label in ("Customer", "Estimate", "Double"))
        north, south = customers["north"]["id"], customers["south"]["id"]
        original_name = customers["south"]["fields"][name_col]
        ref_is_native = tc["Customer"]["fields"].get("type") == "Ref:Customers"

        began = time.perf_counter_ns()
        self.client.cell(document, "Customers", south, name_col, "South renamed")
        renamed = self.client.snapshot(document)
        renamed_state, _ = independent_state(renamed)
        report, report_evidence = self.check("check-renamed")
        trace = self.evidence.put("rename-trace", {"before": initial, "after": renamed,
            "edit": {"table": "Customers", "row": south, "column": name_col, "value": "South renamed"},
            "adapted_state": renamed_state, "source_authority": "synthetic literal control"}, "native_destination_trace")
        self.set_case("P02", {"state": renamed_state, "findings": self.findings(report, {
            "reference_after_rename": f"rename:{SOURCE_TASKS}:{SOURCE_TASK}:cust"})},
            [trace] + report_evidence, time.perf_counter_ns() - began)
        self.client.cell(document, "Customers", south, name_col, original_name)

        began = time.perf_counter_ns()
        self.client.cell(document, "Tasks", task_id, customer_col, north if ref_is_native else SOURCE_NORTH)
        reassigned = self.client.snapshot(document)
        reassigned_state, _ = independent_state(reassigned)
        report, report_evidence = self.check("check-reassigned")
        trace = self.evidence.put("reassignment-trace", {"before": initial, "after": reassigned,
            "edit": {"table": "Tasks", "row": task_id, "column": customer_col,
                     "value": north if ref_is_native else SOURCE_NORTH}, "adapted_state": reassigned_state}, "native_destination_trace")
        self.set_case("P03", {"state": reassigned_state, "findings": self.findings(report, {
            "reference_after_reassignment": f"reassign:{SOURCE_TASKS}:{SOURCE_TASK}:cust"})},
            [trace] + report_evidence, time.perf_counter_ns() - began)
        self.set_case("M01", {"findings": self.findings(report, {
            "reference": f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:cust"})},
            [trace, self.evidence.put("wrong-reference-snapshot", reassigned, "native_destination_snapshot"),
             self.evidence.put("wrong-reference-mutant", {
                "mechanism": "actual destination reference points to north instead of south",
                "document": document, "target_row": north, "actual_state": reassigned_state}, "mutant_manifest")] + report_evidence)
        self.experiments.append({"name": "wrongref", "observed_customer_code": reassigned_state["task"]["customer_code"],
                                 "counterexample_executed": reassigned_state["task"]["customer_code"] != "south",
                                 "checker_reference_finding": self.finding(report, f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:cust")})
        self.client.cell(document, "Tasks", task_id, customer_col, south if ref_is_native else SOURCE_SOUTH)

        seed = read_json(HERE / "seed-workspace.json")
        began = time.perf_counter_ns()
        observed = []
        steps = []
        for control in seed["formula_literal_controls"]:
            self.client.cell(document, "Tasks", task_id, estimate_col, control["input"])
            snapshot = self.client.snapshot(document)
            state, _ = independent_state(snapshot)
            observed.append(state["task"]["double"])
            steps.append({"edit": control["input"], "result": state["task"]["double"],
                          "expected_literal": control["expected"], "snapshot": snapshot,
                          "agrees_as_json_number": type(state["task"]["double"]) in (int, float)
                              and equal_json(state["task"]["double"], control["expected"])})
        self.client.cell(document, "Tasks", task_id, estimate_col, 3)
        report, report_evidence = self.check("check-after-formula-edits")
        trace = self.evidence.put("formula-edit-trace", {"document": document, "steps": steps,
            "native_source_trace": False, "comparison_authority": "frozen synthetic literal controls"}, "native_destination_trace")
        self.set_case("P04", {"state": {"formula_results": observed}, "findings": self.findings(report, {
            "formula_edits": f"edits:{SOURCE_TASKS}:{SOURCE_TASK}:calc"})},
            [trace] + report_evidence, time.perf_counter_ns() - began)
        self.experiments.append({"name": "correct-formula-edits", "results": observed,
                                 "typed_literal_controls_passed": sum(step["agrees_as_json_number"] for step in steps),
                                 "controls": len(steps), "candidate_report_is_separate": True})

        original_formula = {key: value for key, value in tc["Double"]["fields"].items()
                            if key in {"type", "formula", "isFormula"}}
        original_value = bindings["task"]["fields"].get(double_col)
        controls = [("frozenformula", "M04", {"type": "Numeric", "isFormula": False, "formula": ""}),
                    ("plus-three-formula", "M05", {"type": "Numeric", "isFormula": True, "formula": f"${estimate_col} + 3"}),
                    ("numerictext", None, {"type": "Text", "isFormula": True, "formula": f"str(${estimate_col} * 2)"})]
        for name, case_id, mutant_definition in controls:
            began = time.perf_counter_ns()
            self.client.column(document, "Tasks", double_col, mutant_definition)
            if name == "frozenformula":
                self.client.cell(document, "Tasks", task_id, double_col, 6)
            before_edit = self.client.snapshot(document)
            snapshot_state, _ = independent_state(before_edit)
            report, report_evidence = self.check("check-" + name)
            self.client.cell(document, "Tasks", task_id, estimate_col, 7)
            after_edit = self.client.snapshot(document)
            mutated_state, _ = independent_state(after_edit)
            actual = mutated_state["task"]["double"]
            counterexample = not (type(actual) in (int, float) and equal_json(actual, 14))
            mutant = self.evidence.put("mutant-" + name, {
                "mechanism": name, "column_definition": mutant_definition, "before_edit": before_edit,
                "after_edit": after_edit, "typed_expected_literal": 14, "actual": actual,
                "counterexample_executed": counterexample,
                "native_source_trace": False}, "mutant_manifest")
            trace = self.evidence.put("mutant-edit-" + name, {
                "document": document, "input": 7, "initial_result": snapshot_state["task"]["double"],
                "actual_result": actual, "literal_result": 14, "counterexample_executed": counterexample},
                "native_destination_trace")
            findings = self.findings(report, {"formula_snapshot": f"snapshot:{SOURCE_TASKS}:{SOURCE_TASK}:calc",
                                              "formula_edits": f"edits:{SOURCE_TASKS}:{SOURCE_TASK}:calc"})
            if case_id:
                self.set_case(case_id, {"findings": findings}, [mutant, trace] + report_evidence,
                              time.perf_counter_ns() - began)
            self.experiments.append({"name": name, "actual_after_7": actual,
                                     "counterexample_executed": counterexample,
                                     "initial_snapshot_agreed": equal_json(snapshot_state["task"]["double"], 6),
                                     "checker_findings": findings,
                                     "report_metrics_available": self.name == "uncede"})
            self.client.cell(document, "Tasks", task_id, estimate_col, 3)
            self.client.column(document, "Tasks", double_col, original_formula)
            if not original_formula.get("isFormula"):
                self.client.cell(document, "Tasks", task_id, double_col, original_value)
        final = self.client.snapshot(document)
        final_state, _ = independent_state(final)
        initial_state, _ = independent_state(initial)
        if not equal_json(final_state, initial_state):
            raise RuntimeError("synthetic document controls did not restore the initial observed values and types")

    def extra_identity_mutants(self, document, initial, bindings):
        cc, tc = bindings["customer_columns"], bindings["task_columns"]
        customers = bindings["customers_by_code"]
        north, south = customers["north"]["id"], customers["south"]["id"]
        task_id = bindings["task"]["id"]
        customer_col = tc["Customer"]["id"]
        name_col = cc["Name"]["id"]
        native_ref = tc["Customer"]["fields"].get("type") == "Ref:Customers"
        original_ref = south if native_ref else SOURCE_SOUTH

        began = time.perf_counter_ns()
        self.client.cell(document, "Tasks", task_id, customer_col, north if native_ref else SOURCE_NORTH)
        self.client.request("POST", "api", "docs", document, "tables", "Customers", "records", "delete", payload=[south])
        merged = self.client.snapshot(document)
        merged_state, _ = independent_state(merged)
        report, reports = self.check("check-merged-identity")
        evidence = self.evidence.put("merged-identity-mutant", {
            "before": initial, "after": merged,
            "mechanism": "Both duplicate Acme customers collapsed into the north row; south deleted and task reassigned",
            "observed_customer_count": merged_state["customers"]["count"]}, "mutant_manifest")
        snapshot = self.evidence.put("merged-identity-snapshot", merged, "native_destination_snapshot")
        self.set_case("M02", {"findings": self.findings(report, {
            "identity": f"identity:{SOURCE_CUSTOMERS}"})}, [evidence, snapshot] + reports,
            time.perf_counter_ns() - began)
        self.experiments.append({"name": "mergedidentity", "observed_customers": merged_state["customers"]["count"],
                                 "counterexample_executed": merged_state["customers"]["count"] == 1,
                                 "checker_identity_finding": self.finding(report, f"identity:{SOURCE_CUSTOMERS}")})
        self.client.apply(document, [["AddRecord", "Customers", south, customers["south"]["fields"]]])
        self.client.cell(document, "Tasks", task_id, customer_col, original_ref)

        began = time.perf_counter_ns()
        original_column = {key: value for key, value in tc["Customer"]["fields"].items()
                           if key in {"type", "formula", "isFormula"}}
        self.client.column(document, "Tasks", customer_col, {"type": "Text", "isFormula": False, "formula": ""})
        self.client.cell(document, "Tasks", task_id, customer_col, "Acme")
        self.client.cell(document, "Customers", south, name_col, "South renamed")
        renamed = self.client.snapshot(document)
        renamed_state, _ = independent_state(renamed)
        report, reports = self.check("check-display-text-reference")
        mutant = self.evidence.put("display-text-reference-mutant", {
            "mechanism": "Actual reference column replaced by display text Acme before renaming the target",
            "before": initial, "after": renamed, "adapted_state": renamed_state}, "mutant_manifest")
        trace = self.evidence.put("display-text-rename-trace", {
            "document": document, "customer_row": south, "renamed_to": "South renamed",
            "observed_reference_type": renamed_state["reference_type"],
            "actual_target_code": renamed_state["task"]["customer_code"]}, "native_destination_trace")
        self.set_case("M03", {"findings": self.findings(report, {
            "reference_after_rename": f"rename:{SOURCE_TASKS}:{SOURCE_TASK}:cust"})},
            [mutant, trace] + reports, time.perf_counter_ns() - began)
        self.experiments.append({"name": "displaytext-reference", "counterexample_executed": renamed_state["reference_type"] == "Text",
                                 "checker_rename_finding": self.finding(report, f"rename:{SOURCE_TASKS}:{SOURCE_TASK}:cust")})
        self.client.cell(document, "Customers", south, name_col, customers["south"]["fields"][name_col])
        self.client.column(document, "Tasks", customer_col, original_column)
        self.client.cell(document, "Tasks", task_id, customer_col, original_ref)
        final = self.client.snapshot(document)
        if not equal_json(independent_state(final)[0], independent_state(initial)[0]):
            raise RuntimeError("identity mutants did not restore the initial observed values and types")

    def mutated_run(self, name):
        target = self.root / "mutants" / name
        target.parent.mkdir(exist_ok=True, mode=0o700)
        shutil.copytree(self.run_directory, target)
        return target

    def object_input(self, directory, value, kind=None):
        data = encoded(value)
        digest = sha(data)
        path = directory / "objects" / digest
        if path.exists() and path.read_bytes() != data:
            raise ValueError("benchmark object name collision")
        path.write_bytes(data)
        path.chmod(0o600)
        if kind:
            reference = {"format_version": 1, "kind": kind, "digest": digest}
            (directory / f"{kind}.ref").write_bytes(encoded(reference))
        return digest

    def adversarial_artifacts(self, document):
        if self.name != "uncede":
            return
        baseline = self.client.snapshot(document)
        candidate = read_ref(self.run_directory, "candidate")

        began = time.perf_counter_ns()
        corrupt = self.root / "corrupt-capture"
        shutil.copytree(self.root / "capture", corrupt)
        capture = read_ref(corrupt, "capture")
        victim = capture["observations"][0]["response"]["body"]
        (corrupt / "objects" / victim).write_bytes(b'{"tampered":true}')
        evidence_start = len(self.evidence.entries)
        _, report_receipt, _ = self.cli_run("reject-tampered-capture", [
            "assess", "--capture", corrupt, "--out", self.root / "corrupt-capture-assessment"], allowed=(1,))
        failure = read_json(self.root / report_receipt["path"])
        if "digest" not in failure["stderr"].lower():
            raise RuntimeError("tampered capture was rejected for an unexpected reason")
        after = self.client.snapshot(document)
        unchanged = after == baseline
        if not unchanged:
            raise RuntimeError("candidate state changed during local tampered-capture assessment")
        tamper = self.evidence.put("tampered-capture", {
            "source_capture": read_json(corrupt / "capture.ref"), "changed_blob": victim,
            "retained_declared_digest": victim, "actual_changed_blob_sha256": file_sha(corrupt / "objects" / victim),
            "destination_state_unchanged": unchanged, "cli_had_destination_configuration": False,
            "cli_had_runtime_destination_credential": False}, "raw_capture")
        logs = [item for item in self.evidence.entries[evidence_start:] if item["kind"] == "destination_request_log"]
        self.set_case("V03", {"outcome": "blocked", "effects": {"sensitive_row_writes": 0}},
                      [tamper, report_receipt] + logs, time.perf_counter_ns() - began)

        began = time.perf_counter_ns()
        swapped = self.mutated_run("swapped-correspondence")
        false_candidate = copy.deepcopy(candidate)
        table = next(t for t in false_candidate["tables"] if t["source_data_source"] == SOURCE_CUSTOMERS)
        if len(table["rows"]) != 2:
            raise ValueError("swapped-correspondence control requires exactly two customers")
        table["rows"][0]["source_record"], table["rows"][1]["source_record"] = table["rows"][1]["source_record"], table["rows"][0]["source_record"]
        false_digest = self.object_input(swapped, false_candidate, "candidate")
        report, receipt, elapsed = self.cli_run("check-swapped-correspondence", ["check", "--run", swapped], allowed=(0, 2), native=True)
        actual_snapshot = self.client.snapshot(document)
        mutation = self.evidence.put("swapped-correspondence", {
            "original_candidate": candidate, "submitted_candidate": false_candidate,
            "submitted_candidate_digest": false_digest,
            "actual_destination_snapshot": actual_snapshot,
            "mechanism": "False north/south source identity labels and corresponding source-to-row claim"}, "mutant_manifest")
        self.set_case("M06", {"findings": self.findings(report, {"identity": f"identity:{SOURCE_CUSTOMERS}"})},
                      [mutation, receipt, self.evidence.put("swapped-map-native-snapshot", actual_snapshot,
                                                         "native_destination_snapshot")] + self.source_evidence,
                      time.perf_counter_ns() - began)

        began = time.perf_counter_ns()
        contract = read_ref(self.run_directory, "contract")
        obligation = next(o for o in contract["obligations"] if o["id"] == f"edits:{SOURCE_TASKS}:{SOURCE_TASK}:calc")
        naked = {"format_version": 1, "capture": candidate["capture"], "origin": "native",
                 "obligation": obligation["id"], "steps": obligation["scenario"]["steps"],
                 "observations": [], "assumptions": ["Adversarial native tag without any admitted raw observation"]}
        tagged = self.mutated_run("naked-native-tag")
        naked_digest = self.object_input(tagged, naked)
        report, receipt, _ = self.cli_run("check-naked-native-tag", ["check", "--run", tagged,
            "--source-trace", naked_digest], allowed=(0, 2), native=True)
        submission = self.evidence.put("naked-native-tag", {"submitted_trace": naked,
            "digest": naked_digest, "actual_source_origin": "synthetic",
            "native_source_observation_count": 0}, "submitted_case")
        self.set_case("M07", {"findings": self.findings(report, {"formula_edits": obligation["id"]})},
                      [submission, receipt], time.perf_counter_ns() - began)

        began = time.perf_counter_ns()
        mismatched = self.mutated_run("mismatched-rule-dependency")
        plan = read_ref(mismatched, "plan")
        original_rules = plan["rules"]
        plan["rules"] = original_rules + ":adversarial-changed-rule-digest"
        altered_plan = self.object_input(mismatched, plan, "plan")
        before = self.client.snapshot(document)
        evidence_start = len(self.evidence.entries)
        _, receipt, _ = self.cli_run("reject-dependency-mismatch", ["migrate", "--run", mismatched,
            "--grist-url", self.grist_url, "--workspace", self.workspace], allowed=(1,), native=True)
        failure = read_json(self.root / receipt["path"])
        if "plan does not match" not in failure["stderr"].lower():
            raise RuntimeError("dependency mismatch was rejected for an unexpected reason")
        after = self.client.snapshot(document)
        if before != after:
            raise RuntimeError("dependency rejection changed the native destination")
        dependency = self.evidence.put("dependency-mismatch", {
            "changed_plan": altered_plan, "original_rules": original_rules, "submitted_rules": plan["rules"],
            "candidate_destination": candidate["destination"], "before": before, "after": after,
            "applied_row_write_inference": "Unchanged native action head and row snapshot; CLI request attempts were not separately proxied"}, "dependency_manifests")
        logs = [item for item in self.evidence.entries[evidence_start:] if item["kind"] == "destination_request_log"]
        self.set_case("R06", {"outcome": "blocked", "effects": {"new_row_writes": 0}},
                      [dependency, receipt] + logs, time.perf_counter_ns() - began)

        began = time.perf_counter_ns()
        backup_directory = self.root / "portable-backup"
        _, backup_receipt, _ = self.cli_run("backup-for-corruption-control", ["backup", "--run", self.run_directory,
            "--out", backup_directory], native=True)
        backup = read_ref(backup_directory, "backup")
        corrupt_backup = self.root / "corrupt-backup"
        shutil.copytree(backup_directory, corrupt_backup)
        victim = corrupt_backup / "objects" / backup["document_blob"]
        victim.write_bytes(b"SQLite format 3\0adversarial-tampering")
        before_inventory = self.client.inventory()
        restore_directory = self.root / "rejected-restore"
        _, restore_receipt, _ = self.cli_run("reject-corrupt-backup", ["restore", "--backup", corrupt_backup,
            "--out", restore_directory, "--grist-url", self.grist_url, "--workspace", self.workspace], allowed=(1,), native=True)
        failure = read_json(self.root / restore_receipt["path"])
        if "digest" not in failure["stderr"].lower():
            raise RuntimeError("corrupt backup was rejected for an unexpected reason")
        after_inventory = self.client.inventory()
        if before_inventory != after_inventory or (restore_directory / "candidate.ref").exists():
            raise RuntimeError("corrupt backup created a destination or candidate")
        manifest = self.evidence.put("corrupt-backup", {"backup": backup,
            "declared_blob": backup["document_blob"], "changed_blob_sha256": file_sha(victim),
            "workspace_documents_before": sorted(before_inventory), "workspace_documents_after": sorted(after_inventory),
            "candidate_reference_created": False, "checker_evaluation_created": False}, "backup_manifest")
        restore_log = self.evidence.put("corrupt-backup-restore-lifecycle", {
            "restore_command_receipt": restore_receipt, "outcome": "blocked",
            "verdict": "not_checked", "basis": "Integrity failure before candidate creation, with no evaluation or new destination document"}, "clean_restore_log")
        self.set_case("O03", {"outcome": "blocked", "verdict": "not_checked"},
                      [manifest, backup_receipt, restore_receipt, restore_log], time.perf_counter_ns() - began)

    def offline_restore(self, original_document):
        """Execute O02 only inside its supported explicit destination scope."""
        if self.name != "uncede" or self.workspace != 4:
            return
        began, evidence_start = time.perf_counter_ns(), len(self.evidence.entries)
        try:
            backup_directory = self.root / "offline-portable-backup"
            _, backup_receipt, _ = self.cli_run("backup-for-clean-offline-restore", [
                "backup", "--run", self.run_directory, "--out", backup_directory], native=True)
            original = read_ref(self.run_directory, "candidate")
            backup_manifest = self.evidence.put("clean-offline-backup", {
                "manifest": read_ref(backup_directory, "backup"),
                "capture": read_ref(backup_directory, "capture"),
                "original_document": original_document,
                "source_origin": "synthetic", "native_source_edit_evidence": False}, "backup_manifest")
            admitted, raw_receipts = execute_offline_restore(ROOT, self.cli, backup_directory,
                self.run_directory, self.root / "capture", self.grist_url, self.client._token, self.evidence)
            document, restored = admitted["document"], admitted["candidate"]
            if document == original_document or restored["run_id"] == original["run_id"]:
                raise ValueError("clean restoration reused the original document or journal identity")
            if any(restored[key] != original[key] for key in ("capture", "contract", "plan")):
                raise ValueError("clean restore changed a bound source, contract or plan")
            self.client.register(document)
            self.created.append(document)
            snapshot = self.client.snapshot(document)
            state, _ = independent_state(snapshot)
            trace = self.evidence.put("clean-offline-native-observation", {
                "snapshot": snapshot, "adapted_state": state,
                "reload": admitted["reload"], "boundary": admitted["boundary"],
                "source_comparison": "Frozen synthetic literals only; no native Notion edit equivalence"}, "native_destination_trace")
            lifecycle = self.evidence.put("clean-offline-restore-lifecycle", {
                "original_candidate": original, "fresh_candidate": restored,
                "filesystem_denial": admitted["filesystem"],
                "original_journal_used": False, "basis": "Original project hidden by tmpfs before launching restore; portable package excludes the recovery journal; fresh document and run identities are observed"}, "clean_restore_log")
            policy = self.evidence.put("clean-offline-egress-policy", {
                "host_bridge": admitted["policy"], "boundary": admitted["boundary"]}, "egress_denial_policy")
            network = self.evidence.put("clean-offline-egress-attempt", admitted["network"], "egress_attempt_log")
            report = self.evidence.put("clean-offline-check-report", admitted["check_receipt"], "candidate_report")
            receipts = [backup_receipt, backup_manifest, lifecycle, policy, network, trace, report] + raw_receipts
            self.set_case("O02", {"state": state, "effects": {"original_journal_used": False}},
                          receipts, time.perf_counter_ns() - began)
            self.rows["O01"]["evidence"] = [policy, network, trace, report]
            self.rows["O01"]["reason"] = "Fresh O02 evidence includes a native document force-reload and new reads. The frozen O01 destination restart is not established, so this row remains unavailable."
            self.experiments.append({"name": "offline-clean-restore", "document": document,
                "native_document_reload": True, "server_restart": False,
                "original_journal_available": False, "native_source_equivalence": False})
        except Exception as error:
            message = self.evidence.safe(str(error))
            failure = self.evidence.put("clean-offline-error", {"error": message}, "runner_error")
            self.rows["O02"] = {"id": "O02", "status": "failed", "observations": {},
                "evidence": self.evidence.entries[evidence_start:] or [failure],
                "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}

    def recovery_controls(self):
        """Use separate journals and actual post-commit response loss per case."""
        if self.name != "uncede":
            return
        for case, mode in (("R01", "row-response"), ("R02", "creation-response"),
                           ("R03", "creation-and-alias-response")):
            began, evidence_start = time.perf_counter_ns(), len(self.evidence.entries)
            try:
                directory = self.root / "recovery-controls" / case
                _, assessed, _ = self.cli_run("recovery-" + case + "-assess", [
                    "assess", "--capture", self.root / "capture", "--out", directory])
                before_inventory = self.client.inventory()
                before_journal = journal_snapshot(directory)
                with FaultProxy(self.client, self.evidence, mode, journal_directory=directory) as proxy:
                    arguments = ["migrate", "--run", directory, "--grist-url", proxy.url,
                                 "--workspace", self.workspace]
                    _, first, _ = self.cli_run("recovery-" + case + "-interrupted", arguments,
                                                allowed=(1,), native=True)
                    if not proxy.injected or proxy.document is None:
                        raise RuntimeError("the intended actual committed write was never suppressed")
                    self.created.append(proxy.document)
                    interrupted_journal = journal_snapshot(directory)
                    first_candidate = (directory / "candidate.ref").exists()
                    _, resumed, _ = self.cli_run("recovery-" + case + "-resume", arguments,
                        allowed=(0, 2) if case in {"R01", "R02"} else (1,), native=True)
                    final_journal = journal_snapshot(directory)
                    after_inventory = self.client.inventory()
                    inventory = self.evidence.put("recovery-" + case + "-inventory", {
                        "workspace": self.workspace, "before": sorted(before_inventory),
                        "after": sorted(after_inventory), "new_documents": sorted(after_inventory - before_inventory),
                        "observed_committed_document": proxy.document,
                        "document_creation_attempts_through_proxy": proxy.creation_attempts,
                        "posted_alias": proxy.alias, "posted_external_marker": proxy.marker,
                        "actual_native_alias_responses": proxy.alias_responses,
                        "alias_lookup_attempts": proxy.alias_lookup_attempts,
                        "alias_lookup_matches": proxy.alias_lookup_matches,
                        "alias_responses_suppressed": proxy.alias_lookup_responses_suppressed,
                        "alias_responses_delivered": proxy.alias_lookup_responses_delivered}, "destination_document_inventory")
                    workspace_org = (proxy.workspace_metadata.get("org")
                        if isinstance(proxy.workspace_metadata, dict) else None)
                    scope = {"base_url": proxy.url.rstrip("/") + "/", "workspace": self.workspace, "owner": self.client.owner,
                             "organization": workspace_org.get("id") if isinstance(workspace_org, dict) else None}
                    assessed_plan = read_json(directory / "plan.ref")["digest"]
                    durable_binding = creation_claim_binding(proxy.creation_journal, proxy.alias,
                        proxy.marker, scope, assessed_plan, proxy.creation_body)
                    alias_bindings = [creation_claim_binding(snapshot, proxy.alias,
                        proxy.marker, scope, assessed_plan, proxy.creation_body)
                        for snapshot in proxy.alias_journals]
                    aliases_bound = bool(alias_bindings) and all(all(item.values()) for item in alias_bindings)
                    final_binding = creation_claim_binding(final_journal, proxy.alias,
                        proxy.marker, scope, assessed_plan, proxy.creation_body)
                    original_claim = journal_metadata(proxy.creation_journal or {}).get("document_creation_claim_v1")
                    original_claim = original_claim if isinstance(original_claim, dict) else {}
                    journal = self.evidence.put("recovery-" + case + "-journal", {
                        "before": before_journal, "after_response_loss": interrupted_journal,
                        "immediately_before_native_creation": proxy.creation_journal,
                        "durable_request_binding": durable_binding,
                        "durable_alias_lookup_bindings": alias_bindings,
                        "final_durable_request_binding": final_binding,
                        "after_resume": final_journal, "candidate_after_response_loss": first_candidate,
                        "candidate_after_resume": (directory / "candidate.ref").exists(),
                        "process_boundary": "The first actual CLI process exited after stream loss; a second CLI process resumed the same journal",
                        "candidate_endpoint": proxy.url,
                        "endpoint_lifetime": "This diagnostic candidate uses the temporary proxy endpoint. Canonical observer reads verify its native document; the endpoint closes after this case."}, "journal_transition_log")
                    if case in {"R01", "R02"}:
                        candidate = read_ref(directory, "candidate")
                        if candidate["destination"]["document_id"] != proxy.document:
                            raise RuntimeError("resumed migration did not retain its original native document")
                        snapshot = self.client.snapshot(proxy.document)
                        state, bindings = independent_state(snapshot)
                        columns = bindings["task_columns"]
                        seed = read_json(HERE / "seed-workspace.json")
                        recipe = seed["tasks"][0]
                        customers = {customer["alias"]: customer for customer in seed["customers"]}
                        target = customers[recipe["customer_alias"]]
                        expected_state = {"customers": {"count": len(seed["customers"])},
                            "tasks": {"count": len(seed["tasks"])},
                            "task": {"customer_code": target["code"], "customer_name": target["name"],
                                     "estimate": recipe["estimate"], "double": recipe["double"]},
                            "customer_active_by_code": {customer["code"]: customer["active"]
                                                        for customer in seed["customers"]},
                            "reference_type": "Ref:Customers"}
                        observed_names = {code: row["fields"].get(bindings["customer_columns"]["Name"]["id"])
                                          for code, row in bindings["customers_by_code"].items()}
                        seed_matches = (equal_json(state, expected_state)
                            and observed_names == {customer["code"]: customer["name"] for customer in seed["customers"]}
                            and bindings["task"]["fields"].get(columns["Name"]["id"]) == recipe["title"])
                        complete = (seed_matches
                            and columns["Double"]["fields"].get("type") == "Numeric"
                            and columns["Double"]["fields"].get("isFormula") is True
                            and proxy.creation_attempts == proxy.creations == proxy.customer_row_attempts == 1
                            and after_inventory - before_inventory == {proxy.document})
                        if case == "R02":
                            complete = (complete and not first_candidate
                                and proxy.creation_response_suppressed
                                and proxy.alias is not None and proxy.alias != proxy.document
                                and proxy.alias_lookup_matches >= 1
                                and proxy.alias_lookup_responses_delivered >= 1
                                and proxy.alias_lookup_responses_suppressed == 0
                                and candidate["run_id"] == original_claim.get("run_id")
                                and candidate["plan"] == assessed_plan
                                and all(durable_binding.values()) and aliases_bound
                                and all(final_binding.values()))
                        behavior_receipts = []
                        if complete:
                            control = next(control for control in seed["formula_literal_controls"] if control["input"] == 7)
                            try:
                                self.client.cell(proxy.document, "Tasks", bindings["task"]["id"],
                                                 columns["Estimate"]["id"], control["input"])
                                edited = self.client.snapshot(proxy.document)
                                edited_state, _ = independent_state(edited)
                            finally:
                                self.client.cell(proxy.document, "Tasks", bindings["task"]["id"],
                                                 columns["Estimate"]["id"], recipe["estimate"])
                            restored = self.client.snapshot(proxy.document)
                            restored_values = equal_json(restored["tables"], snapshot["tables"])
                            live_formula = (type(edited_state["task"]["double"]) in (int, float)
                                and equal_json(edited_state["task"]["double"], control["expected"])
                                and equal_json(edited_state["task"]["estimate"], control["input"])
                                and edited_state["task"]["customer_code"] == target["code"])
                            complete = complete and live_formula and restored_values
                            behavior_receipts.append(self.evidence.put("recovery-live-formula-edit", {
                                "before": snapshot, "after_edit": edited, "after_restoration": restored,
                                "literal_control": control, "live_formula_control_agrees": live_formula,
                                "initial_values_and_schema_restored": restored_values,
                                "native_source_trace": False,
                                "comparison_authority": "Frozen synthetic literal control; no compiler formula evaluator"},
                                "native_destination_trace"))
                        native = self.evidence.put("recovery-final-native-snapshot", {
                            "snapshot": snapshot, "candidate": candidate, "adapted_state": state,
                            "expected_seed_state": expected_state, "declared_seed_state_agrees": seed_matches,
                            "finite_completion_controls_agree": complete}, "native_destination_snapshot")
                        if case == "R01":
                            observations = {"outcome": "completed" if complete else "inconsistent",
                                "state": state, "effects": {"duplicate_rows": max(0, state["customers"]["count"] - 2)
                                    + max(0, state["tasks"]["count"] - 1)}}
                        else:
                            observations = {"outcome": "completed" if complete else "inconsistent",
                                "state": {"run_owned_documents": len(after_inventory - before_inventory),
                                    "recovered_original_document": candidate["destination"]["document_id"] == proxy.document},
                                "observed_native_state": state,
                                "effects": {"creation_attempts": proxy.creation_attempts}}
                        extra = [native] + behavior_receipts
                    else:
                        candidate_exists = (directory / "candidate.ref").exists()
                        failure = read_json(self.root / resumed["path"])
                        metadata = journal_metadata(final_journal)
                        # Both positive native responses must actually exist and
                        # be hidden. A failed resume without that fault does not
                        # establish this two-response uncertainty control.
                        ambiguous = (failure["returncode"] == 1
                            and proxy.creation_response_suppressed
                            and proxy.alias_lookup_matches >= 1
                            and proxy.alias_lookup_responses_suppressed == proxy.alias_lookup_successes
                            and proxy.alias_lookup_responses_delivered == 0
                            and all(durable_binding.values()) and aliases_bound
                            and all(final_binding.values())
                            and metadata.get("document_creation_intent") is True
                            and metadata.get("document_creation_claim_v1") == original_claim
                            and "document_id" not in metadata and not candidate_exists
                            and after_inventory - before_inventory == {proxy.document})
                        observations = {"outcome": "interrupted" if ambiguous else "unestablished",
                            "effects": {"blind_document_retry": proxy.creation_attempts > 1},
                            "automatic_recovery_credit": candidate_exists,
                            "fault": "Successful create response and successful matching native alias lookup response suppressed; no native status or identity is fabricated"}
                        extra = []
                    receipts = [first, resumed, inventory, journal] + extra
                self.set_case(case, observations, receipts + proxy.receipts, time.perf_counter_ns() - began)
            except Exception as error:
                message = self.evidence.safe(str(error))
                failure = self.evidence.put("recovery-" + case + "-error", {"error": message}, "runner_error")
                self.created = sorted(set(self.created) | self.client.owned)
                self.rows[case] = {"id": case, "status": "failed", "observations": {},
                    "evidence": self.evidence.entries[evidence_start:] or [failure],
                    "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}

    def finish(self):
        evidence_class = "hybrid" if self.client and self.created else "synthetic_control"
        retained_native_source = getattr(self, "retained_native_source_evidence", False)
        bundle = {"format_version": 1, "suite_sha256": file_sha(HERE / "suite.json"),
                  "system": {"name": self.name, "build": file_sha(self.cli) if self.name == "uncede"
                             else self.baseline_build},
                  "evidence_class": evidence_class, "cases": list(self.rows.values()),
                  "scope": "Public development only. Synthetic source controls and actual native Grist when available. A separately declared subset may use retained native source traces; the whole bundle remains hybrid.",
                  "native_source_access": False,
                  "retained_native_source_evidence": retained_native_source,
                  "report_metric_comparability": "implemented" if self.name == "uncede" else "unavailable; no baseline preservation report",
                  "phase_error": self.phase_error}
        bundle = self.evidence.safe(bundle)
        results_file = self.evidence.write("results.json", encoded(bundle) + b"\n", "benchmark_result")
        scored = score(self.suite, file_sha(HERE / "suite.json"), bundle, self.root.resolve())
        scored_file = self.evidence.write("score.json", encoded(scored) + b"\n", "benchmark_score")
        measurements = {"experiments": self.experiments, "timing": self.timing,
                        "timing_interpretation": "diagnostic samples; no speed comparison, release claim or ranking",
                        "commands": self.command_count, "http_requests_by_observer": self.client.requests if self.client else 0,
                        "http_errors_by_observer": self.client.errors if self.client else 0,
                        "cli_http_request_count": "R01/R02/R03 and the operational V01/R05/R07/P05 paths use scoped recorders. Other CLI traffic is not independently counted.",
                        "created_documents": self.created, "workspace": self.workspace,
                        "cleanup": "Retained disposable fixture documents for inspection; no pre-existing document changed"}
        measurements_file = self.evidence.write("measurements.json", encoded(self.evidence.safe(measurements)) + b"\n", "raw_measurements")
        self.evidence.write("integrity.json", encoded({"format_version": 1,
            "files": self.evidence.entries.copy(), "credential_retention": "prohibited"}) + b"\n", "integrity_index")
        return {"system": self.name, "evidence_class": evidence_class,
                "protocol_cases": scored["protocol_cases"], "protocol_assertions": scored["protocol_assertions"],
                "native_qualified_cases": scored["native_qualified_cases"],
                "retained_native_source_evidence": retained_native_source,
                "created_documents": self.created, "phase_error": self.phase_error,
                "files": [results_file, scored_file, measurements_file]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=ROOT / "target/debug/uncede")
    parser.add_argument("--workspace", type=int, required=True,
                        help="Explicit existing owner-restricted workspace; writes only create synthetic fixture documents")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--systems", default=",".join(DEFAULT_SYSTEMS))
    parser.add_argument("--execute-disposable", action="store_true",
                        help="Grant destination creation and mutation only for this invocation's new fixture documents")
    parser.add_argument("--inventory-validator", type=Path,
                        help="Checker inventory example built with this CLI; copied into the retained tool package")
    parser.add_argument("--stale-probe-driver", type=Path,
                        help="Checker stale_probe example built with this CLI; copied into the retained tool package")
    parser.add_argument("--restart-session", help="Explicit managed fixture session for the full backend restart case")
    parser.add_argument("--restart-owner-pid", type=int, help="Stable harness PID owning the managed fixture")
    parser.add_argument("--native-source-run", type=Path,
                        help="Retained native fixture capture, frozen contract and admitted source traces; source service access stays disabled")
    args = parser.parse_args()
    os.umask(0o077)
    suite = frozen_protocol()
    systems = args.systems.split(",")
    if len(set(systems)) != len(systems) or any(s not in DEFAULT_SYSTEMS for s in systems):
        parser.error("--systems must name distinct supported systems")
    if args.workspace <= 0:
        parser.error("--workspace must be positive")
    if (args.restart_session is None) != (args.restart_owner_pid is None):
        parser.error("--restart-session and --restart-owner-pid must be supplied together")
    if args.restart_session is not None and (not args.execute_disposable or args.workspace != 4
            or not args.restart_session or args.restart_owner_pid <= 1):
        parser.error("restart requires disposable workspace 4 and a nonempty session with stable owner PID")
    if args.native_source_run and not args.native_source_run.is_dir():
        parser.error("--native-source-run must name an existing retained fixture run")
    out = args.out.resolve()
    permitted = (ROOT / ".uncede-work/benchmark-runs").resolve()
    if not out.is_relative_to(permitted) or out == permitted or out.exists():
        parser.error("--out must be a fresh child of .uncede-work/benchmark-runs")
    cli = args.cli.resolve()
    if not cli.is_file() or not os.access(cli, os.X_OK):
        parser.error("--cli must be an existing executable Uncede binary")
    validator_selection = args.inventory_validator or os.environ.get("UNCEDE_INVENTORY_VALIDATOR")
    validator = Path(validator_selection).resolve() if validator_selection else cli.parent / "examples/validate_inventory"
    stale_driver = args.stale_probe_driver or cli.parent / "examples/stale_probe"
    for explicit, helper, flag in ((validator_selection, validator, "--inventory-validator or UNCEDE_INVENTORY_VALIDATOR"),
                                   (args.stale_probe_driver, stale_driver, "--stale-probe-driver")):
        if explicit and not helper.is_file():
            parser.error(flag + " must be an existing built checker example")
    token, base = os.environ.get("GRIST_API_KEY"), os.environ.get("GRIST_URL")
    live = bool(args.execute_disposable and token and base)
    out.mkdir(parents=True, mode=0o700)
    tool = out / "tool/uncede"
    tool.parent.mkdir(mode=0o700)
    shutil.copyfile(cli, tool)
    tool.chmod(0o700)
    seed = read_json(HERE / "seed-workspace.json")
    fixture = prepare_fixture(out / "input-fixture", seed)
    top_evidence = Evidence(out, token)
    validator_receipt = None
    if validator.is_file():
        validator_receipt = top_evidence.write("tool/examples/validate_inventory",
                                              validator.read_bytes(), "checker_inventory_validator")
        (out / validator_receipt["path"]).chmod(0o700)
    stale_driver_receipt = None
    if stale_driver.is_file():
        stale_driver_receipt = top_evidence.write("tool/examples/stale_probe",
                                                 stale_driver.read_bytes(), "checker_stale_probe_driver")
        (out / stale_driver_receipt["path"]).chmod(0o700)
    implementation = []
    for name in ("run.py", "support.py", "gap_controls.py", "extended_controls.py", "operational_controls.py", "offline_control.py", "fault_controls.py", "permission_controls.py", "inventory_controls.py", "null_controls.py", "allocation_controls.py", "native_trace_controls.py", "stale_trace_controls.py", "native_campaign.py", "evidence_integrity.py", "restart_controls.py", "verify.py", "score.py", "suite.json", "seed-workspace.json", "provenance.json"):
        implementation.append(top_evidence.write(Path("tool/implementation") / name,
                                                 (HERE / name).read_bytes(), "benchmark_implementation"))
    metadata = top_evidence.put("environment", {
        **host_metadata(tool), "source_fixture_sha256": file_sha(fixture),
        "seed_sha256": file_sha(HERE / "seed-workspace.json"),
        "suite_sha256": file_sha(HERE / "suite.json"), "workspace": args.workspace,
        "native_destination_enabled": live,
        "plan": "Observe equal-input behavior and checker controls. No performance or ranking decision is supported by this run.",
        "native_source_evidence_available": args.native_source_run is not None,
        "native_source_input": str(args.native_source_run.resolve()) if args.native_source_run else None,
        "inventory_validator": validator_receipt,
        "stale_probe_driver": stale_driver_receipt,
        "managed_restart_opt_in": args.restart_session is not None,
        "implementation": implementation,
        "authorization": "Only newly created disposable fixture documents in the explicit workspace"}, "run_environment")
    summaries = []
    for system in systems:
        directory = out / system
        directory.mkdir(mode=0o700)
        run = SystemRun(system, directory, suite, tool, base, token, args.workspace, live)
        run.native_source_run = args.native_source_run.resolve() if args.native_source_run else None
        run.inventory_validator = out / validator_receipt["path"] if validator_receipt else None
        run.stale_probe_driver = out / stale_driver_receipt["path"] if stale_driver_receipt else None
        try:
            document = run.setup(fixture)
            if document:
                initial, bindings = run.base_cases(document)
                run.source_gap_controls(fixture, document)
                execute_extended_controls(run, fixture, document)
                run.native_edits(document, initial, bindings)
                run.extra_identity_mutants(document, initial, bindings)
                run.adversarial_artifacts(document)
                run.recovery_controls()
                execute_operational_controls(run, fixture)
                execute_permission_controls(run, fixture)
                execute_inventory_controls(run, fixture)
                execute_null_controls(run, fixture)
                execute_allocation_controls(run, fixture)
                execute_native_trace_controls(run, fixture)
                execute_stale_trace_controls(run, fixture)
                run.offline_restore(document)
                new_origin = execute_restart_controls(run, args.restart_session, args.restart_owner_pid)
                if new_origin:
                    base = new_origin
        except Exception as error:
            run.phase_error = run.evidence.safe(str(error))
            run.evidence.put("runner-error", {"error": run.phase_error,
                "native_source_evidence": False}, "runner_error")
            for row in run.rows.values():
                if row["status"] == "unavailable":
                    row["reason"] = "Execution stopped before this case. " + row["reason"]
        summaries.append(run.finish())
    implementation_changed = [item["path"] for item in implementation
                              if file_sha(HERE / Path(item["path"]).name) != item["sha256"]]
    summary = {"format_version": 1, "suite_sha256": file_sha(HERE / "suite.json"),
               "fixed_case_count": 39, "fixed_assertion_count": 92,
               "systems": summaries, "environment": metadata,
               "native_source_evidence": any(s["retained_native_source_evidence"] for s in summaries),
               "ranking_claim": None,
               "implementation_changed_during_execution": implementation_changed,
               "timing_claim": "No comparative performance claim. Timing values are diagnostic only.",
               "report_metrics": "Baseline reports are unavailable. Missing reports are not measured silent loss.",
               "remaining_cases": "Every unexecuted or unavailable case remains unpassed in the fixed denominator"}
    summary_file = top_evidence.write("summary.json", encoded(summary) + b"\n", "benchmark_summary")
    top_evidence.write("summary.sha256", (summary_file["sha256"] + "\n").encode(), "summary_integrity")
    print(json.dumps({"summary": str(out / "summary.json"), "sha256": summary_file["sha256"],
                      "native_destination_enabled": live, "native_source_evidence": summary["native_source_evidence"],
                      "systems": [{k: v for k, v in s.items() if k != "files"} for s in summaries]}, indent=2))
    return 1 if implementation_changed or any(s["phase_error"] for s in summaries) else 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, KeyError) as error:
        secret = os.environ.get("GRIST_API_KEY")
        message = str(error)
        if secret:
            message = message.replace(secret, "[REDACTED_RUNTIME_CREDENTIAL]")
        print(json.dumps({"status": "benchmark_setup_failed", "error": message}), file=sys.stderr)
        raise SystemExit(2)
