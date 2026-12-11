#!/usr/bin/env python3
"""Fresh v1 restore and physical Checking under IP and original-project denial."""

from __future__ import annotations

import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.parse


def native_support(path):
    spec = importlib.util.spec_from_file_location("uncede_offline_transport", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def worker(config):
    from support import Evidence, Grist, encoded, file_sha, read_object
    def require(ok, reason):
        if not ok:
            raise ValueError(reason)
    package = Path(config["package"])
    native = native_support(package / "offline_destination.py")
    token = os.environ["GRIST_API_KEY"]
    evidence = Evidence(package / "worker", secret=token)
    require(set(os.environ) <= {"PATH", "LANG", "GRIST_API_KEY", "PWD"}, "unexpected isolated environment")
    hidden = {name: Path(name).exists() for name in config["withheld_paths"]}
    require(hidden and not any(hidden.values()), "original project or journal remains visible")
    netns = os.readlink("/proc/self/ns/net")
    def facts(*arguments):
        return json.loads(subprocess.run(["/usr/bin/ip", "-j", *arguments], capture_output=True,
                                        text=True, check=True).stdout)
    links, routes, routes6 = facts("link", "show"), facts("route", "show", "table", "all"), facts("-6", "route", "show", "table", "all")
    denied = False
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as connection:
        connection.settimeout(2)
        try:
            connection.connect(("1.1.1.1", 443))
        except OSError:
            denied = True
    require(netns != config["host_netns"] and {i["ifname"] for i in links} == {"lo"}
            and all(r.get("dev", "lo") == "lo" for r in routes + routes6) and denied,
            "source/LLM IP network denial is unestablished")
    evidence.put("isolation", {"network_namespace": netns, "host_network_namespace": config["host_netns"],
        "interfaces": links, "ipv4_routes": routes, "ipv6_routes": routes6,
        "external_tcp_denied": denied, "withheld_paths_exist": hidden,
        "environment_names": sorted(os.environ), "original_journal_visible": False,
        "fresh_restore_journals_exist": [(package / "worker" / side / "run.sqlite").exists()
                                          for side in ("candidate", "probe")]}, "isolation_receipt")
    def command(name, tool, arguments):
        binary, digest = package / tool, config["tools"][tool]
        require(file_sha(binary) == digest, "isolated executable changed")
        argv = [str(binary), *map(str, arguments)]
        result = subprocess.run(argv, cwd=package, env=dict(os.environ), stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=600, check=False)
        require(len(result.stdout) <= 16 * 1024 * 1024 and len(result.stderr) <= 1024 * 1024,
                "isolated command output exceeded bound")
        try:
            parsed = json.loads(result.stdout)
        except (ValueError, UnicodeError):
            parsed = None
        receipt = evidence.put(name, {"argv": argv, "executable_sha256": digest,
            "returncode": result.returncode, "stdout": result.stdout.decode(errors="replace"),
            "stderr": result.stderr.decode(errors="replace"), "parsed": parsed,
            "environment_names": sorted(os.environ), "source_api_access": False,
            "network_namespace": netns}, "candidate_report")
        require(file_sha(binary) == digest and result.returncode in ({0, 2} if tool == "checker" else {0})
                and isinstance(parsed, dict), "isolated command failed; retained evidence has no passing credit")
        return parsed, receipt
    bridge_evidence = native.Evidence(package / "namespace", token)
    with native.NamespaceBridge(config["socket"], bridge_evidence) as bridge:
        class ObservedGrist(Grist):
            def request(self, *arguments, **options):
                try:
                    return super().request(*arguments, **options)
                finally:
                    counter = package / "worker" / "observer-counters.json"
                    temporary = counter.with_suffix(".partial")
                    temporary.write_bytes(encoded({"requests": self.requests, "errors": self.errors,
                                                  "request_cap": 2000}) + b"\n")
                    temporary.replace(counter)
        client = ObservedGrist(bridge.url, token, config["workspace"], evidence)
        client.owner = config["owner"]
        members = []
        for side in ("candidate", "probe"):
            directory = package / "worker" / side
            result, _ = command(side + "-restore", "cli", ["restore", "--backup", package / "backup",
                "--out", directory, "--grist-url", bridge.url, "--workspace", config["workspace"]])
            reference = json.loads((directory / "candidate.ref").read_bytes())["digest"]
            candidate = read_object(directory, reference)
            require(candidate["destination"] == result["destination"], "restore identity differs")
            client.register(candidate["destination"]["document_id"])
            members.append({"directory": str(directory), "candidate": candidate, "digest": reference,
                            "before": client.snapshot(candidate["destination"]["document_id"])})
        require(members[0]["before"]["tables"] == members[1]["before"]["tables"], "restored pair tables differ")
        original = Path(members[0]["directory"])
        from evidence_integrity import bounded_bytes
        found, total = set(), 0
        for store in (original / "objects", Path(members[1]["directory"]) / "objects", package / "traces" / "objects"):
            for path in store.iterdir():
                if path.name in found:
                    continue
                require(len(found) < 2048 and total < 134217728
                        and re.fullmatch(r"[0-9a-f]{64}", path.name), "isolated shared CAS budget exceeded")
                raw = bounded_bytes(path, min(67108864, 134217728 - total))
                require(__import__("hashlib").sha256(raw).hexdigest() == path.name,
                        "isolated input object identity differs")
                found.add(path.name)
                total += len(raw)
                target = original / "objects" / path.name
                if not target.exists():
                    shutil.copyfile(path, target)
                else:
                    require(file_sha(target) == path.name, "isolated object conflicts")
        candidate = members[0]["candidate"]
        result, receipt = command("physical", "checker", ["--store", original,
            "--capture", candidate["capture"], "--contract", candidate["contract"],
            "--candidate", members[0]["digest"], "--probe-copy", members[1]["candidate"]["destination"]["document_id"],
            *[item for key in config["traces"] for item in ("--source-trace", key)]])
        require(read_object(original, result["evaluation"]) == result["result"], "isolated physical report CAS differs")
        after = client.snapshot(candidate["destination"]["document_id"])
        restored = client.snapshot(members[1]["candidate"]["destination"]["document_id"])
        require(members[0]["before"] == after and after["tables"] == restored["tables"],
                "isolated checker did not preserve candidate and restore scratch")
        evidence.put("result", {"status": "passed", "members": members, "after": after,
            "restored_probe": restored, "evaluation": result["evaluation"], "report": result["result"],
            "physical_receipt": receipt["path"], "network_namespace": netns,
            "observer_http_requests": client.requests, "observer_request_cap": 2000}, "offline_result")
    (package / "worker" / "index.json").write_bytes(encoded(evidence.entries) + b"\n")


def restore_bridge(native, run, package):
    """Construct the exact v1 host policy without starting a restore campaign."""
    from protocol import require
    class Bridge(native.HostBridge):
        def __init__(self):
            super().__init__(run.grist_url, run.client._token, package)
            self.requests, self.errors = 0, 0
            self.import_attempts = 0
            self.evidence.write("policy.json", {"workspace": run.workspace, "initial_document_allowlist": [],
                "maximum_imports": 2, "maximum_import_attempts": 2,
                "fixed_origin": run.grist_url, "external_origins_from_request": False,
                "redirects_followed": False, "request_cap": 2000})
        def admit(self, method, target):
            parsed = urllib.parse.urlsplit(target)
            require(target.startswith("/") and not target.startswith("//") and "%" not in target
                    and not parsed.scheme and not parsed.netloc and not parsed.fragment,
                    "isolated bridge requires literal origin-form paths")
            path, query = parsed.path, urllib.parse.parse_qsl(parsed.query, keep_blank_values=True)
            workspace = f"/api/workspaces/{run.workspace}"
            if method == "GET" and path in {"/api/profile/user", workspace, workspace + "/access"} and not query:
                return
            if method == "POST" and target == workspace + "/import":
                require(self.import_attempts < 2 and len(self.documents) < 2,
                        "isolated bridge refuses excess import attempts")
                return
            match = re.fullmatch(r"/api/docs/([A-Za-z0-9_-]+)(.*)", path)
            require(match and match[1] in self.documents, "isolated bridge rejected an unowned document")
            suffix = match[2]
            if method == "GET" and ((suffix in {"", "/access", "/states", "/tables"} and not query)
                    or re.fullmatch(r"/tables/[A-Za-z0-9_]+/(records|columns)", suffix)
                    and (sorted(query) in ([], [("hidden", "true")], [("cellFormat", "typed"), ("hidden", "true")])
                         or suffix.endswith("/records") and query == [("cellFormat", "typed")])):
                return
            require(not query and (method == "POST" and suffix == "/apply"
                    or method == "PATCH" and re.fullmatch(r"/tables/[A-Za-z0-9_]+/records", suffix)),
                    "isolated bridge rejected an undeclared method or route")
        def forward(self, method, path, payload, content_type):
            with self.lock:
                self.admit(method, path)
                require(self.requests < 2000, "isolated bridge request cap exhausted")
                self.requests += 1
                previous = set(self.documents)
                if method == "POST" and path == f"/api/workspaces/{run.workspace}/import":
                    self.import_attempts += 1
                    self.evidence.receipt("import-attempt", {"attempt": self.import_attempts,
                        "workspace": run.workspace, "request_path": path,
                        "request_body": native.body_record(payload),
                        "outcome": "Unknown before forwarding; capacity is never refunded"})
                try:
                    status, body, kind = super().forward(method, path, payload, content_type)
                    if method == "POST" and path == f"/api/workspaces/{run.workspace}/import" and 200 <= status < 300:
                        imported = json.loads(body)
                        document = imported.get("id") if isinstance(imported, dict) else None
                        require(isinstance(document, str) and re.fullmatch(r"[A-Za-z0-9_-]+", document)
                                and document not in previous, "isolated import returned an invalid identity")
                        require(self.documents in (previous, previous | {document}),
                                "isolated import changed unrelated registered identities")
                        # The historical transport registers workspace 4 itself.
                        if document not in self.documents:
                            self.documents.add(document)
                            self.evidence.write("documents.json", {"workspace": run.workspace,
                                "imported_documents": sorted(self.documents),
                                "registration_receipt": f"receipts/{self.evidence.sequence:04d}-native-http.json"})
                except Exception:
                    self.errors += 1
                    raise
                self.errors += int(not 200 <= status < 300)
                return status, body, kind
    return Bridge()


def restore_case(run, case):
    from evidence_integrity import BoundedCas, bounded_bytes
    from inputs import read_reference
    from native_campaign import Campaign, Evaluation, Member
    from protocol import require
    from support import ROOT, encoded, file_sha, read_object
    require(shutil.which("bwrap") and Path("/usr/bin/ip").is_file(), "isolated restore requires bwrap and iproute2")
    package = Path(tempfile.mkdtemp(prefix="uncede-v1-restore-"))
    package.chmod(0o700)
    backup = package / "backup"
    (backup / "objects").mkdir(parents=True, mode=0o700)
    pending = run.pending_restore
    cas = BoundedCas(run.root / Path(pending["closure"]).parent)
    for key in cas.closure([pending["backup"]]):
        (backup / "objects" / key).write_bytes(cas.read(key))
    (backup / "backup.ref").write_bytes(encoded({"format_version": 1, "kind": "backup", "digest": pending["backup"]}))
    source = run.sources[case["schema"]]
    source.copy_objects(package / "traces", source.graph)
    tools = {}
    sources = {"cli": run.cli, "checker": run.checker,
        "support.py": run.root / "helpers" / "support.py",
        "evidence_integrity.py": run.root / "helpers" / "evidence_integrity.py",
        "offline_destination.py": run.root / "helpers" / "offline_destination.py",
        "offline_v1.py": run.root / "helpers" / "v1" / "offline_v1.py"}
    for name, path in sources.items():
        shutil.copyfile(path, package / name)
        (package / name).chmod(0o500 if name in {"cli", "checker"} else 0o400)
        tools[name] = file_sha(package / name)
    native = native_support(package / "offline_destination.py")
    config = {"package": str(package), "workspace": run.workspace, "owner": run.client.owner,
        "socket": str(package / "grist-bridge.sock"), "host_netns": os.readlink("/proc/self/ns/net"),
        "withheld_paths": [str(ROOT / "Cargo.toml"), str(run.root),
                           str(run.root / "work" / "R01" / "candidate" / "run" / "run.sqlite")],
        "tools": tools, "traces": [key for key, _ in source.traces.values()]}
    (package / "config.json").write_bytes(encoded(config) + b"\n")
    argv = [shutil.which("bwrap"), "--die-with-parent", "--new-session", "--unshare-user", "--unshare-net", "--unshare-pid",
        "--ro-bind", "/", "/", "--proc", "/proc", "--dev", "/dev", "--tmpfs", str(ROOT),
        "--bind", str(package), str(package), "--ro-bind", str(backup), str(backup),
        "--chdir", str(package), sys.executable, "-B", str(package / "offline_v1.py"), str(package / "config.json")]
    host_requests, host_errors = run.client.requests, run.client.errors
    run.client.preflight()
    config["owner"] = run.client.owner
    (package / "config.json").write_bytes(encoded(config) + b"\n")
    run.evidence.put("R01-isolated-launch", {"argv": argv, "config": config,
        "environment_names": ["PATH", "LANG", "GRIST_API_KEY"], "retained_private_package": str(package)}, "egress_denial_policy")
    bridge, began = None, time.perf_counter_ns()
    try:
        with restore_bridge(native, run, package) as bridge:
            process = subprocess.run(argv, cwd=package,
                env={"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "GRIST_API_KEY": run.client._token},
                stdin=subprocess.DEVNULL, capture_output=True, timeout=1200, check=False)
            run.evidence.put("R01-isolated-process", {"argv": argv, "returncode": process.returncode,
                "stdout": process.stdout.decode(errors="replace"), "stderr": process.stderr.decode(errors="replace")}, "candidate_report")
            require(process.returncode == 0, "isolated restore failed; private package and receipts retained")
            worker_files = json.loads((package / "worker" / "index.json").read_bytes())
            result_entries = [item for item in worker_files if item["kind"] == "offline_result"]
            require(len(result_entries) == 1, "isolated result is absent or ambiguous")
            result = json.loads((package / "worker" / result_entries[0]["path"]).read_bytes())
            require(result["status"] == "passed" and len(bridge.documents) == 2
                    and bridge.import_attempts == 2 and bridge.errors == 0,
                    "isolated restore native calls failed or imported another scope")
        pair = Campaign(run, source, run.client, endpoint="http://127.0.0.1:1",
                        relative=Path("work") / "R01-restored", label="R01-restored")
        for member in result["members"]:
            run.client.register(member["candidate"]["destination"]["document_id"])
            run.created.append(member["candidate"]["destination"]["document_id"])
            pair.members.append(Member(Path(member["directory"]), member["candidate"], member["before"]))
        evaluation = result["evaluation"]
        outcome = Evaluation({"evaluation": (evaluation, result["report"])},
            [result["members"][1]["digest"], evaluation], [],
            {"physical_receipt": "offline/R01/worker/" + result["physical_receipt"],
             "probe_candidate": result["members"][1]["digest"], "isolation": "offline/R01/worker/" + next(
                 r["path"] for r in worker_files if r["kind"] == "isolation_receipt")})
        outcome = pair._validate_and_retain(outcome, result["members"][0]["digest"])
        run.complete_case(case, pair, outcome)
        run.rows[case["id"]]["roots"]["isolation_receipt"] = outcome.details["isolation"]
    finally:
        counters_path = package / "worker" / "observer-counters.json"
        counter_error = None
        try:
            namespace = json.loads(bounded_bytes(counters_path)) if counters_path.exists() else None
        except (OSError, ValueError) as error:
            namespace, counter_error = None, str(error)
        measurement = {"case": "R01-offline", "elapsed_ns": time.perf_counter_ns() - began,
            "observer_http_requests": (namespace["requests"] if namespace else 0) + run.client.requests - host_requests,
            "observer_http_errors": (namespace["errors"] if namespace else 0) + run.client.errors - host_errors,
            "observer_namespace_http_requests": namespace["requests"] if namespace else None,
            "observer_namespace_request_cap": 2000, "observer_counter_complete": namespace is not None,
            "observer_counter_read_error": counter_error,
            "observer_host_http_requests": run.client.requests - host_requests, "observer_host_request_cap": 2000,
            "forwarder_http_requests": bridge.requests if bridge else 0,
            "forwarder_http_errors": bridge.errors if bridge else 0, "forwarder_request_cap": 2000,
            "forwarder_import_attempts": bridge.import_attempts if bridge else 0,
            "forwarder_import_attempt_cap": 2,
            "import_outcome_scope": "Registered documents are known successful identities. Failed or ambiguous attempts may have unknown native side effects and never restore attempt capacity.",
            "forwarder_counter_complete": bridge is not None,
            "counter_scope": "Forwarder includes namespace CLI and observer traffic. Host observer calls are separate. Do not add overlapping totals. Observer total is a known lower bound if namespace counter is unavailable.",
            "created_documents": sorted(bridge.documents) if bridge else []}
        run.measurements.append(measurement)
        run.evidence.put("R01-offline-counters", measurement, "raw_measurements")
        for path in sorted(package.rglob("*.json")):
            if path.is_file() and not path.is_symlink() and not path.is_relative_to(backup):
                run.evidence.write(Path("offline") / "R01" / path.relative_to(package), bounded_bytes(path), "offline_raw_receipt")
        run.evidence.put("R01-package-retained", {"path": str(package), "credential_values_retained": False,
            "reason": "Keep all failed or successful restore bytes and namespace receipts; no runtime remains"}, "artifact_location")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("private worker requires exactly one config path")
    worker(json.loads(Path(sys.argv[1]).read_bytes()))
