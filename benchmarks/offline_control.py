"""Fresh O02 execution with the original project withheld from restoration.

This wrapper delegates IP denial and native operations to the pinned existing
offline tool. Its additional filesystem namespace hides the original project.
It never accepts an evidence directory from a previous execution.
"""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


MAX_FILES = 4096
MAX_BYTES = 128 * 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def inventory(directory):
    result, total = {}, 0
    for path in sorted(Path(directory).rglob("*")):
        require(not path.is_symlink(), "offline package cannot contain symlinks")
        if path.is_file():
            total += path.stat().st_size
            require(len(result) < MAX_FILES and total <= MAX_BYTES, "offline package exceeds bounded size")
            result[str(path.relative_to(directory))] = digest(path)
    return result


def isolation_command(bwrap, project, package, entry, config):
    project, package = Path(project).resolve(), Path(package).resolve()
    require(not package.is_relative_to(project), "private package must be outside the hidden project")
    require(project != Path("/") and len(project.parts) > 2, "refusing an unbounded filesystem mask")
    return [str(bwrap), "--die-with-parent", "--new-session", "--unshare-user", "--unshare-pid",
            "--ro-bind", "/", "/", "--proc", "/proc", "--dev", "/dev",
            "--tmpfs", str(project), "--bind", str(package), str(package),
            "--chdir", str(package), sys.executable, "-B", str(entry), "--namespace-entry", str(config)]


def namespace_entry(config_path):
    config = json.loads(Path(config_path).read_bytes())
    package = Path(config["package"])
    allowed = {"PATH", "LANG", "GRIST_API_KEY", "GRIST_URL", "PWD"}
    require(set(os.environ) <= allowed, "unexpected environment in clean filesystem namespace")
    facts = {path: Path(path).exists() for path in config["withheld_paths"]}
    require(facts and not any(facts.values()), "original project or recovery journal remains visible")
    old_journal = Path(config["original_journal"]).exists()
    new_journal = (package / "e/restored-run/run.sqlite").exists()
    require(not old_journal and not new_journal and not (package / "e").exists(),
            "old journal is visible or restore output already exists")
    require(not any("run.sqlite" in name or "run.lock" in name for name in inventory(package / "backup")),
            "portable package contains a recovery journal")
    require(inventory(package / "backup") == config["backup_files"], "private backup copy differs")
    for name, expected in config["tools"].items():
        require(digest(package / name) == expected, "pinned clean restore tool differs")
    before = {"withheld_paths_exist": facts, "portable_files": config["backup_files"],
              "environment_names": sorted(os.environ), "project_mount": config["project"],
              "original_journal_visible": old_journal, "new_restore_journal_exists": new_journal,
              "boundary": "The original project is hidden by a private tmpfs mount. Only the portable package and pinned executable/helper bytes were copied into this process namespace."}
    (package / "filesystem-denial.json").write_text(json.dumps(before, indent=2) + "\n")
    result = subprocess.run([sys.executable, "-B", str(package / "offline_destination.py"),
                             "--backup", str(package / "backup"), "--workspace", "4",
                             "--cli", str(package / "uncede"), "--out", str(package / "e")],
                            cwd=package, env=dict(os.environ), stdin=subprocess.DEVNULL,
                            capture_output=True, text=True, timeout=1000, check=False)
    token = os.environ.get("GRIST_API_KEY", "")
    def sanitized(value):
        return value.replace(token, "[REDACTED_RUNTIME_CREDENTIAL]") if token else value
    (package / "helper-process.json").write_text(json.dumps({"exit_code": result.returncode,
        "stdout": sanitized(result.stdout), "stderr": sanitized(result.stderr)}, indent=2) + "\n")
    return result.returncode


