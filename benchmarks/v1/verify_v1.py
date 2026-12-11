#!/usr/bin/env python3
"""Offline v1 verification. Derive reachable edges independently of the producer."""

from __future__ import annotations

import argparse
import copy
import json
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from evidence_integrity import bounded_bytes
from inputs import SourceInputs
from protocol import PROFILE, admitted_ids, load_json, manifest, require
from support import encoded, file_sha, sha


def declared_edges(value):
    """Separate verifier implementation. Never call the producer edge enumerator."""
    if not isinstance(value, dict):
        return set()
    kind = value.get("kind")
    if kind == "destination_observation":
        require(type(value.get("format_version")) is int
                and value["format_version"] == 1
                and isinstance(value.get("receipts"), list),
                "destination observation artifact is malformed")
        require(all(isinstance(key, str) and re.fullmatch(r"[0-9a-f]{64}", key)
                    for key in value["receipts"]),
                "destination observation receipt identity is invalid")
    if value.get("format_version") != 1 and kind not in {
            "stale_probe_native_request", "stale_probe_state_binding"}:
        return set()
    result = {value[k] for k in ["capture", "contract", "candidate", "plan", "parent"]
              if isinstance(value.get(k), str)}
    for receipt in value.get("observations", []):
        result.add(receipt["response"]["body"])
    finding_results = value.get("finding_results", []) if value.get("evaluation_encoding") == "finding_dictionary_v1" else []
    if value.get("evaluation_encoding") == "finding_dictionary_v1":
        require(isinstance(finding_results, list), "normalized evaluation result dictionary is malformed")
    for finding in value.get("findings", []):
        if "evidence" in finding:
            result.update(finding["evidence"])
        else:
            index = finding.get("result")
            require(isinstance(index, int) and 0 <= index < len(finding_results),
                    "normalized evaluation result index is invalid")
            evidence = finding_results[index].get("evidence")
            require(isinstance(evidence, list), "normalized evaluation result evidence is malformed")
            result.update(evidence)
    tables = value.get("tables", [])
    if isinstance(tables, list):
        for table in tables:
            mapping = table["mapping"] if "mapping" in table else table
            for column in mapping.get("properties", []):
                disposition = column.get("disposition", {})
                if disposition.get("type") == "archived":
                    result.add(disposition["blob"])
    if "document_blob" in value:
        result.add(value["document_blob"])
        result.update(value["evidence_roots"])
    if kind == "destination_observation":
        result.update(value["receipts"])
    if kind in {"grist_read", "grist_disposable_edit", "stale_probe_native_request"}:
        result.add(value["body"])
    if kind == "destination_probe_trace":
        result.update(value["receipts"])
    if kind == "stale_probe_state_binding":
        result.update(value[k] for k in ["source_trace", "positive_evaluation", "positive_destination_probe"])
        result.update(value["native_requests"])
    require(all(isinstance(k, str) and re.fullmatch(r"[0-9a-f]{64}", k) for k in result),
            "invalid reachable content identity")
    return result


