#!/usr/bin/env python3
"""Exercise only the receipt scorer with fabricated protocol rows."""

import copy
import json
import sys
from pathlib import Path

sys.dont_write_bytecode = True
from score import digest, equal_json, read_json, score, validate_suite


ROOT = Path(__file__).resolve().parent
suite = read_json(ROOT / "suite.json")
cases = validate_suite(suite)
checks = []


def check(name, condition):
    if not condition:
        raise AssertionError(name)
    checks.append(name)


def put(root, pointer, value):
    parts = pointer[1:].split("/")
    for part in parts[:-1]:
        root = root.setdefault(part, {})
    root[parts[-1]] = copy.deepcopy(value)


literal_rows = []
for case in cases:
    observations = {}
    for assertion in case["assertions"]:
        put(observations, assertion["pointer"], assertion["equals"])
    literal_rows.append({"id": case["id"], "status": "executed", "observations": observations, "evidence": [], "elapsed_ns": 0, "errors": []})

bundle = {"format_version": 1, "suite_sha256": digest(ROOT / "suite.json"), "system": {"name": "scorer-unit-control", "build": "fabricated-literal-rows-not-uncede"}, "evidence_class": "synthetic_control", "cases": literal_rows}


def run(value):
    return score(suite, digest(ROOT / "suite.json"), value, ROOT)


check("float and integer JSON numbers agree exactly", equal_json(-4294967296.0, -4294967296))
check("numeric-looking text is rejected", not equal_json("-4294967296", -4294967296))
check("booleans are not numbers", not equal_json(True, 1))
check("nonfinite numbers are rejected", not equal_json(float("nan"), float("nan")))
literal = run(bundle)
check("literal unit rows exercise every protocol case", literal["protocol_cases"]["passed"] == len(cases))
check("fabricated rows establish zero native-qualified cases", literal["native_qualified_cases"]["passed"] == 0)
always_unresolved = copy.deepcopy(bundle)
for case, row in zip(cases, always_unresolved["cases"]):
    for assertion in case["assertions"]:
        if assertion["pointer"].startswith("/findings/"):
            put(row["observations"], assertion["pointer"], "unresolved")
unresolved = run(always_unresolved)
check("always-unresolved has zero positive match recall", unresolved["finding_protocol_metrics"]["positive_match_recall"]["correct"] == 0)
check("always-unresolved detects zero demonstrated defects", unresolved["finding_protocol_metrics"]["broken_behavior_detection"]["correct_changed"] == 0)
empty = copy.deepcopy(bundle)
empty["cases"] = []
empty_report = run(empty)
check("omitted cases remain in denominator", empty_report["protocol_cases"] == {"passed": 0, "total": len(cases)})
duplicate = copy.deepcopy(bundle)
duplicate["cases"].append(copy.deepcopy(duplicate["cases"][0]))
try:
    run(duplicate)
except ValueError:
    check("duplicate case result rejects bundle", True)
else:
    raise AssertionError("duplicate case result accepted")
unknown = copy.deepcopy(bundle)
unknown["cases"][0]["id"] = "unknown"
try:
    run(unknown)
except ValueError:
    check("unknown case result rejects bundle", True)
else:
    raise AssertionError("unknown case result accepted")
report = {"status": "scorer_self_checks_passed_only", "suite_sha256": digest(ROOT / "suite.json"), "case_count": len(cases), "assertion_count": literal["protocol_assertions"]["total"], "checks": checks, "always_unresolved_metrics": unresolved["finding_protocol_metrics"], "native_product_benchmark_executed": False, "performance_benchmark_executed": False}
(ROOT / "validation.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
print(json.dumps(report, indent=2))
