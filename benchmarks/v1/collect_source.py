#!/usr/bin/env python3
"""Create exact owned Notion fixtures, capture, execute declared steps and retain proof."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from evidence_integrity import MAX_OBJECT, MAX_OBJECTS, MAX_TOTAL, artifact_dependencies, bounded_bytes
from inputs import SourceInputs, read_reference
from protocol import PROFILE, load_json, manifest, require, write_once
from support import ROOT, encoded, file_sha, sha


def merge_objects(destination, stores, roots):
    """One distinct-object budget across provisioning, capture and trace graphs."""
    target = Path(destination) / "objects"
    target.mkdir(parents=True, mode=0o700)
    pending, objects, total = list(roots), {}, 0
    while pending:
        key = pending.pop()
        if key in objects:
            continue
        require(len(objects) < MAX_OBJECTS and total < MAX_TOTAL, "source union exceeds shared CAS limits")
        require(isinstance(key, str) and len(key) == 64
                and all(c in "0123456789abcdef" for c in key), "invalid source CAS key")
        paths = [Path(store) / "objects" / key for store in stores]
        existing = [p for p in paths if p.exists() or p.is_symlink()]
        require(existing, "source union has a missing reachable object")
        raw = bounded_bytes(existing[0], min(MAX_OBJECT, MAX_TOTAL - total))
        require(sha(raw) == key, "source union object digest differs")
        total += len(raw)
        with (target / key).open("xb") as stream:
            stream.write(raw)
        (target / key).chmod(0o600)
        try:
            value = json.loads(raw)
        except (ValueError, UnicodeError):
            value = None
        edges = artifact_dependencies(value)
        objects[key] = edges
        pending.extend(edges)
    return {"roots": roots, "dependencies": objects, "distinct_objects": len(objects), "bytes": total}


class Collector:
    def __init__(self, args, token):
        self.args, self.token = args, token
        self.root = args.out.resolve()
        self.root.mkdir(mode=0o700)
        self.cli_digest = file_sha(args.cli)
        self.environment = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"),
                            "LANG": "C.UTF-8", "NOTION_TOKEN": token}
        self.receipts = []

    def invoke(self, schema, label, arguments, *, source_access):
        directory = self.root / schema / "commands"
        directory.mkdir(parents=True, exist_ok=True, mode=0o700)
        argv = [str(self.args.cli), *map(str, arguments)]
        require(file_sha(self.args.cli) == self.cli_digest, "collector executable changed")
        began = time.time_ns() // 1_000_000
        write_once(directory / (label + "-started.json"), {"argv": argv, "started_ms": began,
                   "executable_sha256": self.cli_digest, "environment_names": sorted(self.environment),
                   "source_access": source_access})
        environment = self.environment if source_access else {k: v for k, v in self.environment.items() if k != "NOTION_TOKEN"}
        timed_out = False
        try:
            process = subprocess.run(argv, cwd=ROOT, env=environment, stdin=subprocess.DEVNULL,
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=3600, check=False)
            stdout, stderr, code = process.stdout, process.stderr, process.returncode
        except subprocess.TimeoutExpired as error:
            stdout, stderr, code = error.stdout or b"", error.stderr or b"", None
            timed_out = True
        require(len(stdout) <= 32 * 1024 * 1024 and len(stderr) <= 1024 * 1024,
                "collector output exceeded bound")
        require(self.token.encode() not in stdout + stderr,
                "collector emitted credential bytes; refusing retention")
        try:
            result = json.loads(stdout)
        except (ValueError, UnicodeError):
            result = None
        receipt = {"argv": argv, "executable_sha256": self.cli_digest, "returncode": code,
                   "started_ms": began, "finished_ms": time.time_ns() // 1_000_000,
                   "environment_names": sorted(environment), "source_access": source_access,
                   "stdout": stdout.decode(errors="replace"), "timed_out": timed_out,
                   "stderr": stderr.decode(errors="replace"), "parsed": result}
        self.receipts.append(write_once(directory / (label + "-finished.json"), receipt))
        require(file_sha(self.args.cli) == self.cli_digest, "collector executable changed during execution")
        require(not timed_out and code == 0 and isinstance(result, dict),
                "source collection failed; retained attempts/journals must be inspected before any retry")
        return result

    def collect(self, schema, suite, freeze_digest):
        base = self.root / schema
        fixture, capture, run = base / "fixture", base / "capture", base / "run"
        self.invoke(schema, "01-setup", ["notion", "setup-native", "--parent-page", self.args.parent,
                    "--schema", schema, "--out", fixture, "--exclusive-disposable"], source_access=True)
        self.invoke(schema, "02-capture", ["capture", "notion", "--fixture", fixture,
                    "--out", capture, "--property-page-size", "25"], source_access=True)
        self.invoke(schema, "03-contract", ["assess", "--capture", capture, "--out", run,
                    "--behavior-profile", PROFILE], source_access=False)
        trace_output = self.invoke(schema, "04-probe", ["notion", "probe", "--capture", capture,
                    "--fixture", fixture, "--run", run, "--exclusive-disposable"], source_access=True)["source_traces"]
        require(trace_output["restoration_verified"] is True and trace_output["complete"] is True
                and trace_output["failures"] == [], "native source trace sequence is incomplete or unrestored")
        traces = {}
        for key in trace_output["traces"]:
            value = json.loads(bounded_bytes(run / "objects" / key))
            require(value["obligation"] not in traces, "duplicate collected source trace")
            traces[value["obligation"]] = key
        attempts = list(trace_output["attempts"])
        provision_attempts = sorted({load_json(p)["digest"] for p in fixture.glob("native-attempt*.ref")})
        descriptor = {"format_version": 1, "campaign": self.args.campaign,
                      "freeze_sha256": freeze_digest, "schema": schema,
                      "capture": read_reference(capture, "capture"),
                      "contract": read_reference(run, "contract"),
                      "fixture": read_reference(fixture, "native-fixture", "notion_native_fixture"),
                      "traces": traces, "attempts": attempts, "provision_attempts": provision_attempts,
                      "source_restoration_verified": True,
                      "collector_cli_sha256": self.cli_digest,
                      "collector_source_sha256": file_sha(__file__),
                      "finished_ms": time.time_ns() // 1_000_000,
                      "qualification": "pending", "pilot": "none", "partition": suite["partition"],
                      "channel_disclosure": "Current authored native requests with retained allowlisted JSON redactions and cursor commitments, not original channel bytes"}
        roots = [descriptor["capture"], descriptor["contract"], descriptor["fixture"],
                 *traces.values(), *attempts, *provision_attempts]
        portable = base / "portable"
        closure = merge_objects(portable, [fixture, capture, run], roots)
        write_once(portable / "source.json", descriptor)
        write_once(portable / "collection-index.json", closure)
        SourceInputs(portable, suite, self.args.campaign, freeze_digest)
        return {"schema": schema, "source": str(portable), **closure}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--freeze", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--campaign", required=True)
    parser.add_argument("--parent", required=True)
    parser.add_argument("--token-file", type=Path, required=True)
    args = parser.parse_args()
    suite, frozen = manifest(), load_json(args.freeze)
    require(frozen["manifest_sha256"] == file_sha(Path(__file__).parent / "suite-dev-v1.json"),
            "literal freeze differs before source access")
    args.cli = args.cli.resolve()
    metadata = args.token_file.lstat()
    require(stat.S_ISREG(metadata.st_mode) and metadata.st_uid == os.getuid()
            and stat.S_IMODE(metadata.st_mode) & 0o077 == 0, "secure token delivery is not owner-only regular data")
    token = bounded_bytes(args.token_file, 8192).decode().strip()
    args.token_file.unlink()
    require(token and "\n" not in token and "\r" not in token, "invalid runtime source credential")
    collector = Collector(args, token)
    results = []
    try:
        for schema in suite["schemas"]:
            results.append(collector.collect(schema, suite, file_sha(args.freeze)))
    finally:
        write_once(collector.root / "collection-result.json", {"campaign": args.campaign,
                   "schemas_complete": [r["schema"] for r in results], "closures": results,
                   "aggregate_objects": sum(r["distinct_objects"] for r in results),
                   "aggregate_bytes": sum(r["bytes"] for r in results),
                   "scope": "Per-schema source union shares capture/trace/setup limits. Aggregate counters are additional, not a reset or cap increase.",
                   "commands": collector.receipts, "qualification": "pending"})


if __name__ == "__main__":
    main()
