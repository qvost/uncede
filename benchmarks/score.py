#!/usr/bin/env python3
"""Check preview benchmark receipts against independent literal assertions."""

import argparse
import hashlib
import json
import math
import sys
from collections import Counter
from pathlib import Path


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def at_pointer(value, pointer):
    if not pointer.startswith("/"):
        raise ValueError("assertion pointers must start with /")
    for part in pointer[1:].split("/"):
        key = part.replace("~1", "/").replace("~0", "~")
        if isinstance(value, list):
            value = value[int(key)]
        else:
            value = value[key]
    return value


def equal_json(left, right):
    if type(left) in (int, float) and type(right) in (int, float):
        return math.isfinite(left) and math.isfinite(right) and left == right
    if type(left) is not type(right):
        return False
    if isinstance(left, dict):
        return left.keys() == right.keys() and all(
            equal_json(left[key], right[key]) for key in left
        )
    if isinstance(left, list):
        return len(left) == len(right) and all(
            equal_json(a, b) for a, b in zip(left, right)
        )
    return left == right


def validate_suite(suite):
    if suite.get("format_version") != 1 or not suite.get("cases"):
        raise ValueError("unsupported or empty suite")
    cases = suite["cases"]
    ids = [case["id"] for case in cases]
    if len(ids) != len(set(ids)):
        raise ValueError("duplicate suite case IDs")
    for case in cases:
        if not case.get("assertions") or not case.get("required_evidence"):
            raise ValueError(f"{case['id']}: missing assertions or evidence inventory")
        pointers = [item["pointer"] for item in case["assertions"]]
        if len(pointers) != len(set(pointers)):
            raise ValueError(f"{case['id']}: duplicate assertion pointer")
        for assertion in case["assertions"]:
            if not assertion["pointer"].startswith("/") or "equals" not in assertion:
                raise ValueError(f"{case['id']}: malformed assertion")
    return cases


def evidence_kinds(row, root):
    kinds = set()
    problems = []
    for item in row.get("evidence", []):
        try:
            relative = Path(item["path"])
            if relative.is_absolute():
                raise ValueError("absolute evidence path")
            path = (root / relative).resolve()
            if not path.is_relative_to(root):
                raise ValueError("evidence path leaves evidence root")
            if not path.is_file() or digest(path) != item["sha256"]:
                raise ValueError("missing evidence file or digest mismatch")
            kinds.add(item["kind"])
        except (KeyError, OSError, ValueError) as error:
            problems.append(str(error))
    return kinds, problems


