#!/usr/bin/env python3
"""Verify a retained benchmark bundle and recompute its unchanged public scorer."""

import argparse
import json
import re
import sys
from pathlib import Path

sys.dont_write_bytecode = True
from score import score, validate_suite
from support import file_sha, read_json


HERE = Path(__file__).resolve().parent


def verify_file(root, item):
    relative = Path(item["path"])
    target = (root / relative).resolve()
    if relative.is_absolute() or not target.is_relative_to(root) or not target.is_file():
        raise ValueError("evidence file is missing or leaves its root")
    if not re.fullmatch(r"[0-9a-f]{64}", item["sha256"]):
        raise ValueError("evidence digest is malformed")
    if file_sha(target) != item["sha256"]:
        raise ValueError(f"evidence integrity mismatch: {relative}")
    return target


def verify(root):
    root = Path(root).resolve()
    summary_path = root / "summary.json"
    expected = (root / "summary.sha256").read_text().strip()
    if file_sha(summary_path) != expected:
        raise ValueError("summary digest mismatch")
    summary = read_json(summary_path)
    if summary.get("implementation_changed_during_execution"):
        raise ValueError("benchmark source changed during execution")
    suite = read_json(HERE / "suite.json")
    cases = validate_suite(suite)
    if len(cases) != 39 or sum(len(c["assertions"]) for c in cases) != 92:
        raise ValueError("public development denominator changed")
    suite_hash = file_sha(HERE / "suite.json")
    if summary["suite_sha256"] != suite_hash or type(summary["native_source_evidence"]) is not bool:
        raise ValueError("suite or source disclosure is invalid")
    environment_path = verify_file(root, summary["environment"])
    environment = read_json(environment_path)
    for item in environment.get("implementation", []):
        verify_file(root, item)
    for name in ("inventory_validator", "stale_probe_driver"):
        if environment.get(name):
            verify_file(root, environment[name])
    if file_sha(root / "tool/uncede") != environment["binary_sha256"]:
        raise ValueError("executed CLI bytes no longer match the environment receipt")
    fixture = read_json(root / "input-fixture/capture.json")
    if file_sha(root / "input-fixture/capture.json") != environment["source_fixture_sha256"]:
        raise ValueError("source fixture manifest mismatch")
    if fixture["evidence_kind"] != "synthetic_api_fixture":
        raise ValueError("source fixture was relabeled")
    for observation in fixture["observations"]:
        response = observation["response"]
        verify_file(root / "input-fixture", {"path": response["body_path"],
                                             "sha256": response["body_sha256"]})
    results = []
    for system in summary["systems"]:
        name = system["system"]
        if name not in {"uncede", "manual-native", "csv-frozen"}:
            raise ValueError("unknown benchmark system")
        directory = (root / name).resolve()
        if not directory.is_relative_to(root):
            raise ValueError("system evidence leaves run root")
        index = read_json(directory / "integrity.json")
        for item in index["files"]:
            verify_file(directory, item)
        for item in system["files"]:
            verify_file(directory, item)
        bundle = read_json(directory / "results.json")
        if bundle["evidence_class"] not in {"hybrid", "synthetic_control"}:
            raise ValueError("fixture execution cannot become native source evidence")
        if len(bundle["cases"]) != 39 or bundle.get("native_source_access") is not False:
            raise ValueError("fixed case inventory or source authority changed")
        retained_native = bundle.get("retained_native_source_evidence", False)
        if (type(retained_native) is not bool
                or retained_native != system.get("retained_native_source_evidence", False)
                or retained_native and (name != "uncede"
                    or not environment.get("native_source_evidence_available")
                    or not environment.get("native_source_input"))):
            raise ValueError("retained native source subset disclosure is inconsistent")
        recomputed = score(suite, suite_hash, bundle, directory)
        if recomputed != read_json(directory / "score.json"):
            raise ValueError("retained score differs from recomputed score")
        if recomputed["native_qualified_cases"]["passed"]:
            raise ValueError("synthetic source execution received native qualification")
        results.append({"system": name, "files_verified": len(index["files"]),
                        "protocol_cases": recomputed["protocol_cases"],
                        "protocol_assertions": recomputed["protocol_assertions"],
                        "native_qualified_cases": recomputed["native_qualified_cases"]})
    if summary["native_source_evidence"] != any(
            system.get("retained_native_source_evidence", False) for system in summary["systems"]):
        raise ValueError("summary native source subset disclosure differs from its systems")
    return {"status": "bundle_integrity_and_scoring_verified",
            "summary_sha256": expected, "systems": results,
            "qualification": "Hashes establish retained byte identity, not independent native evidence admission"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    arguments = parser.parse_args()
    try:
        print(json.dumps(verify(arguments.run), indent=2))
    except (KeyError, OSError, TypeError, ValueError) as error:
        print(json.dumps({"status": "bundle_verification_failed", "error": str(error)}), file=sys.stderr)
        raise SystemExit(1)
