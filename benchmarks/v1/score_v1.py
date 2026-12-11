#!/usr/bin/env python3
"""Fixed family denominators, observed behavior and separately reviewed qualification."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from protocol import manifest, require
from verify_v1 import verify


def score_verified(verification, suite):
    require(verification.get("integrity") == "verified", "unverified v1 evidence cannot be scored")
    run = verification["run"]
    rows = {r["id"]: r for r in run["cases"]}
    require(set(rows) == {c["id"] for c in suite["cases"]}, "fixed v1 denominator changed")
    admitted = {k: set(v) for k, v in verification["admitted"].items()}
    families = {}
    for family in suite["families"]:
        cases = [c for c in suite["cases"] if family in c["families"]]
        counts = {"declared_cases": len(cases), "complete_cases": 0, "passing_cases": 0,
                  "failed_cases": 0, "unavailable_cases": 0, "unbound_cases": 0,
                  "native_pending_cases": 0, "native_qualified_cases": 0,
                  "hybrid_cases": 0, "synthetic_cases": 0,
                  "bound_obligations": 0, "native_qualified_obligations": 0,
                  "supported_preservation": {"expected": 0, "matched": 0},
                  "truthful_gaps": {"expected": 0, "unresolved": 0},
                  "known_broken": {"expected": 0, "changed": 0},
                  "observer_status_conflicts": {"false_alarms": 0, "silent_loss_matches": 0, "unsupported_matches": 0},
                  "snapshot_matched_edit_unresolved": 0}
        for case in cases:
            row = rows[case["id"]]
            expected = {k: v for k, v in row["expected"].items()
                        if family in row["obligation_families"][k]}
            observed = row.get("observed", {})
            channel = case["channel"]
            counts[{"native_pending": "native_pending_cases", "hybrid": "hybrid_cases",
                    "synthetic": "synthetic_cases"}[channel]] += 1
            if not expected:
                counts["unbound_cases"] += 1
            counts["bound_obligations"] += len(expected)
            if row["status"] == "complete":
                counts["complete_cases"] += 1
                if all(observed.get(k) == v for k, v in expected.items()) and expected:
                    counts["passing_cases"] += 1
            else:
                counts["failed_cases" if row["status"] == "failed" else "unavailable_cases"] += 1
            qualified = admitted.get(case["id"], set()) & set(expected)
            counts["native_qualified_obligations"] += len(qualified)
            if expected and qualified == set(expected):
                counts["native_qualified_cases"] += 1
            for key, status in expected.items():
                actual = observed.get(key) if row["status"] == "complete" else None
                metric, success = {"matched": ("supported_preservation", "matched"),
                                   "changed": ("known_broken", "changed"),
                                   "unresolved": ("truthful_gaps", "unresolved")}[status]
                counts[metric]["expected"] += 1
                counts[metric][success] += int(actual == status)
                counts["observer_status_conflicts"]["false_alarms"] += int(status == "matched" and actual == "changed")
                counts["observer_status_conflicts"]["silent_loss_matches"] += int(status == "changed" and actual == "matched")
                counts["observer_status_conflicts"]["unsupported_matches"] += int(status == "unresolved" and actual == "matched")
                if key.startswith("snapshot:") and actual == "matched":
                    suffix = key.split(":", 1)[1]
                    counts["snapshot_matched_edit_unresolved"] += int(
                        any(observed.get(prefix + suffix) == "unresolved"
                            for prefix in ("edits:", "membership:", "rename:")))
        counts["report_error_metrics"] = counts["observer_status_conflicts"].copy() if run["system"] == "uncede" else "unavailable"
        families[family] = counts
    return {"format_version": 1, "campaign": run["campaign"], "system": run["system"],
            "partition": suite["partition"], "admission": verification["admission"],
            "report_metrics": "candidate_report" if run["system"] == "uncede" else "unavailable",
            "observer_metrics": "physical independent checker findings against literal source-bound obligations",
            "families": families, "weighted_total": "not_defined",
            "generalization": "Authored development schemas. No independent-user or clean held-out claim.",
            "baseline_channel": "API-derived CSV, not a Notion export" if run["system"] == "api_derived_csv" else run["system"]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", type=Path, required=True)
    parser.add_argument("--admission", type=Path)
    args = parser.parse_args()
    print(json.dumps(score_verified(verify(args.run, args.admission), manifest()), sort_keys=True))