def score(suite, suite_hash, results, root):
    cases = validate_suite(suite)
    if results.get("format_version") != 1 or results.get("suite_sha256") != suite_hash:
        raise ValueError("result format or suite digest mismatch")
    if results.get("evidence_class") not in {"synthetic_control", "hybrid", "native"}:
        raise ValueError("missing or invalid evidence class")
    if not all(results.get("system", {}).get(key) for key in ("name", "build")):
        raise ValueError("system name and immutable build identifier required")
    submitted = results.get("cases", [])
    ids = [row["id"] for row in submitted]
    if len(ids) != len(set(ids)):
        raise ValueError("duplicate result case IDs")
    expected_ids = {case["id"] for case in cases}
    if set(ids) - expected_ids:
        raise ValueError("unknown result case IDs")
    by_id = {row["id"]: row for row in submitted}
    totals = Counter(case["category"] for case in cases)
    passed = Counter()
    qualified = Counter()
    details = []
    unexpected_matches = 0
    false_alarms = 0
    assertion_count = 0
    assertion_passes = 0
    finding_expectations = Counter()
    observed_findings = Counter()
    correct_findings = Counter()
    unresolved_supported = 0
    unresolved_broken = 0
    false_preservation = 0
    unsupported_matches = 0
    for case in cases:
        row = by_id.get(case["id"], {})
        status = row.get("status", "unavailable")
        if status not in {"executed", "failed", "unavailable"}:
            raise ValueError(f"{case['id']}: unknown result status")
        problems = []
        if status != "executed":
            problems.append(f"case {status}")
        if type(row.get("elapsed_ns")) is not int or row.get("elapsed_ns", -1) < 0:
            problems.append("missing or invalid elapsed_ns")
        if row.get("errors"):
            problems.append("runner reported errors")
        kinds, evidence_problems = evidence_kinds(row, root)
        problems.extend(evidence_problems)
        assertions_passed = True
        for assertion in case["assertions"]:
            assertion_count += 1
            expected = assertion["equals"]
            is_finding = assertion["pointer"].startswith("/findings/")
            if is_finding:
                finding_expectations[expected] += 1
            try:
                actual = at_pointer(row.get("observations", {}), assertion["pointer"])
                agrees = equal_json(actual, expected)
                if is_finding and status == "executed":
                    if actual in ("matched", "changed", "unresolved"):
                        observed_findings[actual] += 1
                    if agrees:
                        correct_findings[expected] += 1
                    if expected == "matched" and actual == "unresolved":
                        unresolved_supported += 1
                    if expected == "changed" and actual == "unresolved":
                        unresolved_broken += 1
                    if expected == "changed" and actual == "matched":
                        false_preservation += 1
                    if expected == "unresolved" and actual == "matched":
                        unsupported_matches += 1
                if status == "executed" and expected in ("changed", "unresolved") and actual == "matched":
                    unexpected_matches += 1
                if status == "executed" and expected == "matched" and actual == "changed":
                    false_alarms += 1
                if agrees and status == "executed":
                    assertion_passes += 1
                else:
                    assertions_passed = False
                    problems.append(f"assertion differs: {assertion['pointer']}")
            except (KeyError, IndexError, TypeError, ValueError):
                assertions_passed = False
                problems.append(f"missing/invalid assertion: {assertion['pointer']}")
        protocol_pass = assertions_passed and not problems
        missing_kinds = sorted(set(case["required_evidence"]) - kinds)
        if protocol_pass:
            passed[case["category"]] += 1
        native_qualified = (
            protocol_pass
            and not missing_kinds
            and results["evidence_class"] == "native"
        )
        if native_qualified:
            qualified[case["category"]] += 1
        details.append({
            "id": case["id"], "category": case["category"],
            "protocol_pass": protocol_pass, "native_qualified": native_qualified,
            "missing_evidence_kinds": missing_kinds, "problems": problems,
        })
    return {
        "suite": suite["id"], "system": results["system"],
        "evidence_class": results["evidence_class"],
        "qualification_warning": "Hashes do not authenticate native evidence. Admission must be reviewed independently.",
        "protocol_cases": {"passed": sum(passed.values()), "total": len(cases)},
        "protocol_assertions": {"passed": assertion_passes, "total": assertion_count},
        "native_qualified_cases": {"passed": sum(qualified.values()), "total": len(cases)},
        "by_category": {category: {"protocol_passed": passed[category], "native_qualified": qualified[category], "total": total} for category, total in sorted(totals.items())},
        "unexpected_matched_labels": unexpected_matches,
        "false_changed_labels_on_expected_matches": false_alarms,
        "finding_protocol_metrics": {
            "positive_match_recall": {"correct": correct_findings["matched"], "expected": finding_expectations["matched"]},
            "broken_behavior_detection": {"correct_changed": correct_findings["changed"], "known_broken": finding_expectations["changed"]},
            "truthful_unresolved": {"correct": correct_findings["unresolved"], "expected": finding_expectations["unresolved"]},
            "false_preservation_on_known_broken": false_preservation,
            "unsupported_matches_on_missing_evidence": unsupported_matches,
            "unresolved_on_supported_positive": unresolved_supported,
            "unresolved_on_known_broken": unresolved_broken,
            "observed_labels": dict(observed_findings),
            "expected_labels": dict(finding_expectations),
        },
        "cases": details,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", type=Path, default=Path(__file__).with_name("suite.json"))
    parser.add_argument("--results", type=Path)
    parser.add_argument("--evidence-root", type=Path)
    args = parser.parse_args()
    suite = read_json(args.suite)
    cases = validate_suite(suite)
    if args.results is None:
        print(json.dumps({"suite": suite["id"], "suite_sha256": digest(args.suite), "cases": len(cases), "categories": dict(Counter(case["category"] for case in cases)), "status": "contract_valid_only_no_benchmark_executed"}, indent=2))
        return
    if args.evidence_root is None:
        parser.error("--evidence-root is required with --results")
    report = score(suite, digest(args.suite), read_json(args.results), args.evidence_root.resolve())
    print(json.dumps(report, indent=2))
    if report["protocol_cases"]["passed"] != len(cases):
        sys.exit(1)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(json.dumps({"status": "invalid_contract_or_results", "error": str(error)}), file=sys.stderr)
        sys.exit(2)