def admit_result(package, cli_sha, helper_sha):
    """Validate fresh retained mechanisms, without inventing behavioral answers."""
    package = Path(package)
    def load(name):
        return json.loads((package / name).read_bytes())
    filesystem = load("filesystem-denial.json")
    require(filesystem["withheld_paths_exist"] and not any(filesystem["withheld_paths_exist"].values()),
            "old input paths were not all withheld")
    require(filesystem["original_journal_visible"] is False, "original journal was visible")
    require(filesystem["new_restore_journal_exists"] is False, "restore output was not fresh")
    require(load("helper-process.json")["exit_code"] == 0, "fresh offline helper failed")
    result, worker = load("e/result.json"), load("e/namespace/result.json")
    require(result["status"] == worker["status"] == "passed", "offline workflow did not pass")
    document = result["document"]
    require(worker["document"] == document and worker["workspace"] == 4, "offline document binding differs")
    require(result["source_origin"] == worker["source_origin"] == "synthetic", "benchmark source provenance changed")
    run, policy, network = load("e/run.json"), load("e/host/policy.json"), load("e/namespace/network.json")
    require(run["cli_sha256"] == cli_sha and run["harness_sha256"] == helper_sha, "offline tools differ from pinned inputs")
    require(set(run["environment_names"]) == {"PATH", "LANG", "GRIST_API_KEY"}, "worker launch inherited extra environment")
    require(set(network["environment_names"]) <= {"PATH", "LANG", "GRIST_API_KEY", "PWD"}, "worker inherited extra environment")
    require(network["namespace"] != network["host_namespace"], "worker did not change network namespace")
    require({item["ifname"] for item in network["interfaces"]} == {"lo"}, "worker has an external interface")
    require(network["external_tcp_probe"]["failed"] is True, "actual external TCP probe was not denied")
    require(all(item.get("dev", "lo") == "lo" for item in network["ipv4_routes"] + network["ipv6_routes"]),
            "worker has an external route")
    require(policy["workspace"] == 4 and policy["initial_document_allowlist"] == []
            and policy["external_origins_from_request"] is False and policy["redirects_followed"] is False,
            "host bridge policy differs from fixed-origin policy")
    require(load("e/host/documents.json")["imported_documents"] == [document], "bridge admitted another document")
    require(load("e/host/bridge-closed.json")["socket_removed"] is True, "host bridge socket remains")
    require(load("e/namespace/bridge-closed.json")["loopback_socket_closed"] is True, "loopback bridge remains")
    for name in ("e/assertions.json", "e/namespace/assertions.json"):
        assertions = load(name)
        require(assertions and all(item["passed"] is True for item in assertions), "offline assertion failed")
    reload = load("e/namespace/reload.json")
    require(reload["document"] == document and len(reload["fresh_native_read_receipts"]) == 2,
            "native document reload is not bound to fresh reads")
    reload_receipt = load("e/namespace/" + reload["request_receipt"])
    require(reload_receipt["request"] == {"method": "POST", "path": f"/api/docs/{document}/force-reload", "body": None}
            and 200 <= reload_receipt["response"]["status"] < 300, "native reload request did not succeed")
    for name in reload["fresh_native_read_receipts"]:
        path = Path(name)
        require(not path.is_absolute() and ".." not in path.parts, "fresh read receipt escaped output")
        receipt = load("e/namespace/" + name)
        request = receipt["request"]
        require(request["method"] == "GET" and re.fullmatch(
            re.escape(f"/api/docs/{document}/tables/") + r"[A-Za-z0-9_]+/records\?hidden=true", request["path"])
            and 200 <= receipt["response"]["status"] < 300,
            "fresh record read after document reload did not succeed")
    forwarded_reload = []
    for path in sorted((package / "e/host/receipts").glob("*-native-http.json")):
        receipt = json.loads(path.read_bytes())
        if receipt["request"]["method"] == "POST" and receipt["request"]["path"] == f"/api/docs/{document}/force-reload":
            forwarded_reload.append(receipt)
    require(len(forwarded_reload) == 1 and 200 <= forwarded_reload[0]["response"]["status"] < 300,
            "actual fixed-origin native reload receipt missing")
    candidate_ref = load("e/restored-run/candidate.ref")
    require(candidate_ref.get("format_version") == 1 and candidate_ref.get("kind") == "candidate"
            and re.fullmatch(r"[0-9a-f]{64}", candidate_ref.get("digest", "")), "invalid restored candidate reference")
    candidate_path = package / "e/restored-run/objects" / candidate_ref["digest"]
    require(digest(candidate_path) == candidate_ref["digest"], "restored candidate is not sealed")
    candidate = json.loads(candidate_path.read_bytes())
    require(candidate["destination"]["document_id"] == document, "restored candidate document differs")
    reports = []
    for path in sorted((package / "e/namespace/receipts").glob("*-cli.json")):
        receipt = json.loads(path.read_bytes())
        if len(receipt["argv"]) > 1 and receipt["argv"][1] == "check":
            reports.append(receipt)
    require(len(reports) == 1 and reports[0]["exit_code"] == 2, "fresh captured-data check report missing")
    return {"document": document, "candidate": candidate, "check_receipt": reports[0],
            "filesystem": filesystem, "network": network, "policy": policy, "reload": reload,
            "boundary": "Only CLI/worker IP traffic is denied. The fixed native Grist server remains outside that namespace. force-reload reopens the document, not the server process."}


