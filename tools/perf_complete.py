#!/usr/bin/env python3
"""Compare immutable builds through capture, migration/checking, backup and restore.

Native source capture is a separate campaign. These equivalent v0 workloads are
generated local observations. Combined migration/Checking time is named honestly.
"""

from __future__ import annotations

import argparse
from collections import Counter
import contextlib
import cProfile
import io
import json
import os
from pathlib import Path
import platform
import pstats
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "benchmarks"))
sys.path.insert(0, str(ROOT / "benchmarks" / "v1"))
from evidence_integrity import bounded_bytes
from execution import TypedProxy
from perf_compare import host_snapshot as legacy_host_snapshot
from perf_route import API, Files, Runner as LegacyAudit, check, make_fixture, object_ref, read_json, sha
from support import Evidence, Grist, encoded


BUILDS = ("before", "after")
PHASES = ("capture_import", "assessment", "migration_with_embedded_check", "backup", "fresh_restore")


def host_snapshot(directory):
    """Retain CPU counts in the manifest before either build performs timed work."""
    count = os.cpu_count()
    affinity = len(os.sched_getaffinity(0))
    check(type(count) is int and count > 0 and affinity > 0, "host logical CPU count is unavailable")
    return {**legacy_host_snapshot(directory), "logical_cpu_count": count,
        "allowed_logical_cpu_count": affinity,
        "cpu_count_meaning": "os.cpu_count reports system logical processors, not physical cores. sched_getaffinity reports processors allowed for this harness; neither count measures CPU quota or dedicated capacity."}


