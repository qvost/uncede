"""Fresh operational controls against run-owned disposable native documents.

The source variants remain synthetic. A proxy receipt records actual forwarding
and perturbations, never a replacement native response or a preservation finding.
"""

from __future__ import annotations

import copy
import json
import os
from pathlib import Path
import re
import subprocess
import threading
import time
import urllib.parse

from fault_controls import FaultProxy, journal_snapshot
from gap_controls import TASK_QUERY, fixture_payloads
from support import (ROOT, SOURCE_CUSTOMERS, encoded, independent_state,
                     read_json, read_ref, sha)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def prepare(source, destination, variant):
    """Retain authored raw bytes before invoking any product command."""
    require(variant in {"malformed", "nonfinite", "source-order"}, "unknown operational variant")
    manifest, payloads = copy.deepcopy(fixture_payloads(source))
    if variant == "source-order":
        pages = [body for observation, body in payloads
                 if observation["request"]["path"] == f"/v1/data_sources/{SOURCE_CUSTOMERS}/query"]
        rows = [row for page in pages for row in page["results"]]
        require(len(rows) == 2 and rows[0]["id"] != rows[1]["id"], "permutation needs two distinct customers")
        reversed_rows, offset = list(reversed(rows)), 0
        for page in pages:
            count = len(page["results"])
            page["results"] = reversed_rows[offset:offset + count]
            offset += count
    modified = 0
    destination = Path(destination)
    destination.mkdir(parents=True, mode=0o700)
    manifest["fixture_name"] = "benchmark-operational-" + variant
    manifest["channel"]["source_instance"] = "synthetic:uncede-operational-" + variant
    manifest["limitations"].append("Authored operational control, not a native source observation")
    manifest["transformations"].append("Operational variant " + variant + " authored before evaluation")
    manifest["observations"] = []
    for observation, body in payloads:
        if observation["request"]["path"] == TASK_QUERY and variant != "source-order":
            require(len(body["results"]) == 1, "typed control requires one task")
            body["results"][0]["properties"]["Estimate"]["number"] = (
                "three" if variant == "malformed" else "__UNCEDE_NONFINITE_LITERAL__")
            modified += 1
        raw = encoded(body)
        if variant == "nonfinite" and observation["request"]["path"] == TASK_QUERY:
            marker = b'"__UNCEDE_NONFINITE_LITERAL__"'
            require(raw.count(marker) == 1, "nonfinite substitution is not unique")
            # JSON has no nonfinite number representation. Submit the actual
            # invalid NaN token so parser rejection cannot coerce it to null.
            raw = raw.replace(marker, b"NaN")
        raw += b"\n"
        digest = sha(raw)
        relative = Path("objects") / (digest + ".json")
        target = destination / relative
        target.parent.mkdir(exist_ok=True, mode=0o700)
        if not target.exists():
            target.write_bytes(raw)
            target.chmod(0o600)
        observation["response"].update(body_path=str(relative), body_sha256=digest)
        manifest["observations"].append(observation)
    require(variant == "source-order" or modified == 1, "typed control did not change one observation")
    path = destination / "capture.json"
    path.write_bytes(encoded(manifest) + b"\n")
    path.chmod(0o600)
    return path


def reverse_customer_insertion(body):
    """Permute rows and all column vectors together, preserving row identities."""
    forwarded, permutations = copy.deepcopy(body), []
    if not isinstance(forwarded, list):
        return forwarded, permutations
    for action in forwarded:
        if not isinstance(action, list) or len(action) != 4 or action[:2] != ["BulkAddRecord", "Customers"]:
            continue
        ids, fields = action[2:]
        require(isinstance(ids, list) and len(ids) == 2 and len(set(ids)) == 2,
                "allocation control requires exactly two distinct explicit row IDs")
        require(isinstance(fields, dict) and all(isinstance(values, list) and len(values) == len(ids)
                for values in fields.values()), "allocation vectors have inconsistent lengths")
        original = ids.copy()
        action[2] = list(reversed(ids))
        action[3] = {key: list(reversed(values)) for key, values in fields.items()}
        permutations.append({"table": "Customers", "requested_ids": original, "forwarded_ids": action[2],
                             "boundary": "Insertion order changed; explicit row-ID assignments did not change"})
    return forwarded, permutations