def execute(project, cli, backup, old_run, old_capture, base_url, token, evidence):
    """Perform one new isolated run and retain its sanitized JSON receipts."""
    bwrap = shutil.which("bwrap")
    require(bwrap and Path("/usr/bin/ip").is_file(), "O02 requires installed bwrap and iproute2")
    project, backup = Path(project).resolve(), Path(backup).resolve()
    helper = project / "tools/offline_destination.py"
    before, cli_sha, helper_sha = inventory(backup), digest(cli), digest(helper)
    require(not any("run.sqlite" in name or "run.lock" in name for name in before), "backup includes an old journal")
    with tempfile.TemporaryDirectory(prefix="uncede-bm-") as temporary:
        package = Path(temporary)
        shutil.copytree(backup, package / "backup")
        for source, name in ((cli, "uncede"), (helper, "offline_destination.py"), (Path(__file__), "offline_control.py")):
            shutil.copyfile(source, package / name)
        (package / "uncede").chmod(0o700)
        config = {"package": str(package), "project": str(project), "backup_files": before,
                  "original_journal": str(Path(old_run).resolve() / "run.sqlite"),
                  "withheld_paths": [str(Path(old_run).resolve()), str(Path(old_capture).resolve()),
                                     str(backup), str(project / "Cargo.toml")],
                  "tools": {name: digest(package / name) for name in ("uncede", "offline_destination.py", "offline_control.py")}}
        config_path = package / "config.json"
        config_path.write_text(json.dumps(config, indent=2) + "\n")
        command = isolation_command(bwrap, project, package, package / "offline_control.py", config_path)
        policy_receipt = evidence.put("clean-restore-filesystem-policy", {
            "argv": command, "configuration": config, "helper_sha256": helper_sha,
            "environment_names": ["PATH", "LANG", "GRIST_API_KEY", "GRIST_URL"],
            "source": "New execution only; no historical receipt directory accepted"}, "egress_denial_policy")
        process = subprocess.run(command, cwd=package, env={"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8",
            "GRIST_API_KEY": token, "GRIST_URL": base_url}, stdin=subprocess.DEVNULL,
            capture_output=True, text=True, timeout=1100, check=False)
        process_receipt = evidence.put("clean-restore-process", {"argv": command, "exit_code": process.returncode,
            "stdout": process.stdout, "stderr": process.stderr}, "clean_restore_log")
        receipts = [policy_receipt, process_receipt]
        for path in sorted(package.rglob("*.json")):
            if path.is_file() and not path.is_symlink() and not path.is_relative_to(package / "backup"):
                receipts.append(evidence.put("offline-raw", {"original_path": str(path.relative_to(package)),
                    "original_sha256": digest(path), "value": json.loads(path.read_bytes())}, "offline_raw_receipt"))
        require(process.returncode == 0, "fresh offline namespace process failed; see retained receipts")
        admitted = admit_result(package, cli_sha, helper_sha)
        require(inventory(backup) == before, "original portable backup changed")
        return admitted, receipts


if __name__ == "__main__":
    require(len(sys.argv) == 3 and sys.argv[1] == "--namespace-entry", "only the private namespace entry is executable")
    raise SystemExit(namespace_entry(Path(sys.argv[2])))
