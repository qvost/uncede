"""Shared offline correctness gates for synthetic native performance trials."""
from collections import Counter
from evaluation_storage import expand_finding_dictionary
import json
from pathlib import Path


def validate_report(directory, output, expected_checker_sha256=None):
    """Bind both checker outputs to CAS and the complete frozen inventory."""
    from perf_route import check, object_ref, sha
    directory = Path(directory)
    capture, _ = object_ref(directory, "capture")
    contract_key, contract = object_ref(directory, "contract")
    candidate, _ = object_ref(directory, "candidate")
    digest, report = output["evaluation"], output["result"]
    check(isinstance(digest, str) and len(digest) == 64
          and all(c in "0123456789abcdef" for c in digest), "invalid evaluation digest")
    path = directory / "objects" / digest
    check(path.is_file() and not path.is_symlink() and path.stat().st_size <= 64 * 1024 * 1024,
          "evaluation must be a bounded regular CAS object")
    raw = path.read_bytes()
    try:
        stored = expand_finding_dictionary(json.loads(raw))
    except ValueError as error:
        check(False, str(error))
    check(sha(raw) == digest and stored == report, "physical stdout differs from its CAS report")
    check(report["capture"] == capture and report["contract"] == contract_key
          and report["candidate"] == candidate and report["source_origin"] == "synthetic",
          "measurement report dependencies or source origin differ")
    if expected_checker_sha256 is not None:
        check(report["checker_build"].endswith(" executable-sha256:" + expected_checker_sha256),
              "measurement checker build differs")
    findings = {finding["obligation"]: finding for finding in report["findings"]}
    obligations = {item["id"]: item for item in contract["obligations"]}
    check(len(findings) == len(report["findings"]) and len(obligations) == len(contract["obligations"])
          and set(findings) == set(obligations), "measurement finding inventory differs")
    required = {key for key, o in obligations.items() if o["required"] and o["evidence"] == "captured_reads"}
    check(required and all(findings[key]["status"] == "matched" for key in required)
          and all(f["status"] != "changed" for f in findings.values()),
          "measurement found Changed behavior or missing required captured reads")
    native = {key for key, o in obligations.items() if o["required"] and o["evidence"] == "native_trace"}
    check(not native or (report["verdict"] == "partial"
          and all(findings[key]["status"] == "unresolved" for key in native)),
          "synthetic measurement lost unresolved native evidence or its partial verdict")
    return {"evaluation": digest, "required_captured_reads": len(required),
            "required_captured_reads_matched": len(required),
            "statuses": dict(Counter(f["status"] for f in findings.values())),
            "inventory_exact": True, "source_origin": "synthetic",
            "finding_status_sha256": sha(json.dumps({k: f["status"] for k, f in findings.items()}, sort_keys=True).encode())}


def validate_trial_evidence(root, value, build, fixture):
    """Re-read receipts, checker CAS and native snapshots before publishing numbers."""
    from perf_route import CountProxy, Runner, check, object_ref, read_json, sha
    root, fixture = Path(root), Path(fixture)
    tag = f"{value['tasks']}/{'profile' if value['profiled_excluded'] else 'measured'}/{value['repetition']}-{value['system']}"
    directory = root / tag

    def receipt(reference, name):
        path = root / reference["path"]
        check(path.resolve().is_relative_to(root.resolve()) and path.resolve() == (directory / name).resolve(),
              "trial receipt path differs")
        check(sha(path.read_bytes()) == reference["sha256"], "trial evidence receipt changed")
        return read_json(path)

    expected = {"capture_import": "capture-command.json", "shared_assessment": "assess-command.json",
                "reconstruct_and_check" if value["system"] == "uncede" else "same_checker": "route-command.json"}
    check(set(value["phases"]) == set(expected) | ({"recipe_reconstruction"} if value["system"] != "uncede" else set()),
          "required timed phases are missing or unexpected")
    commands = {}
    for phase, name in expected.items():
        process = value["phases"][phase]
        check(process["executable_sha256"] == build["cli_sha256"], "timed executable binding differs")
        command = receipt(process["receipt"], name)
        check(command["executable_sha256"] == build["cli_sha256"] and command["argv"][0] == build["cli"]
              and command["exit_code"] == process["exit_code"] and command["exit_code"] in {0, 2}
              and command["elapsed_ns"] == process["elapsed_ns"] > 0
              and sha(command["stdout"].encode()) == process["stdout_sha256"], "timed command receipt differs")
        commands[phase] = json.loads(command["stdout"])
    check(commands["shared_assessment"]["assessment"]["ready"] is True, "assessment was not ready")
    embedded_phase = "reconstruct_and_check" if value["system"] == "uncede" else "same_checker"
    embedded = validate_report(directory / "run", commands[embedded_phase], build["cli_sha256"])
    process = value["standalone_checker"]
    physical = receipt(process["receipt"], "standalone-checker.json")
    check(process["executable_sha256"] == physical["executable_sha256"] == build["checker_sha256"]
          and physical["argv"][0] == build["checker"]
          and physical["exit_code"] == process["exit_code"] == value["standalone_checker_exit"]
          and process["exit_code"] in {0, 2}
          and sha(physical["stdout"].encode()) == process["stdout_sha256"], "standalone checker receipt differs")
    independent = validate_report(directory / "run", json.loads(physical["stdout"]), build["checker_sha256"])
    check(embedded["finding_status_sha256"] == independent["finding_status_sha256"],
          "embedded and standalone findings differ")
    check(value["timed_http"]["errors"] == 0
          and value["timed_http"]["inserted_rows"] == value["tasks"] + value["customers"]
          and value["elapsed_ns"] > 0, "timed work is incomplete")
    http = receipt(value["http"], "http.json")
    counter = CountProxy.__new__(CountProxy)
    count = value["timed_http"]["requests"]
    check(type(count) is int and 0 < count <= len(http), "timed HTTP prefix is missing")
    counter.entries = http[:count]
    check(counter.stats() == value["timed_http"], "timed HTTP accounting differs from retained events")
    audit = receipt(value["audit"], "all-row-audit.json")
    candidate = object_ref(directory / "run", "candidate")[1]
    tables = {t["destination_table"]: t["source_data_source"] for t in candidate["tables"]}

    class SavedNativeReads:
        def json(self, method, path):
            check(method == "GET", "offline audit must be read-only")
            tid, suffix = path.split("/tables/", 1)[1].split("/", 1)
            snapshot = audit["native_snapshots"][tables[tid]]
            return {"records": snapshot["rows"]} if suffix.startswith("records?") else {"columns": snapshot["columns"]}

    repeated = Runner.audit(None, SavedNativeReads(), directory / "run", fixture, value["tasks"])
    check(audit == repeated and audit["checked_fields"] > 0, "retained all-row audit differs")
    if value["system"] == "uncede":
        journals = [p for p in (directory / "run").glob("run.sqlite*") if p.is_file()]
        check((directory / "run/run.sqlite").is_file() and value["journal_bytes"] > 0
              and value["journal_bytes"] == sum(p.stat().st_size for p in journals), "durable run journal evidence is missing")
