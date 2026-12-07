"""Submit malformed inventories to the checker's production ID validator.

The example driver validates coverage only. It does not deserialize a saved
EvaluatedCandidate, contact a service, or turn a submitted status into a verdict.
"""

from __future__ import annotations

import copy
import json
import os
from pathlib import Path
import subprocess
import time

from support import ROOT, encoded, file_sha, read_ref, sha


REASONS = {
    "duplicate_obligation": "duplicate obligation IDs",
    "omitted_finding": "missing finding for obligation:",
    "unknown_finding": "unknown finding obligation:",
    "duplicate_finding": "duplicate finding obligation:",
}


def submissions(contract, finding_ids):
    """Keep one valid positive control next to every exact invalid submission."""
    ids = [item["id"] for item in contract["obligations"]]
    if len(set(ids)) != len(ids) or set(ids) != set(finding_ids) or len(ids) != len(finding_ids):
        raise ValueError("baseline report must have exact unique obligation coverage")
    required = next((item["id"] for item in contract["obligations"] if item["required"]), None)
    if required is None:
        raise ValueError("inventory control needs a required obligation")
    base = {"contract": contract, "finding_ids": finding_ids}
    controls = {"valid": copy.deepcopy(base)}
    controls["duplicate_obligation"] = copy.deepcopy(base)
    controls["duplicate_obligation"]["contract"]["obligations"].append(
        copy.deepcopy(contract["obligations"][0]))
    controls["omitted_finding"] = copy.deepcopy(base)
    controls["omitted_finding"]["finding_ids"].remove(required)
    unknown = "benchmark:unrecognized-finding"
    if unknown in ids:
        raise ValueError("unknown control ID collides with the frozen inventory")
    controls["unknown_finding"] = copy.deepcopy(base)
    controls["unknown_finding"]["finding_ids"].append(unknown)
    controls["duplicate_finding"] = copy.deepcopy(base)
    controls["duplicate_finding"]["finding_ids"].append(finding_ids[0])
    return controls


def rejected(result, variant):
    return (result["code"] == 1 and result["parsed"] is None
            and result["stderr"].startswith("inventory rejected: " + REASONS[variant]))


def collect(run):
    directory = run.root / "inventory-controls/V02"
    directory.mkdir(parents=True, mode=0o700)
    selected = Path(getattr(run, "inventory_validator", None) or os.environ.get("UNCEDE_INVENTORY_VALIDATOR",
                    str(run.cli.parent / "examples/validate_inventory"))).resolve()
    if not selected.is_file():
        raise FileNotFoundError("build the checker validate_inventory example and select UNCEDE_INVENTORY_VALIDATOR")
    helper = selected.read_bytes()
    executable = run.evidence.write(directory.relative_to(run.root) / "driver/validate_inventory",
                                    helper, "checker_inventory_validator")
    validator = run.root / executable["path"]
    validator.chmod(0o500)
    expected_digest = sha(helper)
    contract = read_ref(run.run_directory, "contract")
    findings = run.report.get("result", {}).get("findings", [])
    controls = submissions(contract, [item["obligation"] for item in findings])
    receipts = [executable, run.evidence.put("V02-validator-boundary", {
        "executable": str(validator), "executable_sha256": expected_digest,
        "source_sha256": {str(path.relative_to(ROOT)): file_sha(path) for path in [
            ROOT / "crates/check/src/lib.rs", ROOT / "crates/check/examples/validate_inventory.rs",
            ROOT / "Cargo.lock"]},
        "scope": "Production validate_finding_inventory, also called by evaluate before verdict construction. Coverage validation only; no saved verdict admission.",
        "source_native_access": False, "destination_access": False,
    }, "candidate_report")]
    results = {}
    for variant, submission in controls.items():
        path = directory / (variant + ".json")
        receipt = run.evidence.write(path.relative_to(run.root), encoded(submission) + b"\n",
                                     "submitted_contracts")
        receipts.append(receipt)
        command = [str(validator), str(path)]
        began = time.perf_counter_ns()
        process = subprocess.run(command, cwd=ROOT,
            env={"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "LANG": "C.UTF-8"},
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            timeout=30, check=False)
        run.command_count += 1
        if len(process.stdout) > 1024 * 1024 or len(process.stderr) > 1024 * 1024:
            raise ValueError("inventory driver exceeded output bound")
        out, err = process.stdout.decode(), process.stderr.decode()
        try:
            parsed = json.loads(out)
        except ValueError:
            parsed = None
        result = {"code": process.returncode, "parsed": parsed, "stderr": err}
        results[variant] = result
        elapsed = time.perf_counter_ns() - began
        run.timing.append({"phase": "V02-" + variant, "elapsed_ns": elapsed, "returncode": process.returncode})
        receipts.append(run.evidence.put("V02-driver-" + variant, {
            "command": command, "submission": receipt, "returncode": process.returncode,
            "stdout": out, "stderr": err, "parsed": parsed, "elapsed_ns": elapsed,
            "credential_environment_names": [],
        }, "candidate_report"))
        if file_sha(validator) != expected_digest:
            raise ValueError("pinned inventory validator changed during execution")
    valid = results["valid"]
    if valid != {"code": 0, "parsed": {"inventory": "valid", "preservation": "not evaluated"}, "stderr": ""}:
        raise ValueError("production inventory validator did not accept the positive control")
    return {"validation": {variant: "rejected" if rejected(results[variant], variant)
                            else "unestablished" for variant in REASONS}}, receipts


def execute(run, _fixture=None):
    if run.name != "uncede" or run.report is None:
        return
    began, start = time.perf_counter_ns(), len(run.evidence.entries)
    try:
        observations, receipts = collect(run)
        run.set_case("V02", observations, receipts, time.perf_counter_ns() - began)
    except FileNotFoundError as error:
        run.rows["V02"]["reason"] = run.evidence.safe(str(error))
    except Exception as error:
        message = run.evidence.safe(str(error))
        receipt = run.evidence.put("V02-validator-error", {"error": message}, "runner_error")
        run.rows["V02"] = {"id": "V02", "status": "failed", "observations": {},
            "evidence": run.evidence.entries[start:] or [receipt],
            "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}
