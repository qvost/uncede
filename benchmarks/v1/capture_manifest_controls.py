#!/usr/bin/env python3
"""Run synthetic capture controls through a pinned local Uncede CLI."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import time
import traceback

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
from inputs import SourceInputs, encode_capture_manifest, read_reference
from protocol import PROFILE, manifest, require, write_once
from support import ROOT, encoded, file_sha, sha
from variants import make_variant


CASES = {
    "G01": "incomplete_pagination",
    "G02": "linked_visibility",
    "G03": "request_incomplete",
    "G04": "unobserved_property",
}
EXPECTED_BLOCKERS = {
    "G01": ("enumeration is incomplete at",),
    "G02": ("schema is unavailable", "selected source has no successful row observations"),
    "G03": ("source enumeration is incomplete", "unrecognized native completion status"),
    "G04": ("property value is unobserved",),
}
HISTORICAL_FAILURES = {
    ".uncede-work/completion-12/coordinator-native-failure-01.json":
        "9bfb2c73bdf138d7da07b22065fd30697aa958b454ac52c3398ac368029151b6",
    ".uncede-work/completion-12/v1-final-03/manual-native/evidence/00002-G01-variant-assess.json":
        "dc94223b0a2bb2c5523cec0275e704099d7b38b1412b286fb3871360d527e3b0",
    ".uncede-work/completion-12/v1-native-processes-03/manual-native-finished.json":
        "6e81d8f55de83e04ecb15af2a73af978a04e193f2c702b83f274aaf167468854",
}


class LocalRun:
    """Retain bounded local CLI receipts with no source or destination credentials."""

    def __init__(self, root: Path, cli: Path, cli_sha256: str):
        self.root = root
        self.cli = cli
        self.cli_sha256 = cli_sha256
        self.grist_url = "http://127.0.0.1:4090"
        self.commands = {}

    def invoke(self, label, arguments, _endpoint):
        require(re.fullmatch(r"[A-Za-z0-9-]+", label) is not None,
                "local control command label is unsafe")
        require(file_sha(self.cli) == self.cli_sha256, "pinned CLI changed before local control")
        command_dir = self.root / "commands"
        command_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
        started_path = command_dir / (label + "-started.json")
        finished_path = command_dir / (label + ".json")
        stdout_path = command_dir / (label + ".stdout")
        stderr_path = command_dir / (label + ".stderr")
        argv = [str(self.cli), *map(str, arguments)]
        environment = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"}
        started = time.time_ns()
        write_once(started_path, {
            "argv": argv,
            "environment_names": sorted(environment),
            "source_api_access": False,
            "destination_api_access": False,
            "started_ns": started,
        })
        began = time.perf_counter_ns()
        timed_out = False
        try:
            process = subprocess.run(
                argv,
                cwd=ROOT,
                env=environment,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                timeout=300,
                check=False,
            )
            stdout, stderr, code = process.stdout, process.stderr, process.returncode
        except subprocess.TimeoutExpired as error:
            stdout = error.stdout or b""
            stderr = error.stderr or b""
            code = None
            timed_out = True
        elapsed_ns = time.perf_counter_ns() - began
        require(len(stdout) <= 16 * 1024 * 1024 and len(stderr) <= 1024 * 1024,
                "pinned CLI output exceeded its retained bound")
        stdout_path.write_bytes(stdout)
        stdout_path.chmod(0o600)
        stderr_path.write_bytes(stderr)
        stderr_path.chmod(0o600)
        try:
            parsed = json.loads(stdout)
        except (ValueError, UnicodeError):
            parsed = None
        receipt = {
            "argv": argv,
            "environment_names": sorted(environment),
            "executable_sha256": self.cli_sha256,
            "returncode": code,
            "stdout": {"path": str(stdout_path.relative_to(self.root)),
                       "bytes": len(stdout), "sha256": sha(stdout)},
            "stderr": {"path": str(stderr_path.relative_to(self.root)),
                       "bytes": len(stderr), "sha256": sha(stderr)},
            "parsed": parsed,
            "elapsed_ns": elapsed_ns,
            "timed_out": timed_out,
            "source_api_access": False,
            "destination_api_access": False,
        }
        write_once(finished_path, receipt)
        require(file_sha(self.cli) == self.cli_sha256, "pinned CLI changed during local control")
        require(not timed_out, "pinned CLI timed out; output retained")
        result = {"code": code, "result": parsed, "receipt": str(finished_path),
                  "stderr": stderr.decode(errors="replace")}
        self.commands[label] = result
        return result


def verify_target_contract(source, variant, case, assessment):
    expected = case["expectation"]
    require(expected == {"snapshot": "unresolved"},
            "synthetic control does not declare its expected unresolved finding")
    table_name, property_name = case["cell"].split(".")
    record = source.fixture["pages"][table_name]
    prop = source.tables[record["data_source"]][property_name]
    expected_id = f"snapshot:{record['data_source']}:{record['id']}:{prop['id']}"
    contract = variant.contract
    require(contract.get("capture") == variant.capture
            and contract.get("behavior_profile") == PROFILE,
            "assessed contract does not bind the synthetic capture and v1 profile")
    obligations = [item for item in contract["obligations"] if item.get("id") == expected_id]
    require(len(obligations) == 1, "assessed contract omitted or duplicated the expected obligation")
    obligation = obligations[0]
    query = {
        "type": "reference" if prop["type"] == "relation" else "field",
        "record": {"data_source": record["data_source"], "id": record["id"]},
        "property": prop["id"],
    }
    require(obligation.get("required") is True
            and obligation.get("evidence") == "captured_reads"
            and obligation.get("scenario") == {
                "type": "snapshot",
                "query": query,
            }, "assessed contract changed the expected source-property obligation")
    result = assessment["result"]
    report = result.get("assessment", {}) if isinstance(result, dict) else {}
    require(report.get("contract") == variant.contract_key
            and isinstance(report.get("ready"), bool)
            and isinstance(report.get("blockers"), list),
            "pinned assess report does not bind the generated contract")
    expected_code = 0 if report["ready"] else 3
    require(assessment["code"] == expected_code,
            "pinned assess exit status differs from its readiness result")
    require(report["ready"] is False and assessment["code"] == 3 and report["blockers"],
            "incomplete source control unexpectedly produced a migration-ready assessment")
    blocker_text = "\n".join(report["blockers"])
    require(all(fragment in blocker_text for fragment in EXPECTED_BLOCKERS[case["id"]]),
            "assess did not report the expected source-evidence blocker for this control")
    return {
        "expected_finding": {expected_id: expected["snapshot"]},
        "contract_obligation_id": expected_id,
        "contract_obligation_retained": True,
        "assessment_outcome": "blocked_for_incomplete_source",
        "assessment_exit_code": assessment["code"],
        "assessment_ready": report["ready"],
        "assessment_blockers": report["blockers"],
        "expected_blocker_fragments": list(EXPECTED_BLOCKERS[case["id"]]),
    }


def verify_open_capture(run, case, capture_dir, variant, assessment, parent_capture):
    opened = run.invoke(case["id"] + "-inspect", ["inspect", "--capture", capture_dir],
                        run.grist_url)
    require(opened["code"] == 0 and isinstance(opened["result"], dict),
            "pinned inspect did not open the generated synthetic capture")
    result = opened["result"]
    require(result.get("capture") == variant.capture and result.get("integrity") == "verified",
            "pinned inspect did not verify the generated capture root")
    manifest_value = result.get("manifest", {})
    require(manifest_value.get("origin") == "synthetic"
            and manifest_value.get("parent") == parent_capture,
            "pinned inspect reports a different synthetic capture lineage")
    require(assessment["code"] in {0, 3}, "pinned assess did not reach a defined contract result")
    return {"inspect_exit_code": opened["code"], "integrity": result["integrity"],
            "capture": result["capture"], "origin": manifest_value["origin"],
            "parent": manifest_value["parent"], "assessment_receipt": assessment["receipt"]}


def run_case(source, suite, case, output_root, cli, cli_sha256):
    case_root = output_root / "cases" / case["id"]
    case_root.mkdir(parents=True, exist_ok=False, mode=0o700)
    run = LocalRun(case_root, cli, cli_sha256)
    capture_dir = case_root / "input-variants" / case["id"]
    started = time.time_ns()
    record = {
        "case_id": case["id"],
        "operation": case["operation"],
        "declared_expectation": case["expectation"],
        "started_ns": started,
        "status": "failed",
    }
    try:
        require(case["operation"] == CASES[case["id"]], "control case operation differs from reviewed family")
        variant = make_variant(run, source, case)
        capture_ref = read_reference(capture_dir, "capture")
        require(capture_ref == variant.capture, "variant capture reference differs from its root")
        capture_bytes = (capture_dir / "objects" / variant.capture).read_bytes()
        require(sha(capture_bytes) == variant.capture, "synthetic capture object does not match its digest")
        require(encode_capture_manifest(variant.captured) == capture_bytes,
                "synthetic capture bytes differ from typed reserialization")
        require(variant.captured.get("parent") == source.capture
                and variant.captured.get("origin") == "synthetic",
                "synthetic capture does not retain its native parent")
        assess_result = run.commands.get(case["id"] + "-variant-assess")
        require(assess_result is not None, "make_variant did not invoke the pinned assess command")
        open_result = verify_open_capture(run, case, capture_dir, variant, assess_result, source.capture)
        contract_result = verify_target_contract(source, variant, case, assess_result)
        record.update({
            "status": "passed",
            "capture_sha256": variant.capture,
            "capture_bytes": len(capture_bytes),
            "source_parent_capture": source.capture,
            "assess": contract_result,
            "open_capture": open_result,
        })
    except Exception as error:
        record.update({"error_type": type(error).__name__, "error": str(error),
                       "traceback": traceback.format_exc()})
    record["finished_ns"] = time.time_ns()
    write_once(case_root / "result.json", record)
    return record


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--campaign", required=True)
    parser.add_argument("--freeze-sha256", required=True)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--cli-sha256", required=True)
    parser.add_argument("--out", type=Path, required=True)
    return parser.parse_args()


def main():
    args = parse_args()
    output_root = args.out.resolve()
    expected_parent = (ROOT / ".uncede-work" / "completion-12").resolve()
    require(output_root.parent == expected_parent
            and re.fullmatch(r"capture-manifest-controls-[0-9]{2}", output_root.name)
            and not output_root.exists(),
            "focused controls require a fresh numbered output root")
    cli = args.cli.resolve()
    require(file_sha(cli) == args.cli_sha256, "provided CLI does not match its pinned digest")
    suite = manifest()
    selected = [case for case in suite["cases"] if case.get("id") in CASES]
    require({case["id"] for case in selected} == set(CASES)
            and all(case.get("channel") == "hybrid" for case in selected),
            "suite does not contain every frozen synthetic capture family")
    missing_trace = next((case for case in suite["cases"] if case.get("id") == "G05"), None)
    require(missing_trace is not None and missing_trace.get("operation") == "missing_trace"
            and missing_trace not in selected,
            "the non-capture missing-trace control changed or entered manifest synthesis")
    source = SourceInputs(args.source, suite, args.campaign, args.freeze_sha256)
    require(source.schema == "projects_people", "synthetic variant controls use another source schema")
    output_root.mkdir(parents=True, exist_ok=False, mode=0o700)
    started = time.time_ns()
    original_manifest = source.cas.read(source.capture)
    reencoded_manifest = encode_capture_manifest(source.captured)
    manifest_reencode = {
        "source_capture": source.capture,
        "source_bytes": len(original_manifest),
        "source_sha256": sha(original_manifest),
        "reencoded_bytes": len(reencoded_manifest),
        "reencoded_sha256": sha(reencoded_manifest),
        "matches_rust_typed_capture_bytes": original_manifest == reencoded_manifest,
    }
    write_once(output_root / "source-manifest-reencode.json", manifest_reencode)
    results = [run_case(source, suite, case, output_root, cli, args.cli_sha256) for case in selected]
    historical = []
    for path, expected_sha256 in HISTORICAL_FAILURES.items():
        artifact = ROOT / path
        require(file_sha(artifact) == expected_sha256, "historical G01 failure receipt changed")
        historical.append({"path": path, "sha256": expected_sha256,
                           "retained_as_historical_failure": True})
    passed = manifest_reencode["matches_rust_typed_capture_bytes"] \
        and len(results) == len(CASES) and all(item["status"] == "passed" for item in results)
    report = {
        "format_version": 1,
        "status": "passed" if passed else "failed",
        "campaign": args.campaign,
        "source": str(args.source.resolve()),
        "source_capture": source.capture,
        "source_freeze_sha256": args.freeze_sha256,
        "suite_sha256": file_sha(Path(__file__).with_name("suite-dev-v1.json")),
        "cli": str(cli),
        "cli_sha256": args.cli_sha256,
        "environment_names": ["LANG", "PATH"],
        "source_api_access": False,
        "destination_api_access": False,
        "historical_failure_receipts": historical,
        "source_manifest_reencode": manifest_reencode,
        "cases": results,
        "started_ns": started,
        "finished_ns": time.time_ns(),
    }
    write_once(output_root / "result.json", report)
    print(json.dumps(report, ensure_ascii=False, sort_keys=True, separators=(",", ":")))
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