class Portable:
    def __init__(self, root, *, index_name="index.json"):
        self.root = Path(root).resolve()
        require(index_name in {"index.json", "native-index.json"}, "unknown campaign index")
        self.index_raw = bounded_bytes(self.root / index_name, 16 * 1024 * 1024)
        self.index_digest = sha(self.index_raw)
        entries = json.loads(self.index_raw)
        require(isinstance(entries, list) and len(entries) <= 100000, "invalid retained index")
        self.files, self.total = {}, 0
        for entry in entries:
            name = entry["path"]
            require(name not in self.files, "duplicate indexed path")
            path = self.path(name)
            remaining = 256 * 1024 * 1024 - self.total
            require(remaining > 0, "retained campaign exceeds byte bound")
            raw = bounded_bytes(path, min(64 * 1024 * 1024, remaining))
            require(sha(raw) == entry["sha256"], "indexed bytes changed or disappeared")
            self.total += len(raw)
            self.files[name] = entry

    def path(self, relative):
        path = Path(relative)
        require(not path.is_absolute() and path.parts and ".." not in path.parts,
                "retained path escapes its campaign")
        actual = self.root / path
        require(actual.resolve().is_relative_to(self.root)
                and not any((self.root / Path(*path.parts[:i])).is_symlink()
                            for i in range(1, len(path.parts) + 1)), "indirect retained path")
        return actual

    def raw(self, relative):
        require(str(relative) in self.files, "required file is absent from retained index")
        raw = bounded_bytes(self.path(relative))
        require(sha(raw) == self.files[str(relative)]["sha256"], "required evidence changed after inventory")
        return raw

    def value(self, relative):
        return json.loads(self.raw(relative))

    def closure(self, relative, roots):
        """Start from required roots, not the producer's object list."""
        index = self.value(Path(relative) / "index.json")
        require(index["roots"] == roots, "closure roots differ from required evidence")
        pending, found, total = list(roots), {}, 0
        while pending:
            key = pending.pop()
            if key in found:
                continue
            require(isinstance(key, str) and re.fullmatch(r"[0-9a-f]{64}", key)
                    and len(found) < 2048, "closure exceeds object or identity bound")
            relative_object = str(Path(relative) / key)
            require(relative_object in self.files, "reachable object was omitted from the retained index")
            metadata = self.path(relative_object).stat()
            require(metadata.st_size <= min(67108864, 134217728 - total), "closure exceeds pre-read byte budget")
            raw = self.raw(relative_object)
            require(sha(raw) == key, "reachable object digest differs")
            total += len(raw)
            try:
                value = json.loads(raw)
            except (ValueError, UnicodeError):
                value = None
            edges = declared_edges(value)
            found[key] = sorted(edges)
            pending.extend(edges)
        require(index["dependencies"] == found and index["distinct_objects"] == len(found)
                and index["bytes"] == total, "producer closure differs from independent traversal")
        expected = {str(Path(relative) / k): k for k in found}
        require({f["path"]: f["sha256"] for f in index["objects"]} == expected
                and len(index["objects"]) == len(expected), "closure object inventory differs")
        return {"objects": len(found), "bytes": total}

    def object(self, relative, key):
        raw = self.raw(Path(relative) / key)
        require(sha(raw) == key, "object identity mismatch")
        return json.loads(raw)


def expanded_findings(report):
    if report.get("evaluation_encoding") != "finding_dictionary_v1":
        return report.get("findings", [])
    results = report.get("finding_results")
    require(isinstance(results, list), "normalized evaluation result dictionary is malformed")
    expanded = []
    for item in report.get("findings", []):
        index = item.get("result")
        require(isinstance(index, int) and 0 <= index < len(results),
                "normalized evaluation result index is invalid")
        result = results[index]
        require(isinstance(result, dict) and set(result) == {"status", "detail", "evidence"},
                "normalized evaluation result is malformed")
        expanded.append({"obligation": item.get("obligation"), **result})
    return expanded


def report_findings(report, candidate, candidate_key, contract):
    require(report["candidate"] == candidate_key and report["capture"] == candidate["capture"]
            and report["contract"] == candidate["contract"]
            and report["destination"] == candidate["destination"]
            and report.get("behavior_profile") == PROFILE, "evaluation dependencies differ")
    expanded = expanded_findings(report)
    findings = {f["obligation"]: f for f in expanded}
    require(len(findings) == len(expanded)
            and set(findings) == {o["id"] for o in contract["obligations"]}, "finding inventory differs")
    return {key: finding["status"] for key, finding in findings.items()}


def physical_findings(report, scored, candidate, candidate_key, contract, required, *, stale):
    actual = report_findings(report, candidate, candidate_key, contract)
    if stale:
        require(all(actual.get(key) == status for key, status in required.items()),
                "physical positive report lacks required healthy findings")
    else:
        require(actual == scored, "physical report differs from scored findings")
    return actual