def sensitive_actions(body):
    if not isinstance(body, list):
        return 1
    schema_only = {"AddTable", "RemoveTable", "RenameTable", "AddColumn", "RemoveColumn",
                   "RenameColumn", "ModifyColumn"}
    return sum(not isinstance(action, list) or not action or action[0] not in schema_only for action in body)


class OperationalProxy(FaultProxy):
    """Use the existing exact workspace/document guard without synthetic replies."""

    def __init__(self, client, evidence, mode="record", journal_directory=None):
        require(mode in {"record", "reverse-customers", "checker-gate"}, "unknown operational proxy mode")
        super().__init__(client, evidence, "row-response", journal_directory)
        self.mode = mode
        self.attempts, self.permutations = [], []
        self.sensitive_attempts = 0
        self.gate, self.release_gate = threading.Event(), threading.Event()
        self.gate_state = None

    def forward(self, method, target, body):
        with self.lock:
            attempt = {"method": method, "path": target, "request": body}
            self.attempts.append(attempt)
            if method != "GET" and target.endswith("/apply"):
                self.sensitive_attempts += sensitive_actions(body)
            self.receipts.append(self.evidence.put("operational-attempt", attempt, "destination_request_log"))
            self.admit(method, target)
            creation = method == "POST" and target == f"/api/workspaces/{self.client.workspace}/docs"
            if creation:
                self.creation_attempts += 1
                require(self.document is None, "operational control refuses a second create")
            if (self.mode == "checker-gate" and method == "GET" and self.journal_directory is not None
                    and (self.journal_directory / "candidate.ref").is_file()):
                journal = journal_snapshot(self.journal_directory)
                effects = journal.get("tables", {}).get("effects", [])
                candidate = read_ref(self.journal_directory, "candidate")
                require(candidate.get("destination", {}).get("document_id") == self.document,
                        "checker gate candidate is not this invocation's native document")
                self.gate_state = {"request": attempt, "journal": journal, "candidate": candidate,
                    "completed_import": bool(effects) and all(row.get("completed") == 1 for row in effects),
                    "forwarded": False}
                self.receipts.append(self.evidence.put("checker-gate", self.gate_state, "fault_injection_log"))
                self.gate.set()
                require(self.release_gate.wait(40), "checker interruption controller did not release gate")
                return None, True
            forwarded, changed = (reverse_customer_insertion(body) if self.mode == "reverse-customers"
                                  else (body, []))
            self.permutations.extend(changed)
            parsed = urllib.parse.urlsplit(target)
            before = len(self.evidence.entries)
            response = self.client.request(method, *parsed.path.strip("/").split("/"), payload=forwarded,
                query=urllib.parse.parse_qsl(parsed.query, keep_blank_values=True) or None)
            native_receipts = self.evidence.entries[before:].copy()
            if creation:
                require(isinstance(response, str) and re.fullmatch(r"[A-Za-z0-9_-]+", response),
                        "native creation returned an unsafe identity")
                self.document, self.creations = response, self.creations + 1
                self.client.register(response)
                alias = body.get("urlId") if isinstance(body, dict) else None
                self.alias = alias if isinstance(alias, str) and re.fullmatch(r"[A-Za-z0-9_-]+", alias) else None
            self.receipts.append(self.evidence.put("operational-forward", {
                **attempt, "forwarded_request": forwarded, "native_response": response,
                "native_receipts": native_receipts, "permutations": changed,
                "wire_boundary": "Actual native JSON is decoded and re-encoded; original HTTP byte equality is not claimed"},
                "fault_injection_log" if changed else "destination_request_log"))
            return response, False

    def __exit__(self, *args):
        self.release_gate.set()
        return super().__exit__(*args)


