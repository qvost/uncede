#!/usr/bin/env python3
"""Alternate two immutable Uncede builds through the same complete native route.

Uses perf_route's capture, timing, HTTP accounting, full-row audit and independent
checker controls. Old and new checkers stay paired with their respective builds.
No historical timings or mapping-recipe timings enter this comparison.
"""

from __future__ import annotations

import argparse
from collections import Counter
import json
import os
from pathlib import Path
import platform
import resource
import shutil
import statistics
import time

from perf_route import (API, Files, ROOT, Runner, check, make_fixture, private,
                        read_json, sha)
from perf_validation import validate_trial_evidence


SYSTEMS = ("before", "after")


def host_snapshot(directory):
    cpu = Path("/proc/cpuinfo")
    memory = Path("/proc/meminfo")
    models = sorted({line.split(":", 1)[1].strip() for line in cpu.read_text().splitlines()
                     if line.startswith("model name")}) if cpu.exists() else []
    memory_lines = memory.read_text().splitlines() if memory.exists() else []
    disk = shutil.disk_usage(directory)
    return {"cpu_models": models, "python": platform.python_version(),
            "memory": [line for line in memory_lines if line.split(":", 1)[0] in {"MemTotal", "MemAvailable", "SwapTotal", "SwapFree"}],
            "storage_bytes": {"total": disk.total, "used": disk.used, "free": disk.free},
            "resource_limits": {name: list(resource.getrlimit(getattr(resource, name)))
                                for name in ("RLIMIT_CPU", "RLIMIT_AS", "RLIMIT_NOFILE", "RLIMIT_FSIZE")}}