def backup_roots(portable, pending, source, cli_digest):
    summary = portable.closure(pending["closure"], [pending["backup"]])
    backup = portable.object(pending["closure"], pending["backup"])
    candidate = portable.object(pending["closure"], backup["candidate"])
    contract = portable.object(pending["closure"], candidate["contract"])
    require(candidate["capture"] == source.capture and candidate["contract"] == source.contract_key
            and contract["capture"] == source.capture and contract.get("behavior_profile") == PROFILE
            and len(backup["evidence_roots"]) == 4
            and {candidate["capture"], candidate["contract"], candidate["plan"]} <= set(backup["evidence_roots"]),
            "backup source candidate, contract/profile or product evidence roots differ")
    receipt = portable.value(pending["backup_receipt"])
    require(receipt["returncode"] == 0 and receipt["executable_sha256"] == cli_digest
            and receipt["parsed"]["backup"] == pending["backup"], "backup execution receipt differs")
    download = portable.value(pending["download_receipt"])
    blob = portable.raw(Path(pending["closure"]) / backup["document_blob"])
    require(download["method"] == "GET" and download["path"]
                == f"/api/docs/{candidate['destination']['document_id']}/download"
            and 200 <= download["status"] < 300
            and download["response_sha256"] == backup["document_blob"]
            and portable.raw(download["response"]["path"]) == blob
            and blob.startswith(b"SQLite format 3\0"), "native backup download or SQLite bytes differ")
    return summary, candidate


def validate_source_view(portable, closure, source, case, dependencies):
    """Derive the one allowed missing-evidence mutation independently of its author."""
    traces = [key for key, _ in source.traces.values()]
    expected = {"capture": source.capture, "contract": source.contract_key,
                "traces": traces, "origin": "native"}
    if case["operation"] == "missing_trace":
        obligation = next(iter(source.expected(case)))
        expected["traces"] = [key for name, (key, _) in source.traces.items() if name != obligation]
    elif case["channel"] == "hybrid":
        captured = copy.deepcopy(source.captured)
        captured.update(origin="synthetic", parent=source.capture)
        captured["assumptions"].append("Authored missing-evidence control " + case["id"]
            + ". Retained parent is the unchanged native capture; this view is not a native response.")
        record, prop = source.address(case["cell"])
        receipts, operation = captured["observations"], case["operation"]
        if operation == "linked_visibility":
            target = prop["relation"]["data_source_id"]
            receipts[:] = [r for r in receipts if r["kind"].get("data_source") != target]
        elif operation == "incomplete_pagination":
            pages = sorted((r for r in receipts if r["kind"]["type"] == "property"
                and r["kind"]["page"] == record["id"] and r["kind"]["property"] == prop["id"]),
                key=lambda r: r["enumeration"]["ordinal"])
            require(len(pages) >= 2, "literal pagination control lacks a terminal source page")
            receipts.remove(pages[-1])
            pages[-2]["enumeration"]["next_receipt"] = None
        else:
            require(operation in {"request_incomplete", "unobserved_property"}, "unknown literal source-view control")
            for receipt in receipts:
                kind = receipt["kind"]
                body = source.object(receipt["response"]["body"])
                if (operation == "request_incomplete" and kind["type"] == "property"
                        and kind["page"] == record["id"] and kind["property"] == prop["id"]):
                    body["request_status"] = {"type": "incomplete"}
                elif operation == "unobserved_property" and kind["type"] == "rows":
                    rows = [r for r in body["results"] if r["id"] == record["id"]]
                    if not rows:
                        continue
                    del rows[0]["properties"][prop["name"]]
                else:
                    continue
                receipt["response"]["body"] = sha(encoded(body))
                receipt["transformations"].append("Authored missing-evidence control, not native wire content")
                require(portable.object(closure, receipt["response"]["body"]) == body,
                        "authored source view altered another native response")
        require(portable.object(closure, dependencies["capture"]) == captured,
                "source view differs from the exact declared missing-evidence control")
        expected.update(capture=dependencies["capture"], contract=dependencies["contract"], traces=[], origin="synthetic")
    require(dependencies == expected, "sealed dependencies differ from independently derived source view")