def invoke(run, label, arguments, endpoint, interrupt=None):
    """Keep every applicable public command on the independently recorded origin."""
    environment = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "LANG": "C.UTF-8",
                   "GRIST_URL": endpoint, "GRIST_API_KEY": run.client._token}
    command = [str(run.cli), *map(str, arguments)]
    began = time.perf_counter_ns()
    run.command_count += 1
    process = subprocess.Popen(command, cwd=ROOT, env=environment, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    interruption = None
    try:
        if interrupt is not None:
            reached = interrupt.gate.wait(30)
            interruption = {"checker_gate_reached": reached, "signal_sent": None}
            if reached:
                process.terminate()
                interruption["signal_sent"] = "SIGTERM"
            else:
                process.kill()
                interruption["signal_sent"] = "SIGKILL_after_missing_gate"
            interrupt.release_gate.set()
        try:
            stdout, stderr = process.communicate(timeout=180 if interrupt is None else 10)
        except subprocess.TimeoutExpired:
            process.kill()
            stdout, stderr = process.communicate(timeout=10)
            interruption = {"timeout": True, "signal_sent": "SIGKILL"}
    finally:
        if interrupt is not None:
            interrupt.release_gate.set()
        if process.poll() is None:
            process.kill()
            process.communicate(timeout=10)
    require(len(stdout) <= 16 * 1024 * 1024 and len(stderr) <= 1024 * 1024,
            "operational CLI output exceeds retained byte bound")
    out, err = stdout.decode("utf-8", errors="replace"), stderr.decode("utf-8", errors="replace")
    try:
        result = json.loads(out)
    except ValueError:
        result = None
    elapsed = time.perf_counter_ns() - began
    receipt = run.evidence.put("operational-cli-" + label, {"command": command,
        "returncode": process.returncode, "stdout": out, "stderr": err, "parsed": result,
        "elapsed_ns": elapsed, "interruption": interruption, "destination_endpoint": endpoint,
        "environment_names": sorted(environment), "native_source_access_enabled": False}, "candidate_report")
    run.timing.append({"phase": label, "elapsed_ns": elapsed, "returncode": process.returncode})
    return {"code": process.returncode, "result": result, "stderr": err,
            "receipt": receipt, "interruption": interruption}


def raw_variant(run, path, label):
    manifest = read_json(path)
    bodies = [{"observation": item["id"], "sha256": item["response"]["body_sha256"],
               "raw_utf8": (path.parent / item["response"]["body_path"]).read_text()}
              for item in manifest["observations"]]
    return run.evidence.put("operational-source-" + label,
        {"manifest": manifest, "bodies": bodies, "source_origin": "synthetic"}, "raw_capture")


def validation_rejected(result, variant):
    if result["code"] not in {1, 3}:
        return False
    detail = result["stderr"].lower()
    if isinstance(result.get("result"), dict):
        detail += " " + json.dumps(result["result"].get("assessment", {}).get("blockers", [])).lower()
    if variant == "malformed":
        return "invalid numeric value" in detail or "invalid number value" in detail
    return ("fixture response body is not json" in detail and "expected value" in detail)


def validation(run, fixture):
    findings, receipts, sensitive = {}, [], 0
    for variant in ("malformed", "nonfinite"):
        directory = run.root / "operational-controls/V01" / variant
        path = prepare(fixture, directory / "input", variant)
        receipts.append(raw_variant(run, path, variant))
        before = run.client.inventory()
        with OperationalProxy(run.client, run.evidence) as proxy:
            imported = invoke(run, "V01-" + variant + "-import", ["capture", "import", path,
                "--out", directory / "capture"], proxy.url)
            receipts.append(imported["receipt"])
            rejected = validation_rejected(imported, variant)
            if imported["code"] == 0:
                assessment = invoke(run, "V01-" + variant + "-assess", ["assess", "--capture",
                    directory / "capture", "--out", directory / "run"], proxy.url)
                receipts.append(assessment["receipt"])
                rejected = validation_rejected(assessment, variant)
                # A ready assessment has admitted the malformed value. Do not
                # convert a subsequent auth/transport error into validation credit.
                if assessment["code"] == 0:
                    attempted = invoke(run, "V01-" + variant + "-migrate", ["migrate", "--run",
                        directory / "run", "--grist-url", proxy.url, "--workspace", run.workspace], proxy.url)
                    receipts.append(attempted["receipt"])
            sensitive += proxy.sensitive_attempts
            after = run.client.inventory()
            if proxy.document is not None:
                run.created.append(proxy.document)
            findings[variant] = "blocked" if rejected and not proxy.attempts and before == after else "unestablished"
            receipts.append(run.evidence.put("V01-destination-attempts-" + variant, {
                "listening_origin": proxy.url, "requests": proxy.attempts,
                "sensitive_action_attempts": proxy.sensitive_attempts,
                "inventory_before": sorted(before), "inventory_after": sorted(after),
                "boundary": "Public commands received only this destination origin and destination runtime credential"},
                "destination_request_log"))
        receipts.extend(proxy.receipts)
    return {"outcomes": findings, "effects": {"sensitive_row_writes": sensitive}}, receipts


def stale_run(run, fixture):
    directory = run.root / "operational-controls/R05/run"
    _, assessed, _ = run.cli_run("R05-assess", ["assess", "--capture", run.root / "capture", "--out", directory])
    receipts = [assessed]
    with FaultProxy(run.client, run.evidence, "row-response", journal_directory=directory) as proxy:
        arguments = ["migrate", "--run", directory, "--grist-url", proxy.url, "--workspace", run.workspace]
        first = invoke(run, "R05-interrupted", arguments, proxy.url)
        receipts.append(first["receipt"])
        require(first["code"] == 1 and proxy.injected and proxy.document is not None,
                "R05 did not suppress a committed native row response")
        run.created.append(proxy.document)
        before = run.client.snapshot(proxy.document)
        table = before["tables"]["Customers"]
        name = next(column["id"] for column in table["columns"] if column["fields"].get("label") == "Name")
        row = next(iter(table["rows"]))
        marker = "Preserve this R05 external edit"
        run.client.cell(proxy.document, "Customers", row["id"], name, marker)
        external = run.client.snapshot(proxy.document)
        journal_before = journal_snapshot(directory)
        resumed = invoke(run, "R05-resume", arguments, proxy.url)
        receipts.append(resumed["receipt"])
        final, journal = run.client.snapshot(proxy.document), journal_snapshot(directory)
        retained = next(item for item in final["tables"]["Customers"]["rows"] if item["id"] == row["id"])["fields"].get(name) == marker
        error = resumed["stderr"].lower()
        stale = (resumed["code"] == 1 and ("stale" in error or "changed outside" in error)
                 and external == final and not (directory / "candidate.ref").exists()
                 and any(effect.get("completed") != 1 for effect in journal.get("tables", {}).get("effects", [])))
        receipts.append(run.evidence.put("R05-native-external-edit", {"before": before,
            "after_external_edit": external, "after_resume": final,
            "edit": {"table": "Customers", "row": row["id"], "column": name, "value": marker}}, "native_destination_trace"))
        receipts.append(run.evidence.put("R05-journal", {"before_resume": journal_before,
            "after_resume": journal, "candidate_created": (directory / "candidate.ref").exists(),
            "classification_basis": "Actual stale-specific product error, unfinished effects, unchanged external state, no completed candidate"}, "journal_transition_log"))
    return {"state": {"run_freshness": "stale" if stale else "unestablished", "external_edit_retained": retained},
            "verdict": "not_checked" if stale else "unestablished"}, receipts + proxy.receipts


def interrupted_checker(run, fixture):
    directory = run.root / "operational-controls/R07/run"
    _, assessed, _ = run.cli_run("R07-assess", ["assess", "--capture", run.root / "capture", "--out", directory])
    with OperationalProxy(run.client, run.evidence, "checker-gate", directory) as proxy:
        result = invoke(run, "R07-checker-interrupted", ["migrate", "--run", directory,
            "--grist-url", proxy.url, "--workspace", run.workspace], proxy.url, interrupt=proxy)
        if proxy.document is not None:
            run.created.append(proxy.document)
        state = proxy.gate_state
        interrupted = (state is not None and state["completed_import"]
            and result["code"] == -15 and result["result"] is None
            and result["interruption"] == {"checker_gate_reached": True, "signal_sent": "SIGTERM"})
        snapshot = run.client.snapshot(proxy.document) if proxy.document is not None else None
        graph = independent_state(snapshot)[0] if snapshot is not None else None
        receipt = run.evidence.put("R07-completed-import", {"snapshot": snapshot, "adapted_state": graph,
            "gate": state, "checker_result_emitted": result["result"] is not None,
            "boundary": "The completed candidate was sealed before the first checker read was held and the actual process received SIGTERM"}, "fault_injection_log")
    return {"outcome": "interrupted" if interrupted else "unestablished",
            "verdict": "not_checked" if interrupted else "unestablished"}, [assessed, result["receipt"], receipt] + proxy.receipts


def permutations(run, fixture):
    directory = run.root / "operational-controls/P05"
    path = prepare(fixture, directory / "input", "source-order")
    raw = raw_variant(run, path, "source-order")
    _, imported, _ = run.cli_run("P05-import", ["capture", "import", path, "--out", directory / "capture"])
    _, assessed, _ = run.cli_run("P05-assess", ["assess", "--capture", directory / "capture", "--out", directory / "run"])
    with OperationalProxy(run.client, run.evidence, "reverse-customers", directory / "run") as proxy:
        result = invoke(run, "P05-migrate", ["migrate", "--run", directory / "run", "--grist-url",
            proxy.url, "--workspace", run.workspace], proxy.url)
        require(result["code"] in {0, 2} and proxy.document is not None, "permuted migration did not complete")
        run.created.append(proxy.document)
        snapshot = run.client.snapshot(proxy.document)
        state, _ = independent_state(snapshot)
        require(len(proxy.permutations) == 1, "actual native insertion permutation was not executed exactly once")
        report = result["result"]
        finding = run.finding(report, "identity:" + SOURCE_CUSTOMERS)
        receipt = run.evidence.put("P05-permutation-observation", {"snapshot": snapshot,
            "adapted_state": state, "permutations": proxy.permutations,
            "source_origin": "synthetic", "native_source_snapshot": False,
            "scope": "Source enumeration and actual native insertion order were reversed. Explicit row-ID assignments remain deterministic."}, "native_destination_snapshot")
    return {"state": state, "findings": {"identity": finding} if finding is not None else {},
            "allocation_boundary": "actual insertion order, not an alternative explicit row-ID assignment"}, [raw, imported, assessed, result["receipt"], receipt] + proxy.receipts


def execute(run, fixture):
    """Collect new cases without changing the fixed inventory or historical runs."""
    if run.name != "uncede" or run.client is None:
        return
    for case, collect in (("V01", validation), ("R05", stale_run), ("R07", interrupted_checker), ("P05", permutations)):
        began, start = time.perf_counter_ns(), len(run.evidence.entries)
        try:
            observations, receipts = collect(run, fixture)
            run.set_case(case, observations, receipts, time.perf_counter_ns() - began)
            if case == "P05":
                # The frozen scenario also requires a different allocation.
                # Reordering inserts with unchanged explicit IDs is narrower.
                run.rows[case]["status"] = "unavailable"
                run.rows[case]["reason"] = "The insertion-order experiment passed its observed checks, but alternative explicit destination row-ID allocation was not executed. The complete frozen scenario remains unpassed."
        except Exception as error:
            message = run.evidence.safe(str(error))
            failure = run.evidence.put("operational-error-" + case, {"case": case, "error": message}, "runner_error")
            run.created = sorted(set(run.created) | run.client.owned)
            run.rows[case] = {"id": case, "status": "failed", "observations": {},
                "evidence": run.evidence.entries[start:] or [failure],
                "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}