def summarize(root, review_path=None):
    manifest = read_json(root / "comparison.json")
    review = read_json(review_path) if review_path else {}
    gaps, measurements = [], {}
    for size in manifest["sizes"]:
        selected = [item for item in manifest["trials"] if item["tasks"] == size]
        expected = [(True, 0, label) for label in SYSTEMS]
        expected += [(False, rep, label) for rep in range(1, manifest["repetitions"] + 1) for label in SYSTEMS]
        actual = [(row["excluded"], row["repetition"], row["system"]) for row in selected]
        if actual != expected:
            gaps.append(f"{size}: execution order is incomplete or differs from alternating builds")
        profiles, measured = {}, {label: [] for label in SYSTEMS}
        for row in selected:
            path = root / row["result"]["path"]
            check(path.resolve().is_relative_to(root.resolve()), "result path escaped the comparison")
            check(sha(path.read_bytes()) == row["result"]["sha256"], "trial result changed")
            value = read_json(path)
            label = row["system"]
            build = manifest["builds"][label]
            if value["status"] != "passed" or value.get("timed_http", {}).get("errors") != 0:
                gaps.append(f"{size}/{label}: a trial failed or returned a timed HTTP error")
            if value["input_sha256"] != manifest["inputs"][str(size)]["sha256"]:
                gaps.append(f"{size}/{label}: input digest differs")
            if not value["phases"] or any(phase.get("executable_sha256") != build["cli_sha256"]
                   for phase in value["phases"].values()):
                gaps.append(f"{size}/{label}: timed executable binding differs")
            if value["status"] == "passed":
                try:
                    check((value["tasks"], value["customers"], value["system"], value["repetition"], value["profiled_excluded"])
                          == (size, size // 5, "uncede", row["repetition"], row["excluded"]), "trial identity differs")
                    fixture = root / manifest["inputs"][str(size)]["path"]
                    check(fixture.resolve().is_relative_to(root.resolve())
                          and sha(fixture.read_bytes()) == value["input_sha256"], "retained input differs")
                    validate_trial_evidence(root / label, value, build, fixture)
                except (OSError, ValueError, KeyError, TypeError, RuntimeError) as error:
                    gaps.append(f"{size}/{label}: incomplete retained evidence: {error}")
            if row["excluded"]:
                profiles[row["result"]["path"]] = row["result"]["sha256"]
            else:
                measured[label].append(value)
        record = review.get(str(size), {})
        if record.get("profiles") != profiles or not record.get("limiter") or record.get("tuned") is not True:
            gaps.append(f"{size}: excluded profile hashes, measured limiter and tuning need review")
        for label, rows in measured.items():
            if len(rows) < 5:
                gaps.append(f"{size}/{label}: fewer than five measured successful trials")
            if rows and all(row["status"] == "passed" for row in rows):
                values = [row["elapsed_ns"] / 1e6 for row in rows]
                measurements[f"{size}/{label}"] = {
                    "runs": len(rows), "median_ms": statistics.median(values),
                    "range_ms": [min(values), max(values)],
                    "median_child_cpu_seconds": statistics.median(row["child_cpu_seconds"] for row in rows),
                    "median_stdout_bytes": statistics.median(sum(phase.get("stdout_bytes", 0) for phase in row["phases"].values()) for row in rows),
                    "timed_http_errors": sum(row["timed_http"]["errors"] for row in rows),
                    "timed_requests": dict(Counter(row["timed_http"]["requests"] for row in rows)),
                }
    result = {"status": "inconclusive" if gaps else "measured", "gaps": gaps,
              "measurements": {} if gaps else measurements,
              "scope": "Same-host alternating complete checked migrations, synthetic source and native Grist destination. Fresh runs/documents, warm uncontrolled OS/server caches.",
              "ranking": "No held-out, external or market ranking established.",
              "limiter_review": review if not gaps else None}
    Files(root, None).put("summary.json", result)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for label in SYSTEMS:
        parser.add_argument(f"--{label}-cli", type=Path)
        parser.add_argument(f"--{label}-checker", type=Path)
    parser.add_argument("--workspace", type=int)
    parser.add_argument("--server-pid", type=int)
    parser.add_argument("--target-build-id", help="immutable ID of the independently inspected native deployment")
    parser.add_argument("--sizes", default="100,1000,10000")
    parser.add_argument("--repetitions", type=int, default=5)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--timeout", type=int, default=1800)
    parser.add_argument("--min-free-gib", type=float, default=1.5)
    parser.add_argument("--summarize", type=Path)
    parser.add_argument("--limiter-review", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    if args.summarize:
        result = summarize(args.summarize.resolve(), args.limiter_review)
        print(json.dumps({"status": result["status"], "summary": str(args.summarize / "summary.json")}))
        return 0 if not result["gaps"] else 2
    sizes = [int(value) for value in args.sizes.split(",")]
    check(sizes and len(sizes) == len(set(sizes)) and set(sizes) <= {100, 1000, 10000}, "unsupported workload sizes")
    check(args.repetitions == 1 or args.repetitions >= 5, "use an excluded diagnostic or at least five repetitions")
    check(args.workspace is not None and args.workspace > 0 and args.out is not None, "explicit workspace and fresh output required")
    check(bool(args.target_build_id), "record the inspected target's immutable build ID")
    root = args.out.resolve()
    check(not root.exists(), "output already exists")
    base, token = os.environ.get("GRIST_URL"), os.environ.get("GRIST_API_KEY")
    check(base and token, "runtime GRIST_URL and GRIST_API_KEY required")
    builds = {}
    for label in SYSTEMS:
        cli, checker = getattr(args, label + "_cli"), getattr(args, label + "_checker")
        check(cli and checker and cli.is_file() and checker.is_file(), "both immutable CLI/checker pairs required")
        builds[label] = {"cli": str(cli.resolve()), "checker": str(checker.resolve()),
                         "cli_sha256": sha(cli.read_bytes()), "checker_sha256": sha(checker.read_bytes())}
    root.mkdir(parents=True, mode=0o700)
    files, upstream = Files(root, token), API(base, token)
    owner = upstream.json("GET", "/api/profile/user")["id"]
    private(upstream.json("GET", f"/api/workspaces/{args.workspace}/access"), owner)
    manifest = {"format_version": 1, "sizes": sizes, "repetitions": args.repetitions,
                "builds": builds, "systems": SYSTEMS, "workspace": args.workspace,
                "platform": platform.platform(), "cores": os.cpu_count(), "load_average": os.getloadavg(),
                "host": host_snapshot(root), "target_build_id": args.target_build_id,
                "target_scope": "Explicit disposable owner-only workspace on the same deployment for both builds; runtime endpoint is independently observed by the task controller.",
                "cache_policy": "Fresh documents and runs; shared OS and native server caches warm and uncontrolled; profile trials excluded; process-owned proxies included equally.",
                "uncede_batching": "Unchanged reviewed route policy: at most 10000 rows and 1 MiB serialized action bodies; each build retains all durable state checks.",
                "harness_sha256": sha(Path(__file__).read_bytes()), "route_harness_sha256": sha((ROOT / "tools/perf_route.py").read_bytes()),
                "validator_sha256": sha(Path(validate_trial_evidence.__code__.co_filename).read_bytes()),
                "created_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "inputs": {}, "trials": []}
    files.put("comparison.json", manifest)
    files.put("harness-source.json", {"comparison": Path(__file__).read_text(), "route": (ROOT / "tools/perf_route.py").read_text(),
                                      "validator": Path(validate_trial_evidence.__code__.co_filename).read_text()})
    runners = {}
    for label, build in builds.items():
        directory = root / label
        directory.mkdir(mode=0o700)
        child_files = Files(directory, token)
        child_files.put("run.json", build)
        child_args = argparse.Namespace(**vars(args), cli=Path(build["cli"]), checker=Path(build["checker"]))
        runners[label] = Runner(child_args, child_files, upstream, owner)
    failed = False
    for size in sizes:
        fixture = make_fixture(root / f"inputs/{size}", size)
        manifest["inputs"][str(size)] = {"path": str(fixture.relative_to(root)), "sha256": sha(fixture.read_bytes())}
        order = [(True, 0, label) for label in SYSTEMS]
        if args.repetitions >= 5:
            order += [(False, rep, label) for rep in range(1, args.repetitions + 1) for label in SYSTEMS]
        for excluded, rep, label in order:
            result = runners[label].trial(size, fixture, "uncede", rep, excluded)
            relative = f"{label}/{size}/{'profile' if excluded else 'measured'}/{rep}-uncede/result.json"
            manifest["trials"].append({"system": label, "tasks": size, "excluded": excluded, "repetition": rep,
                                       "result": {"path": relative, "sha256": sha((root / relative).read_bytes())}})
            files.put("comparison.json", manifest)
            if result["status"] != "passed":
                failed = True
                break
        if failed:
            break
    files.put("completion.json", {"status": "failed" if failed else "completed", "trials": len(manifest["trials"]), "proxies": "closed"})
    result = summarize(root, args.limiter_review)
    print(json.dumps({"status": "failed" if failed else "completed", "summary_status": result["status"], "evidence": str(root)}))
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
