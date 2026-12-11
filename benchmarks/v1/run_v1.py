#!/usr/bin/env python3
"""Execute a frozen current-campaign v1 corpus. Admission is always separate."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from baselines import prepare_pair
from evidence_integrity import bounded_bytes, retain_closure
from execution import PhysicalEvaluation, StalePhysicalEvaluation, TypedProxy, copy_closure, mutate_pair, pinned_command, substitute_raw
from inputs import SourceInputs, read_reference
from native_campaign import Campaign, Member
from native_trace_controls import cell
from protocol import freeze, load_json, manifest, require
from support import ROOT, Evidence, Grist, encoded, file_sha, sha
from variants import bind_checking_view, make_variant


HERE = Path(__file__).resolve().parent


class Run:
    def __init__(self, args, *, resume=False):
        self.root = args.out.resolve()
        self.root.mkdir(mode=0o700, exist_ok=resume)
        self.system, self.campaign = args.system, args.campaign
        self.workspace, self.grist_url = args.workspace, args.grist_url
        token = os.environ.get("GRIST_API_KEY")
        require(token, "destination runtime credential is absent")
        self.evidence = Evidence(self.root, secret=token)
        self.command_count, self.timing, self.created, self.measurements = 0, [], [], []
        self.client = Grist(self.grist_url, token, self.workspace, self.evidence)
        self.suite = manifest()
        self.sources, self.variants = {}, {}
        self.rows = {c["id"]: {"id": c["id"], "status": "unavailable", "reason": "not executed",
            "channel": c["channel"], "execution_channel": "unavailable", "families": c["families"],
            "expected": {}, "observed": {}, "obligation_families": {}} for c in self.suite["cases"]}

    def invoke(self, label, arguments, endpoint):
        return pinned_command(self, label, self.cli, self.cli_digest, arguments, endpoint=endpoint, timeout=600)

    def tools_from(self, tools):
        self.tools = tools
        for name in ("cli", "checker", "stale"):
            value = tools[name]
            setattr(self, name, self.root / value["path"])
            setattr(self, name + "_digest", value["sha256"])

    def initialize(self, args):
        self.frozen = load_json(args.freeze)
        require(self.frozen == freeze(HERE / "suite-dev-v1.json", args.decisions, args.clarifications),
                "reviewed freeze differs before candidate execution")
        self.source_freeze = file_sha(args.freeze)
        for name, path in [("freeze.json", args.freeze), ("decisions.json", args.decisions),
                           ("clarifications.json", args.clarifications),
                           ("suite-dev-v1.json", HERE / "suite-dev-v1.json"),
                           ("contract-v1.md", HERE / "contract-v1.md")]:
            self.evidence.write(name, bounded_bytes(path), "frozen_contract")
        tools = {}
        for name, path in [("cli", args.cli), ("checker", args.checker), ("stale", args.stale)]:
            path = path.resolve()
            relative = Path("tools") / name
            entry = self.evidence.write(relative, bounded_bytes(path), "immutable_executable")
            (self.root / relative).chmod(0o500)
            tools[name] = {"path": str(relative), "sha256": entry["sha256"]}
        for path in sorted([*HERE.glob("*.py"), HERE.parent / "native_campaign.py",
                            HERE.parent / "native_trace_controls.py", HERE.parent / "stale_trace_controls.py",
                            HERE.parent / "evidence_integrity.py", HERE.parent / "support.py",
                            HERE.parent / "fault_controls.py", HERE.parent / "operational_controls.py"]):
            relative = Path("helpers") / path.relative_to(HERE.parent)
            entry = self.evidence.write(relative, bounded_bytes(path), "helper_source")
            tools[str(path.relative_to(HERE.parent))] = {"path": str(relative), "sha256": entry["sha256"]}
        path = ROOT / "tools" / "offline_destination.py"
        entry = self.evidence.write("helpers/offline_destination.py", bounded_bytes(path), "helper_source")
        tools["offline_destination.py"] = {"path": entry["path"], "sha256": entry["sha256"]}
        self.tools_from(tools)
        self.source_roots = {}
        for assignment in args.source:
            schema, directory = assignment.split("=", 1)
            require(schema not in self.sources, "duplicate source assignment")
            source = SourceInputs(directory, self.suite, self.campaign, self.source_freeze)
            require(source.schema == schema, "source schema assignment differs")
            relative = Path("sources") / schema
            raw = bounded_bytes(Path(directory) / "source.json")
            self.evidence.write(relative / "source.json", raw, "native_source_descriptor")
            source.retain(self.evidence, relative / "objects")
            self.sources[schema] = source
            self.source_roots[schema] = {"descriptor_sha256": sha(raw), "roots": source.roots,
                                        "closure": str(relative / "objects")}
        require(set(self.sources) == set(self.suite["schemas"]), "both distinct schemas are required")
        for case in self.suite["cases"]:
            source = self.sources[case["schema"]]
            if case["channel"] == "hybrid":
                self.variants[case["id"]] = make_variant(self, source, case)
            row = self.rows[case["id"]]
            row.update(expected=source.expected(case), obligation_families=source.family_bindings(case))
        self.bindings = {"format_version": 1, "freeze": self.frozen, "tools": self.tools,
            "source_roots": self.source_roots,
            "cases": {key: row["expected"] for key, row in self.rows.items()},
            "obligation_families": {key: row["obligation_families"] for key, row in self.rows.items()},
            "case_dependencies": {case["id"]: self.dependencies(
                self.variants.get(case["id"], self.sources[case["schema"]])) for case in self.suite["cases"]},
            "sealed_ms": time.time_ns() // 1_000_000}
        binding = self.evidence.write("bindings.json", encoded(self.bindings) + b"\n", "literal_expectation_seal")
        self.bindings_digest = binding["sha256"]

    def resume(self):
        from verify_v1 import Portable
        portable = Portable(self.root, index_name="native-index.json")
        state = portable.value("native-state.json")
        require(not (self.root / "run.json").exists() and state["campaign"] == self.campaign
                and state["system"] == self.system and state["workspace"] == self.workspace
                and state["grist_url"] == self.grist_url, "offline continuation differs or already completed")
        self.evidence.entries = list(portable.files.values())
        self.evidence.bytes = portable.total
        self.evidence.counter = max([int(Path(name).name.split("-", 1)[0]) for name in portable.files
                                     if name.startswith("evidence/")] or [0])
        raw = bounded_bytes(self.root / "native-index.json", 16 * 1024 * 1024)
        self.evidence.entries.append({"path": "native-index.json", "sha256": sha(raw), "kind": "native_phase_index"})
        self.evidence.bytes += len(raw)
        self.frozen, self.source_freeze = state["freeze"], state["source_freeze_sha256"]
        self.bindings, self.bindings_digest = portable.value("bindings.json"), state["bindings_sha256"]
        require(sha(portable.raw("bindings.json")) == self.bindings_digest, "sealed expectation bytes changed")
        self.tools_from(state["tools"])
        self.source_roots = state["source_roots"]
        self.rows = {row["id"]: row for row in state["cases"]}
        self.created, self.measurements = state["created_documents"], state["measurements"]
        self.command_count, self.timing = state["command_count"], state["timing"]
        self.pending_restore = state["pending_restore"]
        for schema in self.source_roots:
            self.sources[schema] = SourceInputs(self.root / "sources" / schema, self.suite,
                                                self.campaign, self.source_freeze)

    def offline(self):
        if self.system != "uncede" or self.pending_restore is None:
            return
        from offline_v1 import restore_case
        case = next(case for case in self.suite["cases"] if case["id"] == "R01")
        try:
            restore_case(self, case)
        except Exception as error:
            receipt = self.evidence.put("R01-offline-failed", {"error": self.evidence.safe(str(error)),
                "passing_credit": False}, "runner_error")
            self.rows["R01"].update(status="failed", reason=self.evidence.safe(str(error)),
                                    failure_receipt=receipt["path"])

    @staticmethod
    def dependencies(source):
        return {"capture": source.capture, "contract": source.contract_key,
                "traces": [key for key, _ in source.traces.values()], "origin": source.origin}

    def pair(self, case, observer, transport, proxy):
        source = self.sources[case["schema"]]
        pair = Campaign(self, source, observer, endpoint=proxy.url,
                        relative=Path("work") / case["id"], label=case["id"], allowed_documents=proxy.documents)
        if self.system == "uncede":
            pair.prepare()
        else:
            prepare_pair(pair, self.system, proxy)
            transport.owned.update(observer.owned)
        if case["channel"] == "hybrid":
            bind_checking_view(pair, self.variants[case["id"]], case)
        return pair

    def clients(self):
        observer = Grist(self.grist_url, self.client._token, self.workspace, self.evidence)
        observer.preflight()
        transport = Grist(self.grist_url, self.client._token, self.workspace, self.evidence)
        transport.owner = observer.owner
        transport.initial_documents = set(observer.initial_documents)
        return observer, transport

    def complete_case(self, case, pair, outcome):
        candidate = read_reference(pair.original.directory, "candidate")
        reports = {name: key for name, (key, _) in outcome.reports.items()}
        execution = next(r["path"] for r in outcome.receipts
                         if r["kind"] == "native_destination_trace")
        roots = {"candidate": candidate, "probe_candidate": outcome.details["probe_candidate"],
                 "evaluations": reports, "closure": "native-destination-objects/" + pair.label,
                 "execution_receipt": execution, "physical_receipt": outcome.details["physical_receipt"]}
        if "state_binding" in outcome.details:
            roots["state_binding"] = outcome.details["state_binding"]
        report = outcome.reports["evaluation"][1]
        findings = {f["obligation"]: f["status"] for f in report["findings"]}
        expected = self.rows[case["id"]]["expected"]
        require(set(expected) <= set(findings), "evaluated case omitted a literal required finding")
        self.rows[case["id"]].update(status="complete", reason=None, roots=roots,
            execution_channel="current_native" if case["channel"] == "native_pending" else case["channel"],
            observed={key: findings[key] for key in expected})

    def native_case(self, case):
        if case["id"] == "R01" and self.system != "uncede":
            self.rows[case["id"]]["reason"] = "Baseline has no product backup/recovery route; behavior report unavailable"
            return
        if case["operation"] == "stale" and self.system == "api_derived_csv":
            self.rows[case["id"]]["reason"] = "Frozen CSV has no healthy native formula grant to make stale"
            return
        observer, transport = self.clients()
        initial, began = len(self.evidence.entries), time.perf_counter_ns()
        try:
            with TypedProxy(transport, self.evidence) as proxy:
                pair = self.pair(case, observer, transport, proxy)
                if case["operation"] == "backup_restore":
                    backup = self.root / "work" / "R01" / "backup"
                    receipt_start = len(proxy.receipts)
                    result = self.invoke("R01-backup", ["backup", "--run", pair.original.directory,
                                         "--out", backup], proxy.url)
                    require(result["code"] == 0, "native backup failed")
                    digest = read_reference(backup, "backup")
                    closure = "recovery-backup/objects"
                    retain_closure(self.evidence, backup, closure, [digest], purpose="product_backup")
                    downloads = [receipt for receipt in proxy.receipts[receipt_start:]
                                 if load_json(self.root / receipt["path"]).get("path")
                                    == f"/api/docs/{pair.original.document}/download"]
                    require(len(downloads) == 1, "native backup has no exact single download receipt")
                    self.pending_restore = {"backup": digest, "closure": closure,
                        "backup_receipt": result["receipt"]["path"], "download_receipt": downloads[0]["path"]}
                    self.rows["R01"]["reason"] = "Backup retained; clean restore is the explicit later offline phase"
                    return
                if case["operation"] in {"wrong_identity", "truncate", "scalar_ref", "text_list", "wrong_table", "frozen_formula"}:
                    mutate_pair(pair, self.sources[case["schema"]], case)
                if case["operation"] == "raw_response":
                    source = self.sources[case["schema"]]
                    record, prop = source.address(case["cell"])
                    table, row, column = cell(pair.original.candidate, record, prop["id"])
                    target = next(t for t in pair.original.candidate["tables"]
                                  if t["source_data_source"] == prop["relation"]["data_source_id"])
                    member = source.relations[(record["id"], prop["id"])][0]
                    target_row = next(r["destination_row"] for r in target["rows"] if r["source_record"] == member)
                    proxy.raw_cell = (table, row, column,
                        substitute_raw(case["raw"], target=target["destination_table"], row=target_row))
                adapter = (StalePhysicalEvaluation(next(iter(self.rows[case["id"]]["expected"])))
                           if case["operation"] == "stale" else PhysicalEvaluation())
                outcome = pair.evaluate(adapter)
                if case["operation"] == "raw_response":
                    require(proxy.substitutions, "synthetic parser control made no actual substitution")
                self.complete_case(case, pair, outcome)
        except Exception as error:
            receipt = self.evidence.put(case["id"] + "-failed", {"error": self.evidence.safe(str(error)),
                "case": case["id"], "passing_credit": False}, "runner_error")
            self.rows[case["id"]].update(status="failed", reason=self.evidence.safe(str(error)),
                                          failure_receipt=receipt["path"])
        finally:
            self.client.owned.update(observer.owned | transport.owned)
            self.created = sorted(set(self.created) | observer.owned | transport.owned)
            measurement = {"case": case["id"], "observer_http_requests": observer.requests,
                "observer_http_errors": observer.errors, "observer_request_cap": 2000,
                "forwarder_http_requests": transport.requests, "forwarder_http_errors": transport.errors,
                "forwarder_request_cap": 2000, "counter_scope": "Separate observer and CLI HTTP paths, each capped at 2000",
                "elapsed_ns": time.perf_counter_ns() - began,
                "evidence_entries": len(self.evidence.entries) - initial,
                "created_documents": sorted(observer.owned | transport.owned)}
            self.measurements.append(measurement)
            self.evidence.put(case["id"] + "-counters", measurement, "raw_measurements")

    def state(self):
        return {"format_version": 1, "campaign": self.campaign, "system": self.system,
            "qualification": "pending", "freeze": self.frozen, "source_freeze_sha256": self.source_freeze,
            "bindings_sha256": self.bindings_digest, "tools": self.tools, "source_roots": self.source_roots,
            "cases": list(self.rows.values()), "pending_restore": getattr(self, "pending_restore", None),
            "workspace": self.workspace, "grist_url": self.grist_url, "created_documents": self.created,
            "measurements": self.measurements, "command_count": self.command_count, "timing": self.timing,
            "counter_scope": "Observer and forwarder totals remain separate. Offline namespace observer calls also traverse the forwarder and must not be summed as distinct traffic.",
            "observer_http_requests": sum(m["observer_http_requests"] for m in self.measurements),
            "observer_http_errors": sum(m["observer_http_errors"] for m in self.measurements),
            "forwarder_http_requests": sum(m["forwarder_http_requests"] for m in self.measurements),
            "forwarder_http_errors": sum(m["forwarder_http_errors"] for m in self.measurements)}

    def publish(self, *, final):
        name = "run.json" if final else "native-state.json"
        result = self.evidence.write(name, encoded(self.state()) + b"\n", "campaign_state")
        index_name = "index.json" if final else "native-index.json"
        with (self.root / index_name).open("xb") as stream:
            stream.write(encoded(self.evidence.entries) + b"\n")
        (self.root / index_name).chmod(0o600)
        return result


def parser():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--campaign", required=True)
    p.add_argument("--system", choices=manifest()["systems"], required=True)
    p.add_argument("--grist-url", default=os.environ.get("GRIST_URL"), required="GRIST_URL" not in os.environ)
    p.add_argument("--workspace", type=int, required=True)
    p.add_argument("--phase", choices=["native", "offline"], required=True)
    p.add_argument("--cli", type=Path)
    p.add_argument("--checker", type=Path)
    p.add_argument("--stale", type=Path)
    p.add_argument("--freeze", type=Path)
    p.add_argument("--decisions", type=Path)
    p.add_argument("--clarifications", type=Path)
    p.add_argument("--source", action="append", default=[], metavar="SCHEMA=DIRECTORY")
    return p


def main():
    args = parser().parse_args()
    if args.phase == "offline":
        run = Run(args, resume=True)
        run.resume()
        run.offline()
        print(json.dumps(run.publish(final=True), sort_keys=True))
        return
    require(all(getattr(args, name) is not None for name in ["cli", "checker", "stale", "freeze", "decisions", "clarifications"]),
            "native phase requires pinned tools and reviewed frozen design")
    run = Run(args)
    try:
        run.initialize(args)
        for case in run.suite["cases"]:
            run.native_case(case)
    finally:
        if hasattr(run, "bindings"):
            result = run.publish(final=False)
            print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