def process_identity(pid):
    base = Path(f"/proc/{pid}")
    fields = (base / "stat").read_text().rsplit(")", 1)[1].split()
    check(fields[0] not in {"Z", "X"}, "server process is not live")
    return {"pid": pid, "start_ticks": int(fields[19]), "uid": base.stat().st_uid,
            "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip()}


def ancestor_of(ancestor, pid):
    seen = set()
    while pid > 0 and pid not in seen:
        if pid == ancestor:
            return True
        seen.add(pid)
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        pid = int(fields[1])
    return False


def owned_server(args, endpoint):
    """Read current managed ownership and listener ancestry without lifecycle writes."""
    check(args.server_pid and args.owner_pid and args.lifecycle_session,
          "live server PID, actual lifecycle session and stable owner PID are required")
    check(ancestor_of(args.owner_pid, os.getpid()), "owner PID is not this harness's ancestor")
    argv = ["agent-server", "--worktree", str(ROOT), "--session", args.lifecycle_session,
            "--owner-pid", str(args.owner_pid)]
    status = json.loads(subprocess.run([*argv, "status"], capture_output=True, text=True, check=True, timeout=30).stdout)
    inventory = json.loads(subprocess.run(["agent-server", "inventory"], capture_output=True, text=True, check=True, timeout=30).stdout)
    routes = endpoint_routes(inventory, endpoint)
    records = [r for r in status["records"] if len(routes) == 1 and r["url"] == routes[0]["url"]]
    check(len(records) == len(routes) == 1, "exact server route/ownership record is unavailable")
    record, route = records[0], routes[0]
    check(record["managed"] and record["status"] == "running" and record["transport_verified"]
          and record["worktree"] == str(ROOT) and args.lifecycle_session in record["owners"]
          and route["current_listener"], "server is not live and owned by the declared source session")
    root = process_identity(args.server_pid)
    managed = record["portless_process"]
    check(process_identity(managed["pid"]) == managed and root["uid"] == os.getuid()
          and ancestor_of(managed["pid"], args.server_pid), "sample root is outside the verified managed tree")
    check(route["listeners"] and all(process_identity(listener["identity"]["pid"]) == listener["identity"]
          and ancestor_of(args.server_pid, listener["identity"]["pid"]) for listener in route["listeners"]),
          "sample root does not include every current native listener")
    return {"identity": root, "owner": process_identity(args.owner_pid), "session": args.lifecycle_session,
            "request_origin": endpoint, "named_url": route["url"],
            "status": status, "inventory": inventory,
            "boundary": "Verified owned ancestor of current native listeners; descendants include workers and launch helpers"}


def endpoint_routes(inventory, endpoint):
    parsed = urllib.parse.urlsplit(endpoint)
    check(not parsed.username and not parsed.password and parsed.path in {"", "/"}
          and not parsed.query and not parsed.fragment, "server endpoint is not a credential-free origin")
    return [route for route in inventory["routes"] if route["url"].rstrip("/") == endpoint.rstrip("/")
            or parsed.scheme == "http" and parsed.hostname in {"127.0.0.1", "::1", "localhost"}
            and parsed.port == route["port"] and route["current_listener"]]


class ServerSample:
    """Bounded /proc samples with start-time identities and explicit availability."""
    def __init__(self, identity):
        self.identity, self.stop = identity, threading.Event()
        self.ticks, self.cpu, self.processes = {}, Counter(), {}
        self.samples, self.peak_rss, self.root_failures, self.read_gaps = 0, 0, 0, 0

    def sample(self, *, first=False):
        try:
            check(process_identity(self.identity["pid"]) == self.identity, "sample root identity changed")
        except (OSError, ValueError, IndexError, RuntimeError):
            self.root_failures += 1
            return
        self.samples += 1
        pending, seen, rss = [self.identity["pid"]], set(), 0
        while pending:
            pid = pending.pop()
            if pid in seen:
                continue
            if len(seen) >= 512:
                self.read_gaps += 1
                break
            seen.add(pid)
            try:
                base = Path(f"/proc/{pid}")
                fields = (base / "stat").read_text().rsplit(")", 1)[1].split()
                key = (pid, int(fields[19]))
                ticks = int(fields[11]) + int(fields[12])
                rss += max(0, int(fields[21])) * os.sysconf("SC_PAGE_SIZE")
                self.processes[key] = {"pid": pid, "start_ticks": key[1], "name": (base / "comm").read_text().strip()}
                if not first:
                    self.cpu[key] += max(0, ticks - self.ticks.get(key, 0))
                self.ticks[key] = ticks
                pending.extend(map(int, (base / f"task/{pid}/children").read_text().split()))
            except (OSError, ValueError, IndexError):
                self.read_gaps += 1
        self.peak_rss = max(self.peak_rss, rss)

    def __enter__(self):
        self.sample(first=True)
        check(self.samples == 1 and self.root_failures == 0 and self.peak_rss > 0,
              "native server resource root is unavailable before timed work")
        def monitor():
            while not self.stop.wait(0.1):
                self.sample()
        self.thread = threading.Thread(target=monitor, daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.finish()

    def finish(self):
        if not self.stop.is_set():
            self.stop.set()
            self.thread.join(timeout=2)
            self.sample()

    def result(self):
        rate = os.sysconf("SC_CLK_TCK")
        return {"root_identity": self.identity, "samples": self.samples, "root_failures": self.root_failures,
            "transient_read_gaps": self.read_gaps, "peak_summed_rss_bytes": self.peak_rss,
            "cpu_seconds_lower_bound": sum(self.cpu.values()) / rate,
            "processes": [{**self.processes[key], "cpu_seconds_lower_bound": self.cpu[key] / rate}
                          for key in sorted(self.processes)],
            "limits": "100ms /proc samples; shared RSS counted repeatedly; transient/short-lived child CPU can be missed; no Rust/native stack attribution"}


def validate_server_sample(sample, identity):
    check(sample["root_identity"] == identity and sample["samples"] >= 2 and sample["root_failures"] == 0
          and sample["peak_summed_rss_bytes"] > 0 and sample["processes"],
          "required native server resource samples are unavailable or root identity changed")


def profile_evidence(result, controller_digest):
    return {"controller_profile_sha256": controller_digest,
            "child_cpu_seconds": {name: {k: phase[k] for k in ("child_user_seconds", "child_system_seconds")}
                                  for name, phase in result["phases"].items()},
            "native_process_samples_sha256": sha(encoded(result["server_process_sample"])),
            "timed_http": result["timed_http"]}


def measured_process(argv, environment, *, timeout):
    """Separate post-exec memory samples from wait4's inherited launch high-water."""
    check(hasattr(os, "wait4") and sys.platform.startswith("linux"), "per-command wait4 accounting requires Linux")
    done, timed_out = threading.Event(), threading.Event()
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        began = time.perf_counter_ns()
        process = subprocess.Popen(list(map(str, argv)), cwd=ROOT, env=environment,
            stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, start_new_session=True)
        expected_exe = Path(argv[0]).stat()
        memory = {"samples": 0, "peak": 0, "start": None}
        def sample_memory():
            try:
                base = Path(f"/proc/{process.pid}")
                actual_exe = (base / "exe").stat()
                fields = (base / "stat").read_text().rsplit(")", 1)[1].split()
                start = int(fields[19])
                if ((actual_exe.st_dev, actual_exe.st_ino) != (expected_exe.st_dev, expected_exe.st_ino)
                        or memory["start"] not in {None, start}):
                    return
                high = [line.split()[1] for line in (base / "status").read_text().splitlines()
                        if line.startswith("VmHWM:")]
                if high:
                    memory["start"] = start
                    memory["samples"] += 1
                    memory["peak"] = max(memory["peak"], int(high[0]) * 1024)
            except (OSError, ValueError, IndexError):
                return
        sample_memory()
        def monitor_memory():
            while not done.wait(0.001):
                sample_memory()
        monitor = threading.Thread(target=monitor_memory, daemon=True)
        monitor.start()
        def terminate():
            if not done.is_set():
                timed_out.set()
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGKILL)
        timer = threading.Timer(timeout, terminate)
        timer.daemon = True
        timer.start()
        try:
            _, status, usage = os.wait4(process.pid, 0)
            process.returncode = os.waitstatus_to_exitcode(status)
        finally:
            done.set()
            timer.cancel()
            timer.join(timeout=2)
            monitor.join(timeout=2)
        elapsed = time.perf_counter_ns() - began
        lengths = [stream.tell() for stream in (stdout, stderr)]
        check(lengths[0] <= 64 * 1024 * 1024 and lengths[1] <= 1024 * 1024, "command output exceeded measurement bound")
        stdout.seek(0)
        stderr.seek(0)
        return {"returncode": process.returncode, "stdout": stdout.read(), "stderr": stderr.read(),
            "elapsed_ns": elapsed, "child_user_seconds": usage.ru_utime,
            "child_system_seconds": usage.ru_stime, "cli_peak_rss_bytes": memory["peak"],
            "cli_rss_samples": memory["samples"], "command_lifetime_peak_rss_bytes": usage.ru_maxrss * 1024,
            "rss_method": "Post-exec inode/start-time-verified /proc VmHWM every 1ms, lower bound through last live sample; final transient peak may be missed. wait4 command lifetime RSS is a separate upper bound including pre-exec launcher memory",
            "timed_out": timed_out.is_set()}


def validate_report(directory, output):
    """Partial is allowed only with the complete required captured-read inventory."""
    capture, _ = object_ref(directory, "capture")
    contract_key, contract = object_ref(directory, "contract")
    candidate, _ = object_ref(directory, "candidate")
    report = output["result"]
    raw = bounded_bytes(Path(directory) / "objects" / output["evaluation"])
    stored = json.loads(raw)
    if stored.get("evaluation_encoding") == "finding_dictionary_v1":
        results = stored.get("finding_results")
        check(isinstance(results, list), "stored evaluation result dictionary is malformed")
        expanded = []
        for finding in stored.get("findings", []):
            index = finding.get("result")
            check(isinstance(index, int) and 0 <= index < len(results),
                  "stored evaluation result index is invalid")
            result = results[index]
            check(isinstance(result, dict) and set(result) == {"status", "detail", "evidence"},
                  "stored evaluation result is malformed")
            expanded.append({"obligation": finding.get("obligation"), **result})
        stored = {key: value for key, value in stored.items()
                  if key not in {"evaluation_encoding", "finding_results", "findings"}}
        stored["findings"] = expanded
    check(sha(raw) == output["evaluation"] and stored == report,
          "physical stdout differs from its CAS report")
    check(report["capture"] == capture and report["contract"] == contract_key
          and report["candidate"] == candidate and report["source_origin"] == "synthetic",
          "measurement report dependencies or source origin differ")
    findings = {finding["obligation"]: finding for finding in report["findings"]}
    check(len(findings) == len(report["findings"])
          and set(findings) == {o["id"] for o in contract["obligations"]}, "measurement finding inventory differs")
    required = {o["id"] for o in contract["obligations"] if o["required"] and o["evidence"] == "captured_reads"}
    check(required and all(findings[key]["status"] == "matched" for key in required)
          and all(f["status"] != "changed" for f in findings.values()),
          "measurement found Changed behavior or missing required captured reads")
    return {"evaluation": output["evaluation"], "required_captured_reads": len(required),
            "required_captured_reads_matched": len(required), "statuses": dict(Counter(f["status"] for f in findings.values())),
            "inventory_exact": True, "source_origin": "synthetic"}


class TransportEvidence(Evidence):
    """Performance request counts and hashes. Large JSON is not native proof."""
    def __init__(self, root, secret):
        super().__init__(root, secret)
        self.events = []

    def put(self, name, value, kind):
        if name in {"http", "native-binary-forward"}:
            event = {key: value[key] for key in ("method", "path", "status")}
            event["native_elapsed_ns"] = value["elapsed_ns"]
            event["inserted_rows"] = sum(len(action[2]) for action in value.get("request", [])
                if isinstance(action, list) and action and action[0] == "BulkAddRecord") if isinstance(value.get("request"), list) else 0
            self.events.append(event)
        value = dict(value)
        for key in ("body", "request", "native_response"):
            if key in value:
                raw = encoded(value[key])
                if len(raw) > 4096:
                    value[key] = {"json_bytes": len(raw), "json_sha256": sha(raw),
                                  "retention": "performance hash receipt, not complete native behavioral evidence"}
        return super().put(name, value, kind)

    def stats(self, offset=0):
        events = self.events[offset:]
        return {"requests": len(events), "errors": sum(not 200 <= item["status"] < 300 for item in events),
                "inserted_rows": sum(item["inserted_rows"] for item in events),
                "native_elapsed_ns": sum(item["native_elapsed_ns"] for item in events)}


class CompleteTrial:
    def __init__(self, args, files, build, base, token):
        self.args, self.files, self.build, self.base, self.token = args, files, build, base, token

    def command(self, arguments, relative, endpoint, *, checker=False):
        name = "checker" if checker else "cli"
        binary, digest = Path(self.build[name]), self.build[name + "_sha256"]
        check(sha(bounded_bytes(binary)) == digest, "pinned performance tool changed before command")
        argv = [str(binary), *map(str, arguments)]
        environment = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "LANG": "C.UTF-8",
                       "GRIST_URL": endpoint, "GRIST_API_KEY": self.token}
        result = measured_process(argv, environment, timeout=self.args.timeout)
        stdout, stderr = result.pop("stdout"), result.pop("stderr")
        try:
            parsed = json.loads(stdout)
        except (ValueError, UnicodeError):
            parsed = None
        receipt = self.files.put(relative, {**result, "argv": argv, "executable_sha256": digest,
            "environment_names": sorted(environment), "source_and_llm_credentials_supplied": False,
            "stdout": stdout.decode(errors="replace"), "stderr": stderr.decode(errors="replace"), "parsed": parsed})
        check(sha(bounded_bytes(binary)) == digest, "pinned performance tool changed during command")
        check(not result["timed_out"] and result["returncode"] in {0, 2} and isinstance(parsed, dict),
              "measured command failed; see " + str(relative))
        check(result["cli_rss_samples"] > 0 and result["cli_peak_rss_bytes"] > 0,
              "required post-exec CLI memory observation unavailable; see " + str(relative))
        return parsed, {**result, "receipt": receipt, "executable_sha256": digest,
            "stdout_bytes": len(stdout), "stderr_bytes": len(stderr)}

    def trial(self, size, fixture, label, repetition, excluded):
        check(shutil.disk_usage(self.files.root).free >= 1.5 * 1024 ** 3,
              "less than 1.5 GiB free before trial; no measurement started")
        tag = f"{size}/{'profile' if excluded else 'measured'}/{repetition}-{label}"
        directory = self.files.root / tag
        directory.mkdir(parents=True, mode=0o700)
        evidence = TransportEvidence(directory / "transport", self.token)
        client = Grist(self.base, self.token, self.args.workspace, evidence)
        client.preflight()
        run, capture, backup, restored = [directory / name for name in ("run", "capture", "backup", "restored")]
        result = {"tasks": size, "customers": size // 5, "build": label, "repetition": repetition,
            "excluded": excluded, "input_sha256": sha(bounded_bytes(fixture)), "status": "running", "phases": {},
            "boundaries": {"write": "unavailable in isolation; included in migration_with_embedded_check",
                           "check": "unavailable in isolation; included in migration_with_embedded_check",
                           "total": "capture import, assessment, migration plus embedded Checking, backup, fresh restore"}}
        self.files.put(tag + "/started.json", result)
        profile = cProfile.Profile() if excluded else None
        with TypedProxy(client, evidence) as proxy, ServerSample(self.args.server_binding["identity"]) as server_sample:
            try:
                if profile:
                    profile.enable()
                initial, began = len(evidence.events), time.perf_counter_ns()
                phases = result["phases"]
                _, phases["capture_import"] = self.command(["capture", "import", fixture, "--out", capture], tag + "/capture.json", proxy.url)
                assessed, phases["assessment"] = self.command(["assess", "--capture", capture, "--out", run], tag + "/assessment.json", proxy.url)
                check(assessed["assessment"]["ready"] is True, "equivalent supported workload assessment is blocked")
                migrate_start = len(evidence.events)
                migrated, phases["migration_with_embedded_check"] = self.command(["migrate", "--run", run,
                    "--grist-url", proxy.url, "--workspace", self.args.workspace], tag + "/migration.json", proxy.url)
                migration_http = evidence.stats(migrate_start)
                _, phases["backup"] = self.command(["backup", "--run", run, "--out", backup], tag + "/backup.json", proxy.url)
                _, phases["fresh_restore"] = self.command(["restore", "--backup", backup, "--out", restored,
                    "--grist-url", proxy.url, "--workspace", self.args.workspace], tag + "/restore.json", proxy.url)
                result["elapsed_ns"] = time.perf_counter_ns() - began
                if profile:
                    profile.disable()
                server_sample.finish()
                validate_server_sample(server_sample.result(), self.args.server_binding["identity"])
                result["timed_http"], result["migration_http"] = evidence.stats(initial), migration_http
                check(result["timed_http"]["errors"] == 0 and migration_http["inserted_rows"] == size + size // 5,
                      "errored or incomplete native work invalidates measurement")
                result["embedded_check"] = validate_report(run, migrated)
                api = API(proxy.url, self.token)
                for name, store in (("original", run), ("restored", restored)):
                    audit = LegacyAudit.audit(self, api, store, fixture, size)
                    result[name + "_audit"] = self.files.put(tag + "/" + name + "-all-row-audit.json", audit)
                    physical, physical_process = self.command(["--store", store, "--capture", store / "capture.ref",
                        "--candidate", store / "candidate.ref", "--contract", store / "contract.ref"],
                        tag + "/" + name + "-physical.json", proxy.url, checker=True)
                    result[name + "_physical"] = {"process": physical_process, "findings": validate_report(store, physical)}
                result["status"] = "passed"
            except Exception as error:
                if profile:
                    profile.disable()
                result.update(status="failed", error=str(error), error_type=type(error).__name__)
            finally:
                server_sample.finish()
                if profile:
                    profile.dump_stats(directory / "controller.pstats")
                    stream = io.StringIO()
                    pstats.Stats(profile, stream=stream).strip_dirs().sort_stats("cumulative").print_stats(40)
                    self.files.put(tag + "/controller-profile.json", {"scope": "Excluded Python controller; not Rust instruction attribution", "cumulative": stream.getvalue()})
                result["created_documents"] = sorted(proxy.documents)
                result["native_close"] = []
                for document in sorted(proxy.documents):
                    try:
                        client.request("POST", "api", "docs", document, "force-reload")
                        result["native_close"].append({"document": document, "closed": True})
                    except Exception as error:
                        result.update(status="failed", close_error=str(error))
                        result["native_close"].append({"document": document, "closed": False})
                result["transport_request_cap"] = 2000
                result["all_http"] = evidence.stats()
        result["server_process_sample"] = server_sample.result()
        try:
            validate_server_sample(result["server_process_sample"], self.args.server_binding["identity"])
        except RuntimeError as error:
            result.update(status="failed", resource_error=str(error))
        result["cli_peak_rss_bytes"] = max([p["cli_peak_rss_bytes"] for p in result["phases"].values()] or [0])
        result["cas_bytes"] = {name: sum(p.stat().st_size for p in (store / "objects").glob("*") if p.is_file())
                                for name, store in (("run", run), ("backup", backup), ("restored", restored))}
        result["journal_bytes"] = {name: sum(p.stat().st_size for p in store.glob("run.sqlite*") if p.is_file())
                                    for name, store in (("run", run), ("restored", restored))}
        result["timed_stdout_bytes"] = sum(p["stdout_bytes"] for p in result["phases"].values())
        result["timed_stderr_bytes"] = sum(p["stderr_bytes"] for p in result["phases"].values())
        self.files.put(tag + "/transport-index.json", evidence.entries)
        receipt = self.files.put(tag + "/result.json", result)
        return result, receipt


