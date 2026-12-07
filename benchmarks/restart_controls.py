"""Explicitly opted-in O01 execution with fresh native restart evidence."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import urllib.parse

from offline_control import inventory
from support import (ROOT, SOURCE_CUSTOMERS, SOURCE_SOUTH, SOURCE_TASK,
                     SOURCE_TASKS, Grist, file_sha, independent_state, read_json,
                     read_object, read_ref)


REQUIRED_WORKER_CHECKS = {
    "worker occupies a different network namespace", "only loopback interface exists",
    "external TCP connection is actually denied", "no nonloopback IPv4 or IPv6 routes",
    "embedded source data has matched checks", "native source edit equivalence stays unverified",
    "restored native destination recalculates Estimate 7 to 14",
    "restored task references the second duplicate-name customer",
    "native reference survives target rename", "referenced native row has the new title",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def local_origin(value):
    parsed = urllib.parse.urlsplit(value)
    require(parsed.scheme == "http" and parsed.hostname == "127.0.0.1" and parsed.port
        and parsed.path in {"", "/"} and not parsed.username and not parsed.password
        and not parsed.query and not parsed.fragment, "restart origin is not the fixed loopback fixture")
    return value.rstrip("/")


def restart_environment(base, token):
    allowed = {"PATH", "HOME", "XDG_RUNTIME_DIR", "XDG_STATE_HOME", "FNM_DIR", "FNM_MULTISHELL_PATH"}
    environment = {key: value for key, value in os.environ.items() if key in allowed}
    environment.update(PATH=environment.get("PATH", "/usr/bin:/bin"), LANG="C.UTF-8",
        GRIST_URL=base, GRIST_API_KEY=token)
    return environment


def process_key(value):
    require(isinstance(value, dict) and all(key in value for key in ("pid", "start_ticks", "boot_id")),
            "managed supervisor identity is incomplete")
    return value["pid"], value["start_ticks"], value["boot_id"]


def admit_restart(output, hashes, session, owner_pid, initial_ready):
    """Check a newly executed proof's raw receipts, not its summary claims."""
    output = Path(output)

    def load(name):
        path = Path(name)
        require(not path.is_absolute() and ".." not in path.parts, "restart receipt escaped fresh output")
        target = output / path
        require(target.is_file() and not target.is_symlink(), "restart receipt missing or symlinked")
        return read_json(target)

    result, worker = load("result.json"), load("namespace/result.json")
    require(result.get("status") == worker.get("status") == "passed", "fresh restart workflow did not pass")
    document = result.get("document")
    require(isinstance(document, str) and re.fullmatch(r"[A-Za-z0-9_-]+", document)
        and worker.get("document") == document and worker.get("workspace") == 4, "restart document binding differs")
    require(result.get("source_origin") == worker.get("source_origin") == "synthetic",
            "benchmark restart source provenance changed")
    require(result.get("whole_managed_backend_process_restart") is True
        and result.get("required_external_successes") == 0, "restart summary lacks required mechanism")
    launch, config = load("run.json"), load("worker-config.json")
    require(launch.get("cli_sha256") == hashes["cli"] and launch.get("harness_sha256") == hashes["harness"]
        and launch.get("worker_sha256") == hashes["worker"], "restart tools differ from pinned inputs")
    require(set(launch.get("environment_names", [])) == {"PATH", "LANG", "GRIST_API_KEY"},
            "worker launch environment contains unexpected access")
    require(load("namespace-process.json").get("exit_code") == 0, "isolated restart worker failed")
    network = load("namespace/network.json")
    require(set(network.get("environment_names", [])) <= {"PATH", "LANG", "GRIST_API_KEY", "PWD"},
            "worker environment contains unexpected access")
    require(network.get("namespace") and network.get("namespace") != network.get("host_namespace")
        and network.get("host_namespace") == config.get("host_netns"), "worker network namespace was not isolated")
    require({item.get("ifname") for item in network.get("interfaces", [])} == {"lo"}
        and all("UP" in item.get("flags", []) for item in network["interfaces"]), "worker has a nonloopback interface")
    probe = network.get("external_tcp_probe", {})
    require(probe.get("target") == "1.1.1.1:443" and probe.get("failed") is True
        and isinstance(probe.get("error"), dict), "actual external TCP denial is missing")
    require(all(item.get("dev", "lo") == "lo"
        for item in network.get("ipv4_routes", []) + network.get("ipv6_routes", [])), "worker has an external route")
    checks = load("namespace/assertions.json")
    require(isinstance(checks, list) and len(checks) == worker.get("assertions") == 34
        and all(item.get("passed") is True for item in checks)
        and REQUIRED_WORKER_CHECKS <= {item.get("name") for item in checks}, "all 34 required worker assertions were not retained")
    policy = load("host/policy.json")
    require(policy.get("workspace") == 4 and policy.get("initial_document_allowlist") == []
        and policy.get("external_origins_from_request") is False and policy.get("redirects_followed") is False
        and local_origin(policy.get("fixed_grist_origin", "")) == local_origin(initial_ready["base_url"]),
        "fixed-origin bridge policy changed")
    require(load("host/documents.json").get("imported_documents") == [document], "bridge admitted another document")
    require(load("host/bridge-closed.json").get("socket_removed") is True
        and load("namespace/bridge-closed.json").get("loopback_socket_closed") is True,
        "restart bridges were not closed")
    restart, unavailable = load("restart.json"), load("backend-unavailable.json")
    require(restart.get("document") == document and restart.get("whole_managed_backend_process_restart") is True,
            "full backend restart is not bound to this document")
    old, new = restart.get("old_supervisor"), restart.get("new_supervisor")
    require(process_key(old) != process_key(new), "managed supervisor did not change")
    require(restart.get("old_listener_refused") is True and unavailable.get("native_socket_refused") is True
        and unavailable.get("old_supervisor_exited") is True
        and unavailable.get("error", {}).get("type") == "ConnectionRefusedError",
        "old native listener refusal was not observed")
    require(local_origin(restart.get("old_origin", "")) == local_origin(initial_ready["base_url"])
        == local_origin(unavailable.get("old_origin", "")), "old native origin binding differs")
    new_origin = local_origin(restart.get("new_origin", ""))
    require(restart.get("named_url") == initial_ready["named_url"], "managed named origin changed")

    def managed(name):
        receipt = load(restart[name + "_receipt"])
        argv = receipt.get("argv", [])
        require("--session" in argv and argv[argv.index("--session") + 1] == session,
                "managed lifecycle session differs")
        require("--owner-pid" in argv and argv[argv.index("--owner-pid") + 1] == str(owner_pid),
                "managed lifecycle owner differs")
        require(receipt.get("exit_code") == 0, "managed lifecycle command did not pass")
        return json.loads(receipt["stdout"])

    before, released, started = managed("before"), managed("release"), managed("start")
    runtime = str(ROOT / ".uncede-work/runtime/grist")
    records = [item for item in before.get("records", []) if item.get("app_directory") == runtime]
    require(len(records) == 1 and records[0].get("managed") is True and records[0].get("status") == "running"
        and records[0].get("owners") == [session] and process_key(records[0].get("supervisor")) == process_key(old),
        "pre-restart managed owner or supervisor differs")
    require(released.get("action") == "stopped" and released.get("owners") == []
        and process_key(released.get("supervisor")) == process_key(old), "managed release did not stop the old supervisor")
    require(started.get("action") == "started" and started.get("managed") is True
        and started.get("status") == "running" and started.get("owners") == [session]
        and process_key(started.get("supervisor")) == process_key(new)
        and started.get("url") == initial_ready["named_url"], "managed start did not bind the new supervisor")
    native = [(path, read_json(path)) for path in sorted((output / "host/receipts").glob("*-native-http.json"))]
    reloads = [index for index, (_, value) in enumerate(native)
        if value.get("request", {}).get("method") == "POST"
        and value["request"].get("path") == f"/api/docs/{document}/force-reload"]
    require(len(reloads) == 1 and 200 <= native[reloads[0]][1]["response"]["status"] < 300,
            "fresh native restart trigger receipt missing")
    earlier = [value for _, value in native[:reloads[0]]]
    paths, observed = restart.get("observation_paths"), {}
    require(isinstance(paths, list) and len(paths) == len(set(paths)), "native observation path inventory differs")
    for path in paths:
        require(isinstance(path, str) and path.startswith(f"/api/docs/{document}/"), "native observation escaped its document")
        values = [value for value in earlier if value.get("request", {}).get("method") == "GET"
            and value["request"].get("path") == path]
        require(len(values) >= 2 and all(value.get("response", {}).get("status") == 200 for value in values[-2:])
            and values[-2]["response"]["body"]["json"] == values[-1]["response"]["body"]["json"],
            "bound native observations differ across restart")
        observed[path] = values[-1]["response"]["body"]["json"]
    tables = observed.get(f"/api/docs/{document}/tables", {}).get("tables")
    require(isinstance(tables, list) and tables, "native observation inventory lacks tables")
    required_paths = {f"/api/docs/{document}/" + name for name in ("tables", "states", "access")}
    for table in tables:
        tid = table.get("id")
        require(isinstance(tid, str) and re.fullmatch(r"[A-Za-z0-9_]+", tid), "unsafe native table identity")
        required_paths.update(f"/api/docs/{document}/tables/{tid}/{part}?hidden=true" for part in ("columns", "records"))
    require(set(paths) == required_paths and restart.get("full_native_observations_equal") is True,
            "native observation inventory does not cover all data, schema, access and history")
    candidate = read_ref(output / "restored-run", "candidate")
    require(candidate.get("destination", {}).get("document_id") == document, "sealed restored candidate identity differs")
    mappings = {table["source_data_source"]: table for table in candidate.get("tables", [])}
    customers, tasks = mappings[SOURCE_CUSTOMERS], mappings[SOURCE_TASKS]
    task_columns = {item["source_property"]: item["destination_column"] for item in tasks["properties"]}
    customer_columns = {item["source_property"]: item["destination_column"] for item in customers["properties"]}
    task_id = next(item["destination_row"] for item in tasks["rows"] if item["source_record"] == SOURCE_TASK)
    target_id = next(item["destination_row"] for item in customers["rows"] if item["source_record"] == SOURCE_SOUTH)
    loopback = [read_json(path) for path in sorted((output / "namespace/receipts").glob("*-loopback-http.json"))]

    def final_rows(table):
        path = f"/api/docs/{document}/tables/{table}/records?hidden=true"
        receipts = [item for item in loopback if item.get("request", {}).get("method") == "GET"
            and item["request"].get("path") == path]
        require(receipts and receipts[-1].get("response", {}).get("status") == 200,
                "final native worker read is missing")
        body = receipts[-1]["response"]["body"]["json"]
        corroboration = [value for _, value in native if value.get("request", {}).get("method") == "GET"
            and value["request"].get("path") == path]
        require(corroboration and corroboration[-1]["response"]["status"] == 200
            and corroboration[-1]["response"]["body"]["json"] == body,
            "worker final read differs from actual fixed-origin native receipt")
        return {item["id"]: item["fields"] for item in body["records"]}

    actual_task = final_rows(tasks["destination_table"])[task_id]
    actual_target = final_rows(customers["destination_table"])[target_id]
    require(type(actual_task.get(task_columns["estM"])) in (int, float) and actual_task[task_columns["estM"]] == 7
        and type(actual_task.get(task_columns["calc"])) in (int, float) and actual_task[task_columns["calc"]] == 14
        and actual_task.get(task_columns["cust"]) == target_id
        and actual_target.get(customer_columns["title"]) == "Offline restored customer",
        "actual native edit receipts do not show the correct reference and 7 to 14")
    reports = [read_json(path) for path in sorted((output / "namespace/receipts").glob("*-cli.json"))
        if read_json(path).get("argv", [None, None])[1:2] == ["check"]]
    require(len(reports) == 1 and reports[0].get("exit_code") == 2
        and reports[0].get("network_namespace") == network["namespace"], "fresh captured-data check receipt missing")
    report = json.loads(reports[0]["stdout"])
    evaluation = report.get("result", {})
    snapshots = [item for item in evaluation.get("findings", []) if item.get("obligation", "").startswith("snapshot:")]
    require(evaluation.get("source_origin") == "synthetic" and evaluation.get("verdict") == "partial"
        and snapshots and all(item.get("status") == "matched" for item in snapshots),
        "captured-data report does not match its declared limited scope")
    return {"document": document, "new_origin": new_origin, "candidate": candidate,
        "check_receipt": reports[0], "restart": restart, "network": network,
        "policy": policy, "worker_assertions": checks}


