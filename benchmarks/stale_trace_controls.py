"""Reject a real disposable probe grant after an external native copy edit.

The driver constructs both evaluations in process. Saved verdicts and cached
destination traces are retained evidence, never submitted product inputs.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import time

from native_trace_controls import NativeInputs, bounded_bytes, cell, probe_receipt
from native_campaign import Campaign, StaleEvaluation
from operational_controls import require
from support import file_sha, read_object, sha


STALE_REASON = "disposable probe initial state is not the admitted candidate state"


def finding(report, obligation):
    matches = [item for item in report["findings"] if item["obligation"] == obligation]
    require(len(matches) == 1, "stale control finding inventory is ambiguous")
    return matches[0]


def admit_execution(directory, result, inputs, candidate, probe):
    """Validate retained driver bindings before crediting the frozen M08 case."""
    obligation = inputs.controls["formula_obligation"]
    source_key, source = inputs.traces[obligation]
    require(result.get("formula_obligation") == obligation, "stale driver formula scope differs")
    candidate_key = json.loads(bounded_bytes(directory / "candidate.ref", 16384))["digest"]
    positive = read_object(directory, result["positive_evaluation"])
    stale = read_object(directory, result["stale_evaluation"])
    require(stale == result["stale"], "stale report differs from its actual CAS object")
    required = {item["id"] for item in inputs.contract["obligations"] if item["required"]}
    inventory = {item["id"] for item in inputs.contract["obligations"]}
    for report in (positive, stale):
        ids = [item["obligation"] for item in report["findings"]]
        require(len(ids) == len(set(ids)) and set(ids) == inventory,
                "stale control report has incomplete finding coverage")
        require(report.get("source_origin") == "native" and report.get("capture") == inputs.capture
                and report.get("contract") == inputs.contract_key and report.get("candidate") == candidate_key
                and report.get("destination") == candidate["destination"],
                "stale control report source or candidate binding differs")
    require(positive.get("verdict") == "checked"
            and all(finding(positive, item)["status"] == "matched" for item in required),
            "stale control lacks a healthy native positive evaluation")
    healthy = finding(positive, obligation)
    require(healthy == result["positive_formula_finding"], "positive formula finding differs")
    positive_key, native = probe_receipt(directory, healthy, source_key, source["steps"])
    require(positive_key == result["positive_destination_probe"]
            and native.get("candidate") == candidate["destination"]
            and native.get("disposable_document") == probe,
            "positive native trace was executed against another document")
    rejected = finding(stale, obligation)
    require(rejected["status"] == "unresolved" and STALE_REASON in rejected["detail"]
            and positive_key not in rejected["evidence"],
            "stale grant reused a positive result or failed for a different reason")
    binding = read_object(directory, result["state_binding"])
    require(binding.get("kind") == "stale_probe_state_binding" and binding.get("candidate") == candidate_key
            and binding.get("disposable_document") == probe and binding.get("formula_obligation") == obligation
            and binding.get("source_trace") == source_key
            and binding.get("positive_evaluation") == result["positive_evaluation"]
            and binding.get("positive_destination_probe") == positive_key
            and binding.get("restoration_verified") is True and result.get("restoration_verified") is True,
            "stale native state binding differs from the executed positive control")
    before, mutated = binding["before"], binding["mutated"]
    require(before["tables"] != mutated["tables"] and before["head"] != mutated["head"]
            and binding["after_stale"] == mutated and binding["restored"]["tables"] == before["tables"],
            "stale native edit, zero-write rejection or data restoration is unestablished")
    operand = inputs.controls["operand"]
    table, row, column = cell(candidate, operand["record"], operand["property"])
    def value(snapshot):
        rows = snapshot["tables"][table]["records"]["records"]
        matches = [item["fields"] for item in rows if item["id"] == row]
        require(len(matches) == 1 and column in matches[0], "stale native operand is unobserved")
        return matches[0][column]
    original, changed = value(before), value(mutated)
    require(type(changed) is int and changed == 7 and original != changed,
            "stale control did not execute the declared native Estimate=7 edit")
    requests = [read_object(directory, key) for key in binding["native_requests"]]
    prefix = "/api/docs/" + probe + "/"
    require(requests and all(item.get("kind") == "stale_probe_native_request"
            and item.get("path", "").startswith(prefix) and item.get("method") in {"GET", "PATCH"}
            and type(item.get("status")) is int and 200 <= item["status"] < 300 for item in requests),
            "stale control request receipt escaped the owned copy or was unsuccessful")
    patches = [item for item in requests if item["method"] == "PATCH"]
    expected_path = prefix + "tables/" + table + "/records"
    require(len(patches) == 2 and all(item["path"] == expected_path for item in patches)
            and [item["request"] for item in patches] == [
                {"records": [{"id": row, "fields": {column: changed}}]},
                {"records": [{"id": row, "fields": {column: original}}]}],
            "stale native mutation and restoration requests differ")
    for item in requests:
        read_object(directory, item["body"])
    return {"findings": {"formula_edits": rejected["status"]}}, positive, stale, binding



def collect(run):
    inputs = NativeInputs(run.native_source_run)
    driver = Path(getattr(run, "stale_probe_driver", None) or os.environ.get("UNCEDE_STALE_PROBE_DRIVER",
                  str(run.cli.parent / "examples/stale_probe"))).resolve()
    if not driver.is_file():
        raise FileNotFoundError("build the checker stale_probe example and select UNCEDE_STALE_PROBE_DRIVER")
    driver_bytes = bounded_bytes(driver)
    binary_receipt = run.evidence.write("stale-trace-controls/driver/stale_probe", driver_bytes, "checker_control_binary")
    binary = run.root / binary_receipt["path"]
    binary.chmod(0o500)
    source = inputs.retain(run.evidence, "stale-trace-controls/source-input/objects", "stale-native-source-input")
    pair = Campaign(run, inputs, run.client, endpoint=run.grist_url,
                    relative="stale-trace-controls", label="stale").prepare()
    directory, candidate, before = pair.original.directory, pair.original.candidate, pair.original.before
    probe = pair.probe.document
    outcome = pair.evaluate(StaleEvaluation(binary, sha(driver_bytes), inputs.controls["formula_obligation"]))
    result = outcome.details["driver"]
    require(file_sha(binary) == sha(driver_bytes), "pinned stale driver changed during execution")
    observations, positive, stale, binding = admit_execution(directory, result, inputs, candidate, probe)
    after, restored = run.client.snapshot(candidate["destination"]["document_id"]), run.client.snapshot(probe)
    require(before == after and restored["tables"] == before["tables"],
            "stale control original changed or disposable copy was not restored")
    objects = [item for item in outcome.receipts if item["kind"] == "native_destination_cas_object"]
    proof = run.evidence.put("stale-native-state-bindings", {"candidate": candidate,
        "source_trace": inputs.traces[inputs.controls["formula_obligation"]][0],
        "positive_evaluation": positive, "stale_evaluation": stale, "binding": binding,
        "before": before, "after": after, "restored_probe": restored, "objects": objects,
        "positive_probe": result["positive_destination_probe"], "state_binding": result["state_binding"],
        "scope": "Actual native source/destination sequence matched before the external copy edit. An actual in-process stale grant was rejected. Saved reports are not submitted. Restored contents are not a fresh positive evaluation."}, "state_bindings")
    return observations, [source, binary_receipt, proof, *outcome.receipts]


def execute(run, _fixture=None):
    if run.name != "uncede" or not getattr(run, "native_source_run", None):
        return
    began, start = time.perf_counter_ns(), len(run.evidence.entries)
    try:
        observations, receipts = collect(run)
        run.set_case("M08", observations, receipts, time.perf_counter_ns() - began)
    except FileNotFoundError as error:
        run.rows["M08"]["reason"] = run.evidence.safe(str(error))
    except Exception as error:
        message = run.evidence.safe(str(error))
        receipt = run.evidence.put("stale-native-error", {"error": message}, "runner_error")
        run.rows["M08"] = {"id": "M08", "status": "failed", "observations": {},
            "evidence": run.evidence.entries[start:] or [receipt],
            "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}
