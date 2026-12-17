#!/usr/bin/env python3
"""Run the offline edit proof across a managed native Grist backend restart.

Only the selected task-owned fixture is restarted. The IP-isolated worker and
its destination URL stay alive while the host bridge updates its fixed origin
from the newly verified fixture readiness record.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
import urllib.parse

import offline_destination as offline


def process_identity(pid):
    try:
        value = Path(f"/proc/{pid}/stat").read_text()
        return {"pid": pid, "start_ticks": int(value[value.rfind(")") + 2:].split()[19]),
                "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip()}
    except (FileNotFoundError, ProcessLookupError):
        return None


def group_members(groups):
    members = []
    for path in Path("/proc").iterdir():
        if not path.name.isdigit():
            continue
        try:
            value = (path / "stat").read_text()
            if int(value[value.rfind(")") + 2:].split()[2]) in groups:
                identity = process_identity(int(path.name))
                if identity:
                    members.append(identity)
        except (FileNotFoundError, ProcessLookupError):
            continue
    return members


class ManagedRestart:
    def __init__(self, runtime, session, owner, evidence):
        self.runtime, self.evidence = runtime, evidence
        self.command = ["fnm", "exec", "--using", "24", "--", "agent-server", "--worktree",
                        str(offline.ROOT), "--session", session, "--owner-pid", str(owner)]
        self.environment = {key: value for key, value in os.environ.items()
                            if key in {"PATH", "HOME", "XDG_RUNTIME_DIR", "XDG_STATE_HOME", "FNM_DIR",
                                       "FNM_MULTISHELL_PATH", "LANG"}}
        self.environment.update(PORTLESS_SYNC_HOSTS="0", PORTLESS_LAN="0")
        self.completed = False

    def call(self, label, arguments):
        result = subprocess.run([*self.command, *arguments], env=self.environment,
                                capture_output=True, text=True, timeout=120, check=False)
        receipt = self.evidence.receipt("managed-" + label, {"argv": [*self.command, *arguments],
            "exit_code": result.returncode, "stdout": result.stdout, "stderr": result.stderr})
        offline.require(result.returncode == 0, "managed lifecycle command failed; inspect " + receipt)
        return json.loads(result.stdout), receipt

    def __call__(self, bridge, document):
        offline.require(not self.completed, "only one backend restart is admitted")
        ready_path = self.runtime / "fixture-ready.json"
        before_ready = json.loads(ready_path.read_bytes())
        status, before_receipt = self.call("before", ["status"])
        records = [record for record in status.get("records", [])
                   if record.get("app_directory") == str(self.runtime)]
        offline.require(len(records) == 1, "managed fixture record is missing or ambiguous")
        before = records[0]
        offline.require(before.get("managed") is True and before.get("status") == "running",
                        "restart requires an already managed running fixture")
        offline.require(before.get("keep") is False, "restart refuses a retained preview")
        offline.require(before.get("owners") == [self.command[self.command.index("--session") + 1]],
                        "restart would affect another owner's fixture")
        supervisor = before["supervisor"]
        original = process_identity(supervisor["pid"])
        offline.require(original is not None and original["start_ticks"] == supervisor["start_ticks"],
                        "managed supervisor identity differs")
        members = group_members(set(before["process_groups"]))
        offline.require(members, "managed backend process groups could not be observed")
        snapshots = {}
        paths = [f"/api/docs/{document}/tables", f"/api/docs/{document}/states", f"/api/docs/{document}/access"]
        status, body, _ = offline.HostBridge.forward(bridge, "GET", paths[0], b"", "application/json")
        offline.require(status == 200, "cannot observe native tables before restart")
        tables = json.loads(body)["tables"]
        for table in tables:
            table_id = table["id"]
            offline.require(re.fullmatch(r"[A-Za-z0-9_]+", table_id), "unsafe native table identity")
            paths.extend([f"/api/docs/{document}/tables/{table_id}/columns?hidden=true",
                          f"/api/docs/{document}/tables/{table_id}/records?hidden=true"])
        for path in paths:
            status, body, _ = offline.HostBridge.forward(bridge, "GET", path, b"", "application/json")
            offline.require(status == 200, "native pre-restart observation failed")
            snapshots[path] = json.loads(body)
        _, release_receipt = self.call("release", ["release", "--app-dir", str(self.runtime)])
        offline.require(process_identity(original["pid"]) != original, "old managed supervisor is still running")
        offline.require(all(process_identity(item["pid"]) != item for item in members),
                        "an old managed backend process is still running")
        old = bridge.origin
        denied = None
        try:
            with socket.create_connection((old.hostname, old.port), timeout=2):
                pass
        except OSError as error:
            denied = {"type": type(error).__name__, "errno": error.errno}
        offline.require(denied is not None, "old native listener still accepts connections")
        self.evidence.write("backend-unavailable.json", {"old_supervisor_exited": True,
            "native_socket_refused": True, "error": denied, "old_origin": urllib.parse.urlunsplit(old)})
        started, start_receipt = self.call("start", ["start", "--app-dir", str(self.runtime), "--",
            "python3", str(self.runtime / "launch.py")])
        offline.require(started.get("action") == "started" and started.get("managed") is True,
                        "backend was not newly started")
        deadline = time.monotonic() + 60
        after_ready = None
        while time.monotonic() < deadline:
            try:
                candidate = json.loads(ready_path.read_bytes())
                if candidate["base_url"] != before_ready["base_url"] or ready_path.stat().st_mtime_ns > self.ready_before:
                    after_ready = candidate
                    break
            except (FileNotFoundError, ValueError):
                pass
            threading.Event().wait(0.1)
        offline.require(after_ready is not None, "new fixture readiness was not established")
        for key in ("named_url", "manifest", "owner"):
            offline.require(after_ready[key] == before_ready[key], "restarted fixture binding changed")
        offline.require(started["url"] == after_ready["named_url"], "managed named URL differs")
        fresh = urllib.parse.urlsplit(after_ready["base_url"])
        offline.require(fresh.scheme == "http" and fresh.hostname == "127.0.0.1" and fresh.port
                        and not fresh.username and not fresh.password
                        and not fresh.path and not fresh.query and not fresh.fragment,
                        "fresh fixture origin is not a bounded loopback origin")
        bridge.origin = fresh
        for path, expected in snapshots.items():
            status, body, _ = offline.HostBridge.forward(bridge, "GET", path, b"", "application/json")
            offline.require(status == 200 and json.loads(body) == expected,
                            "native data, schema, access or history changed across restart")
        self.completed = True
        self.evidence.write("restart.json", {"whole_managed_backend_process_restart": True,
            "document": document, "old_supervisor": original, "new_supervisor": started["supervisor"],
            "old_backend_processes": members, "all_old_backend_processes_exited": True,
            "old_listener_refused": True, "before_receipt": before_receipt,
            "release_receipt": release_receipt, "start_receipt": start_receipt,
            "old_origin": before_ready["base_url"], "new_origin": after_ready["base_url"],
            "named_url": after_ready["named_url"], "full_native_observations_equal": True,
            "observation_paths": paths, "server_network_isolation": False,
            "boundary": "Only the fixed host bridge origin changed after verified managed restart. The worker and CLI remain in their existing network namespace."})


class RestartBridge(offline.HostBridge):
    def __init__(self, base, token, output, restart, workspace=4):
        super().__init__(base, token, output, workspace)
        self.restart = restart

    def forward(self, method, path, payload, content_type):
        match = re.fullmatch(r"/api/docs/([A-Za-z0-9_-]+)/force-reload", path)
        if method == "POST" and match:
            self.restart.ready_before = (self.restart.runtime / "fixture-ready.json").stat().st_mtime_ns
            self.restart(self, match.group(1))
        return super().forward(method, path, payload, content_type)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--backup", type=Path, required=True)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--layout", type=Path)
    parser.add_argument("--workspace", type=int, required=True,
                        help="explicit authorized disposable fixture workspace ID")
    parser.add_argument("--session", required=True)
    parser.add_argument("--owner-pid", type=int, required=True)
    args = parser.parse_args()
    workspace = offline.validate_workspace(args.workspace)
    os.umask(0o077)
    output, backup, cli = args.out.resolve(), args.backup.resolve(), args.cli.resolve()
    runtime = offline.ROOT / ".uncede-work/runtime/grist"
    offline.require(not output.exists(), "--out must be fresh")
    offline.require(cli.is_file() and backup.is_dir(), "CLI and backup inputs must exist")
    offline.require(not output.is_relative_to(backup) and not backup.is_relative_to(output), "inputs and output overlap")
    offline.require(process_identity(args.owner_pid) is not None, "stable harness owner is not live")
    token, base = os.environ.get("GRIST_API_KEY", ""), os.environ.get("GRIST_URL", "")
    offline.require(token and base, "runtime Grist credential and origin required")
    offline.require(json.loads((runtime / "fixture-ready.json").read_bytes())["base_url"] == base,
                    "GRIST_URL differs from the selected managed fixture")
    layout, _ = offline.read_layout(args.layout) if args.layout else (dict(offline.DEFAULT_LAYOUT), None)
    output.mkdir(parents=True, mode=0o700)
    evidence = offline.Evidence(output, token)
    evidence.write("layout.json", layout)
    copied = output / "portable-backup"
    before = offline.files(backup)
    shutil.copytree(backup, copied)
    config = {"out": str(output), "backup": str(copied), "cli": str(cli),
              "socket": str(output / "grist-bridge.sock"), "host_netns": os.readlink("/proc/self/ns/net"),
              "layout_sha256": offline.sha((output / "layout.json").read_bytes()), "workspace": workspace}
    evidence.write("worker-config.json", config)
    environment = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "GRIST_API_KEY": token}
    command = [shutil.which("bwrap"), "--die-with-parent", "--new-session", "--unshare-user",
        "--unshare-net", "--unshare-pid", "--ro-bind", "/", "/", "--proc", "/proc", "--dev", "/dev",
        "--bind", str(output), str(output), "--ro-bind", str(copied), str(copied), "--chdir", str(output),
        sys.executable, "-B", str(offline.ROOT / "tools/offline_destination.py"),
        "--_worker-config", str(output / "worker-config.json")]
    evidence.write("run.json", {"argv": command, "cli_sha256": offline.sha(cli.read_bytes()),
        "harness_sha256": offline.sha(Path(__file__).read_bytes()),
        "worker_sha256": offline.sha(Path(offline.__file__).read_bytes()), "workspace": workspace,
        "environment_names": sorted(environment)})
    restart = ManagedRestart(runtime, args.session, args.owner_pid, evidence)
    try:
        with RestartBridge(base, token, output, restart, workspace) as bridge:
            result = subprocess.run(command, cwd=output, env=environment, capture_output=True,
                                    text=True, timeout=900, check=False)
            evidence.write("namespace-process.json", {"exit_code": result.returncode,
                "stdout": result.stdout, "stderr": result.stderr})
            offline.require(result.returncode == 0 and restart.completed, "offline worker or actual restart did not complete")
            worker = json.loads((output / "namespace/result.json").read_bytes())
            offline.require(bridge.documents == {worker["document"]}, "document admission differs")
        offline.require(offline.files(backup) == before == offline.files(copied), "portable backup changed")
        for path in (output / "namespace/assertions.json",):
            checks = json.loads(path.read_bytes())
            offline.require(checks and all(item["passed"] is True for item in checks), "offline edit assertion failed")
        evidence.write("result.json", {"status": "passed", "document": worker["document"],
            "whole_managed_backend_process_restart": True, "required_external_successes": 0,
            "source_origin": worker["source_origin"], "native_source_equivalence": "unverified",
            "boundary": "Worker/CLI IP denial only; native Grist and managed lifecycle remain on the host."})
        print(json.dumps({"status": "passed", "evidence": str(output), "document": worker["document"]}))
        return 0
    except Exception as error:
        evidence.write("result.json", {"status": "failed", "error_type": type(error).__name__, "message": str(error)})
        print(json.dumps({"status": "failed", "evidence": str(output), "error_type": type(error).__name__}))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