def refreshed_origin(run, initial_ready):
    """Return a verified live origin even when admission fails after a restart."""
    ready = read_json(ROOT / ".uncede-work/runtime/grist/fixture-ready.json")
    require(all(ready.get(key) == initial_ready.get(key) for key in ("named_url", "owner", "manifest")),
            "restarted fixture identity differs")
    origin = local_origin(ready["base_url"])
    observer = Grist(origin, run.client._token, run.workspace, run.evidence)
    profile = observer.request("GET", "api", "profile", "user")
    require(profile.get("id") == run.client.owner and profile.get("anonymous") is not True,
            "fresh origin owner differs")
    return origin, observer


def collect(run, session, owner_pid):
    ready = read_json(ROOT / ".uncede-work/runtime/grist/fixture-ready.json")
    require(local_origin(ready["base_url"]) == local_origin(run.grist_url), "runner native origin is stale before restart")
    backup = run.root / "offline-portable-backup"
    receipts = []
    if not backup.exists():
        _, receipt, _ = run.cli_run("O01-backup", ["backup", "--run", run.run_directory, "--out", backup], native=True)
        receipts.append(receipt)
    original = read_ref(run.run_directory, "candidate")
    manifest = read_ref(backup, "backup")
    require(read_object(backup, manifest["candidate"]) == original, "restart backup is bound to another candidate")
    source_files = {"cli": Path(run.cli), "harness": ROOT / "tools/offline_restart.py",
        "worker": ROOT / "tools/offline_destination.py", "collector": Path(__file__),
        "offline_inventory": ROOT / "benchmarks/offline_control.py"}
    hashes, before = {key: file_sha(path) for key, path in source_files.items()}, inventory(backup)
    for key, path in source_files.items():
        if key != "cli":
            receipts.append(run.evidence.write(Path("tool/O01") / path.name, path.read_bytes(), "benchmark_implementation"))
    receipts.append(run.evidence.put("O01-pinned-inputs", {"sha256": hashes, "backup_files": before,
        "original_candidate": original, "backup_manifest": manifest,
        "execution_policy": "Fresh temporary output only. No historical proof path is accepted."}, "backup_manifest"))
    with tempfile.TemporaryDirectory(prefix="o1-", dir=ROOT / ".uncede-work") as temporary:
        output = Path(temporary) / "e"
        require(len(os.fsencode(output / "grist-bridge.sock")) < 104, "restart proof Unix socket path exceeds bound")
        environment = restart_environment(run.grist_url, run.client._token)
        command = [sys.executable, "-B", str(source_files["harness"]), "--backup", str(backup.resolve()),
            "--cli", str(Path(run.cli).resolve()), "--out", str(output), "--session", session, "--owner-pid", str(owner_pid)]
        began = time.perf_counter_ns()
        process, timeout = None, None
        try:
            process = subprocess.run(command, cwd=ROOT, env=environment, stdin=subprocess.DEVNULL,
                capture_output=True, text=True, timeout=1100, check=False)
        except subprocess.TimeoutExpired as error:
            timeout = {"seconds": 1100,
                "stdout": error.stdout.decode(errors="replace") if isinstance(error.stdout, bytes) else error.stdout,
                "stderr": error.stderr.decode(errors="replace") if isinstance(error.stderr, bytes) else error.stderr}
        receipts.append(run.evidence.put("O01-native-process", {"argv": command,
            "exit_code": process.returncode if process else None,
            "stdout": process.stdout if process else None, "stderr": process.stderr if process else None,
            "timeout": timeout, "environment_names": sorted(environment),
            "elapsed_ns": time.perf_counter_ns() - began}, "candidate_report"))
        for path in sorted(output.rglob("*.json")):
            if path.is_file() and not path.is_relative_to(output / "portable-backup") and not path.is_relative_to(output / "restored-run"):
                require(not path.is_symlink(), "restart output contains a symlink")
                receipts.append(run.evidence.put("O01-fresh-raw", {"original_path": str(path.relative_to(output)),
                    "original_sha256": file_sha(path), "value": read_json(path)}, "restart_raw_receipt"))
        # The actual backend may already have changed even if the tool failed.
        run.restart_new_origin, observer = refreshed_origin(run, ready)
        require(process is not None and process.returncode == 0, "fresh full-restart helper failed or timed out; see retained receipts")
        require(hashes == {key: file_sha(path) for key, path in source_files.items()}, "pinned restart implementation changed during execution")
        require(inventory(backup) == before == inventory(output / "portable-backup"), "portable restart backup changed")
        admitted = admit_restart(output, hashes, session, owner_pid, ready)
        require(admitted["new_origin"] == run.restart_new_origin, "actual fresh native origin differs from admitted restart")
        candidate = admitted["candidate"]
        require(candidate["destination"]["document_id"] != original["destination"]["document_id"]
            and candidate["run_id"] != original["run_id"], "restart restore reused the original document or journal identity")
        require(all(candidate[key] == original[key] for key in ("capture", "contract", "plan")), "restored source dependencies changed")
        require(read_ref(run.run_directory, "candidate") == original, "original candidate or its bound endpoint changed")
        observer.owner, observer.initial_documents = run.client.owner, set(run.client.initial_documents)
        observer.register(admitted["document"])
        snapshot = observer.snapshot(admitted["document"])
        state, _ = independent_state(snapshot)
        require(state["task"]["customer_code"] == "south" and state["task"]["customer_name"] == "Offline restored customer"
            and type(state["task"]["estimate"]) in (int, float) and state["task"]["estimate"] == 7
            and type(state["task"]["double"]) in (int, float) and state["task"]["double"] == 14,
            "actual native edits did not retain the south identity and recalculate 7 to 14")
        run.created.append(admitted["document"])
        run.client.owned.add(admitted["document"])
        receipts.extend([
            run.evidence.put("O01-network-policy", {"policy": admitted["policy"], "pinned_inputs": hashes,
                "boundary": "CLI and worker IP denial only. Native Grist and managed lifecycle remain on the host."}, "egress_denial_policy"),
            run.evidence.put("O01-network-denial", admitted["network"], "egress_attempt_log"),
            run.evidence.put("O01-native-restart-and-edits", {"restart": admitted["restart"], "snapshot": snapshot,
                "adapted_state": state, "candidate": candidate, "worker_assertions": admitted["worker_assertions"],
                "source_origin": "synthetic", "native_source_equivalence": "unverified"}, "native_destination_trace"),
            run.evidence.put("O01-captured-data-report", admitted["check_receipt"], "candidate_report")])
        return {"state": state, "effects": {"required_external_successes": 0}}, receipts