def summarize(root, review_path=None):
    root = Path(root)
    frozen, execution = read_json(root / "manifest.json"), read_json(root / "execution.json")
    check(execution["manifest_sha256"] == sha(bounded_bytes(root / "manifest.json")), "performance manifest binding differs")
    review, gaps, groups = read_json(review_path) if review_path else {}, [], {}
    for size in frozen["sizes"]:
        rows = [r for r in execution["trials"] if r["tasks"] == size]
        expected = [(True, 0, label) for label in BUILDS]
        if not frozen["profiles_only"]:
            expected += [(False, rep, label) for rep in range(1, frozen["repetitions"] + 1) for label in BUILDS]
        if [(r["excluded"], r["repetition"], r["build"]) for r in rows] != expected:
            gaps.append(f"{size}: incomplete interleaved order")
        profiles, profile_inputs, measured = {}, {}, {label: [] for label in BUILDS}
        for row in rows:
            path = root / row["result"]["path"]
            check(path.resolve().is_relative_to(root.resolve()) and sha(bounded_bytes(path)) == row["result"]["sha256"],
                  "trial result hash or path differs")
            result = read_json(path)
            build = frozen["builds"][row["build"]]
            check(result["input_sha256"] == frozen["inputs"][str(size)]["sha256"], "performance input differs")
            if (result["status"] != "passed" or result.get("timed_http", {}).get("errors") != 0
                    or tuple(result["phases"]) != tuple(sorted(PHASES))):
                gaps.append(f"{size}/{row['build']}: failed or incomplete work")
            for phase in result["phases"].values():
                check(phase["executable_sha256"] == build["cli_sha256"], "performance CLI pin differs")
                check(phase.get("cli_rss_samples", 0) > 0 and phase["cli_peak_rss_bytes"] > 0,
                      "post-exec CLI memory samples are required for measurement completeness")
            if result["status"] == "passed":
                validate_server_sample(result["server_process_sample"], frozen["server_binding"]["identity"])
                for name, store in (("original", "run"), ("restored", "restored")):
                    process = result[name + "_physical"]["process"]
                    receipt = process["receipt"]
                    receipt_path = root / receipt["path"]
                    check(receipt_path.resolve().is_relative_to(root.resolve())
                          and sha(bounded_bytes(receipt_path)) == receipt["sha256"], "physical performance receipt differs")
                    physical = read_json(receipt_path)
                    check(physical["executable_sha256"] == build["checker_sha256"]
                          and physical["returncode"] in {0, 2} and not physical["timed_out"]
                          and json.loads(physical["stdout"]) == physical["parsed"], "physical performance command differs")
                    validate_report(path.parent / store, physical["parsed"])
            if row["excluded"]:
                profiles[row["result"]["path"]] = row["result"]["sha256"]
                if result["status"] == "passed":
                    profile_inputs[row["result"]["path"]] = profile_evidence(result,
                        sha(bounded_bytes(path.parent / "controller-profile.json")))
            elif result["status"] == "passed":
                measured[row["build"]].append(result)
        record = review.get(str(size), {})
        if (record.get("profiles") != profiles or record.get("evidence") != profile_inputs
                or not record.get("limiter") or record.get("tuned") is not True
                or not record.get("source_paths") or not record.get("tuning_review")
                or not isinstance(record.get("attribution_gaps"), list)):
            gaps.append(f"{size}: limiter/tuning review must bind child CPU, native samples, request time and controller profile; source and attribution gaps required")
        for label, results in measured.items():
            if len(results) < 5:
                gaps.append(f"{size}/{label}: fewer than five measured pairs")
                continue
            def distribution(values):
                return {"median": statistics.median(values), "range": [min(values), max(values)]}
            groups[f"{size}/{label}"] = {"runs": len(results), "total_ns": distribution([r["elapsed_ns"] for r in results]),
                "stage_ns": {phase: distribution([r["phases"][phase]["elapsed_ns"] for r in results]) for phase in PHASES},
                "cli_peak_rss_bytes": distribution([r["cli_peak_rss_bytes"] for r in results]),
                "server_sampled_rss_bytes": distribution([r["server_process_sample"]["peak_summed_rss_bytes"] for r in results]),
                "stdout_bytes": distribution([r["timed_stdout_bytes"] for r in results]),
                "cas_bytes": {store: distribution([r["cas_bytes"][store] for r in results]) for store in ("run", "backup", "restored")},
                "journal_bytes": {store: distribution([r["journal_bytes"][store] for r in results]) for store in ("run", "restored")},
                "requests": distribution([r["timed_http"]["requests"] for r in results]),
                "timed_http_errors": sum(r["timed_http"]["errors"] for r in results)}
    return {"status": "inconclusive" if gaps else "measured", "gaps": gaps,
            "measurements": {} if gaps else groups, "limiter_review": review if not gaps else None,
            "boundaries": "Migration includes embedded Checking; isolated write/check time is unavailable",
            "resource_limits": "CLI RSS is sampled post-exec VmHWM, a lower bound through the last observation; wait4 lifetime RSS includes pre-exec launcher memory. Native server CPU/RSS is sampled every 100ms with short-lived attribution gaps.",
            "scope": "Equivalent generated v0 workloads, native Grist, same host and uncontrolled warm caches",
            "ranking": "No external ranking, native Notion performance or held-out generalization established"}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for label in BUILDS:
        p.add_argument("--" + label + "-cli", type=Path)
        p.add_argument("--" + label + "-checker", type=Path)
    p.add_argument("--out", type=Path)
    p.add_argument("--workspace", type=int)
    p.add_argument("--server-pid", type=int)
    p.add_argument("--owner-pid", type=int)
    p.add_argument("--lifecycle-session")
    p.add_argument("--target-build-id")
    p.add_argument("--sandbox", help="actual inspected native fixture sandbox, never inferred")
    p.add_argument("--sizes", default="100,1000,10000")
    p.add_argument("--repetitions", type=int, default=5)
    p.add_argument("--profiles-only", action="store_true")
    p.add_argument("--timeout", type=int, default=1800)
    p.add_argument("--summarize", type=Path)
    p.add_argument("--limiter-review", type=Path)
    args = p.parse_args()
    if args.summarize:
        result = summarize(args.summarize, args.limiter_review)
        print(json.dumps(result, sort_keys=True))
        return 0 if result["status"] == "measured" else 2
    check(args.out and not args.out.exists() and args.workspace and args.workspace > 0
          and args.target_build_id and args.sandbox, "fresh output, owned workspace and inspected native build/sandbox required")
    sizes = [int(value) for value in args.sizes.split(",")]
    check(sizes and len(sizes) == len(set(sizes)) and set(sizes) <= {100, 1000, 10000}, "unsupported workload")
    check(args.repetitions >= 5, "at least five interleaved pairs required; use --profiles-only for diagnostics")
    base, token = os.environ.get("GRIST_URL"), os.environ.get("GRIST_API_KEY")
    check(base and token, "destination runtime environment required")
    args.server_binding = owned_server(args, base)
    root = args.out.resolve()
    root.mkdir(parents=True, mode=0o700)
    files = Files(root, token)
    builds = {}
    for label in BUILDS:
        cli, checker = getattr(args, label + "_cli"), getattr(args, label + "_checker")
        check(cli and checker, "both immutable CLI/physical checker pairs required")
        builds[label] = {"cli": str(cli.resolve()), "checker": str(checker.resolve()),
                         "cli_sha256": sha(bounded_bytes(cli)), "checker_sha256": sha(bounded_bytes(checker))}
    inputs = {str(size): {"path": str(make_fixture(root / "inputs" / str(size), size).relative_to(root))} for size in sizes}
    for item in inputs.values():
        item["sha256"] = sha(bounded_bytes(root / item["path"]))
    harnesses = [Path(__file__), ROOT / "tools" / "perf_route.py", ROOT / "tools" / "perf_compare.py",
                 *sorted((ROOT / "benchmarks").glob("*.py")), *sorted((ROOT / "benchmarks" / "v1").glob("*.py"))]
    harness_hashes = {str(path.relative_to(ROOT)): sha(bounded_bytes(path)) for path in harnesses}
    frozen = {"format_version": 1, "builds": builds, "inputs": inputs, "sizes": sizes,
        "profiles_only": args.profiles_only, "repetitions": args.repetitions, "phases": PHASES,
        "target_build_id": args.target_build_id, "sandbox": args.sandbox, "workspace": args.workspace,
        "server_binding": args.server_binding,
        "host": host_snapshot(root), "platform": platform.platform(), "load_average": os.getloadavg(),
        "perf_event_paranoid": Path("/proc/sys/kernel/perf_event_paranoid").read_text().strip(),
        "rustc": subprocess.run(["rustc", "--version"], capture_output=True, text=True, check=True).stdout.strip(),
        "cache_policy": "Fresh documents and journals; generated source reused; uncontrolled warm OS/native caches",
        "harness_hashes": harness_hashes,
        "tuning": "Existing fixture server settings unchanged; no security or profiling privilege changes",
        "isolated_write_or_check": "unavailable; migrate command contains embedded Checking"}
    files.put("manifest.json", frozen)
    for path in harnesses:
        target = root / "harness" / path.relative_to(ROOT)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(bounded_bytes(path))
    execution = {"manifest_sha256": sha(bounded_bytes(root / "manifest.json")), "trials": []}
    for size in sizes:
        order = [(True, 0, label) for label in BUILDS]
        if not args.profiles_only:
            order += [(False, rep, label) for rep in range(1, args.repetitions + 1) for label in BUILDS]
        for excluded, rep, label in order:
            check(all(sha(bounded_bytes(ROOT / path)) == digest for path, digest in harness_hashes.items()), "performance implementation changed during execution")
            trial = CompleteTrial(args, files, builds[label], base, token)
            result, receipt = trial.trial(size, root / inputs[str(size)]["path"], label, rep, excluded)
            execution["trials"].append({"tasks": size, "build": label, "repetition": rep, "excluded": excluded, "result": receipt})
            files.put("execution.json", execution)
            if result["status"] != "passed":
                print(json.dumps({"status": "failed", "evidence": str(root), "failed_trial": receipt}))
                return 1
    result = summarize(root, args.limiter_review)
    files.put("summary.json", result)
    print(json.dumps({"status": "completed", "summary_status": result["status"], "evidence": str(root), "trials": len(execution["trials"])}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