def verify(directory, admission=None):
    suite = manifest()
    portable = Portable(directory)
    run = portable.value("run.json")
    require(run.get("format_version") == 1 and run["system"] in suite["systems"]
            and run.get("qualification") == "pending", "producer cannot qualify itself")
    frozen = portable.value("freeze.json")
    require(run["freeze"] == frozen and frozen["manifest_sha256"] == file_sha(Path(__file__).parent / "suite-dev-v1.json")
            and frozen["contract_sha256"] == suite["contract_sha256"], "campaign freeze differs")
    require(portable.raw("suite-dev-v1.json") == (Path(__file__).parent / "suite-dev-v1.json").read_bytes()
            and sha(portable.raw("contract-v1.md")) == suite["contract_sha256"], "retained design differs")
    require(sha(portable.raw("decisions.json")) == frozen["decisions_sha256"]
            and sha(portable.raw("clarifications.json")) == frozen["clarifications_sha256"],
            "retained reviewed decisions or clarifications differ")
    bindings = portable.value("bindings.json")
    require(sha(portable.raw("bindings.json")) == run["bindings_sha256"]
            and bindings["tools"] == run["tools"] and bindings["freeze"] == frozen
            and bindings["source_roots"] == run["source_roots"]
            and sha(portable.raw("freeze.json")) == run["source_freeze_sha256"],
            "literal bindings or tools differ")
    for tool in run["tools"].values():
        require(sha(portable.raw(tool["path"])) == tool["sha256"], "retained executable/helper changed")
    sources, closures = {}, []
    for schema, roots in run["source_roots"].items():
        descriptor_path = Path("sources") / schema / "source.json"
        descriptor = portable.value(descriptor_path)
        required = [descriptor["capture"], descriptor["contract"], descriptor["fixture"],
                    *descriptor["traces"].values(), *descriptor["attempts"], *descriptor["provision_attempts"]]
        require(roots == {"descriptor_sha256": sha(portable.raw(descriptor_path)), "roots": required,
                          "closure": str(Path("sources") / schema / "objects")}, "required source roots differ")
        closures.append(portable.closure(roots["closure"], required))
        source = SourceInputs(portable.path(Path("sources") / schema), suite,
                              run["campaign"], run["source_freeze_sha256"])
        require(source.descriptor["finished_ms"] <= bindings["sealed_ms"], "source evidence postdates candidate binding")
        sources[schema] = source
    literal = {c["id"]: c for c in suite["cases"]}
    rows = {r["id"]: r for r in run["cases"]}
    require(set(rows) == set(literal) and len(rows) == len(run["cases"]), "fixed case denominator changed")
    backup_candidate = None
    if run.get("pending_restore") is not None:
        require(run["system"] == "uncede" and "projects_people" in sources,
                "backup roots exist outside the declared recovery system/schema")
        summary, backup_candidate = backup_roots(portable, run["pending_restore"], sources["projects_people"],
                                                run["tools"]["cli"]["sha256"])
        closures.append(summary)
    for case_id, case in literal.items():
        row = rows[case_id]
        require(row["channel"] == case["channel"] and row["families"] == case["families"],
                "declared channel or family denominator changed")
        source = sources.get(case["schema"])
        expected = source.expected(case) if source is not None else {}
        require(row["expected"] == expected and bindings["cases"][case_id] == expected,
                "literal source-bound expectations changed")
        families = source.family_bindings(case) if source is not None else {}
        require(row["obligation_families"] == families
                and bindings["obligation_families"][case_id] == families,
                "literal obligation family bindings changed")
        require(row["status"] in {"complete", "failed", "unavailable"}, "invalid case status")
        if row["status"] != "complete":
            continue
        require(source is not None and expected, "complete case has no bound source expectations")
        roots = row["roots"]
        required = [roots["candidate"], roots["probe_candidate"], *roots["evaluations"].values()]
        if roots.get("state_binding"):
            required.append(roots["state_binding"])
        closures.append(portable.closure(roots["closure"], required))
        candidate = portable.object(roots["closure"], roots["candidate"])
        dependencies = bindings["case_dependencies"][case_id]
        validate_source_view(portable, roots["closure"], source, case, dependencies)
        require(candidate["capture"] == dependencies["capture"]
                and candidate["contract"] == dependencies["contract"], "candidate differs from sealed source view")
        require(candidate["created_ms"] >= bindings["sealed_ms"], "candidate predates frozen bindings")
        execution = portable.value(roots["execution_receipt"])
        require(execution["candidate"] == candidate
                and execution["before"] == execution["after"]
                and execution["before"]["tables"] == execution["restored_probe"]["tables"],
                "original state or disposable destination restoration is unestablished")
        report = portable.object(roots["closure"], roots["evaluations"]["evaluation"])
        contract = portable.object(roots["closure"], candidate["contract"])
        require(contract["capture"] == candidate["capture"] and contract.get("behavior_profile") == PROFILE,
                "candidate contract differs from its declared capture/profile")
        findings = report_findings(report, candidate, roots["candidate"], contract)
        actual = {key: findings[key] for key in expected}
        require(row["observed"] == actual, "producer observation differs from actual retained findings")
        physical = portable.value(roots["physical_receipt"])
        physical_evaluation = roots["evaluations"].get("physical", roots["evaluations"]["evaluation"])
        physical_report = portable.object(roots["closure"], physical_evaluation)
        physical_findings(physical_report, findings, candidate, roots["candidate"], contract,
                          source.healthy_expectations(), stale=case["operation"] == "stale")
        require(physical["executable_sha256"] == run["tools"]["checker"]["sha256"]
                and physical["returncode"] in {0, 2}
                and physical["parsed"]["evaluation"] == physical_evaluation
                and physical["parsed"]["result"] == physical_report
                and physical.get("source_api_access") is False,
                "physical independent checker execution is not bound to the retained report")
        arguments = physical["argv"][1:]
        trace_arguments = [arguments[i + 1] for i, arg in enumerate(arguments) if arg == "--source-trace"]
        require(trace_arguments == dependencies["traces"]
                and report["source_origin"] == physical_report["source_origin"] == dependencies["origin"],
                "physical source trace inventory or provenance differs from sealed view")
        if case["operation"] == "backup_restore":
            require(backup_candidate is not None and candidate["capture"] == backup_candidate["capture"]
                    and candidate["contract"] == backup_candidate["contract"]
                    and candidate["plan"] == backup_candidate["plan"] and candidate["tables"] == backup_candidate["tables"]
                    and candidate["destination"]["document_id"] != backup_candidate["destination"]["document_id"],
                    "restored candidate does not bind the original backup candidate")
            isolation = portable.value(roots["isolation_receipt"])
            require(isolation["network_namespace"] != isolation["host_network_namespace"]
                    and isolation["external_tcp_denied"] is True
                    and {link["ifname"] for link in isolation["interfaces"]} == {"lo"}
                    and all(r.get("dev", "lo") == "lo" for r in isolation["ipv4_routes"] + isolation["ipv6_routes"])
                    and isolation["withheld_paths_exist"] and not any(isolation["withheld_paths_exist"].values())
                    and isolation["original_journal_visible"] is False
                    and isolation["fresh_restore_journals_exist"] == [False, False],
                    "fresh offline restore lacks network or original-journal denial")
            probe = portable.object(roots["closure"], roots["probe_candidate"])
            documents = {candidate["destination"]["document_id"], probe["destination"]["document_id"]}
            imported = portable.value("offline/R01/host/documents.json")
            require(len(documents) == 2 and imported["workspace"] == run["workspace"]
                    and len(imported["imported_documents"]) == 2
                    and set(imported["imported_documents"]) == documents, "offline restore imported another scope")
            requests = [portable.value(path) for path in portable.files
                        if path.startswith("offline/R01/host/receipts/") and path.endswith("-native-http.json")]
            imports = [r for r in requests if r["request"]["method"] == "POST"
                       and r["request"]["path"] == f"/api/workspaces/{run['workspace']}/import"]
            require(len(imports) == 2 and all(200 <= r["response"]["status"] < 300 for r in imports)
                    and {r["response"]["body"]["json"]["id"] for r in imports} == documents,
                    "exact two successful native restore import receipts are absent")
        if case["operation"] == "stale":
            state = portable.object(roots["closure"], roots["state_binding"])
            require(state.get("restoration_verified") is True
                    and state["before"]["tables"] != state["mutated"]["tables"]
                    and state["before"]["head"] != state["mutated"]["head"]
                    and state["after_stale"] == state["mutated"]
                    and state["restored"]["tables"] == state["before"]["tables"],
                    "stale mutation, zero-write rejection or restoration is unestablished")
    admitted = admitted_ids(run, portable.index_digest, load_json(admission) if admission is not None else None)
    return {"integrity": "verified", "run": run, "admitted": {k: sorted(v) for k, v in admitted.items()},
            "admission": "explicit_reviewed_decision" if admission is not None else "missing_unqualified",
            "index_sha256": portable.index_digest, "indexed_files": len(portable.files),
            "indexed_bytes": portable.total, "closures": closures}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", type=Path, required=True)
    parser.add_argument("--admission", type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.run, args.admission), sort_keys=True))