def execute(run, session=None, owner_pid=None):
    """Run last for Uncede. Return the fresh origin for subsequent baseline runs."""
    if run.name != "uncede" or run.client is None or run.workspace != 4:
        return None
    if session is None or owner_pid is None:
        run.rows["O01"]["reason"] = "Full backend restart requires explicit session and stable owner PID opt-in. No restart was attempted."
        return None
    require(isinstance(session, str) and session and type(owner_pid) is int and owner_pid > 1,
            "restart requires explicit nonempty session and stable owner PID")
    began, start = time.perf_counter_ns(), len(run.evidence.entries)
    try:
        observations, receipts = collect(run, session, owner_pid)
        run.set_case("O01", observations, receipts, time.perf_counter_ns() - began)
    except Exception as error:
        message = run.evidence.safe(str(error))
        failure = run.evidence.put("O01-restart-error", {"error": message,
            "restart_new_origin": getattr(run, "restart_new_origin", None)}, "runner_error")
        run.rows["O01"] = {"id": "O01", "status": "unavailable", "observations": {},
            "evidence": run.evidence.entries[start:] or [failure], "elapsed_ns": time.perf_counter_ns() - began,
            "reason": "Fresh full-restart evidence was not admitted. " + message, "errors": [message]}
    return getattr(run, "restart_new_origin", None)
