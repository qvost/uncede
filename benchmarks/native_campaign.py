"""Owned paired native execution, with CLI and in-process stale adapters.

Scenario selection and literal expectations belong to callers. This module owns
dependency binding, paired state, adapter execution and portable publication.
"""

from __future__ import annotations

from dataclasses import dataclass
import json
import os
from pathlib import Path
import subprocess
import time

from evidence_integrity import bounded_bytes, retain_closure
from operational_controls import invoke, require
from support import ROOT, file_sha, read_object, read_ref


@dataclass
class Member:
    directory: Path
    candidate: dict
    before: dict

    @property
    def document(self):
        return self.candidate["destination"]["document_id"]


@dataclass
class Evaluation:
    reports: dict
    roots: list
    receipts: list
    details: dict


class CliEvaluation:
    def __init__(self, proxy):
        self.proxy = proxy

    def execute(self, campaign):
        start = len(self.proxy.edits)
        result = invoke(campaign.run, campaign.label + "-check", ["check", "--run",
            campaign.original.directory, *campaign.inputs.trace_arguments(),
            "--probe-copy", campaign.probe.document], campaign.endpoint)
        require(result["code"] in {0, 2} and isinstance(result["result"], dict),
                "native checker failed")
        output = result["result"]
        return Evaluation({"evaluation": (output["evaluation"], output["result"])},
                          [output["evaluation"]], [result["receipt"]],
                          {"edit_observations": self.proxy.edits[start:]})


class StaleEvaluation:
    """Execute a retained driver which holds one live grant across the edit."""

    def __init__(self, binary, digest, obligation):
        self.binary, self.digest, self.obligation = Path(binary), digest, obligation

    def execute(self, campaign):
        require(file_sha(self.binary) == self.digest, "pinned stale driver changed before execution")
        environment = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "LANG": "C.UTF-8",
                       "GRIST_API_KEY": campaign.run.client._token}
        command = [str(self.binary), "--store", str(campaign.original.directory),
                   "--probe-copy", campaign.probe.document, "--formula-obligation", self.obligation,
                   *campaign.inputs.trace_arguments()]
        began = time.perf_counter_ns()
        process = subprocess.run(command, cwd=ROOT, env=environment, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180, check=False)
        campaign.run.command_count += 1
        require(len(process.stdout) <= 16 * 1024 * 1024 and len(process.stderr) <= 1024 * 1024,
                "stale native driver exceeded output bound")
        stdout, stderr = process.stdout.decode(), process.stderr.decode()
        try:
            result = json.loads(stdout)
        except ValueError:
            result = None
        elapsed = time.perf_counter_ns() - began
        receipt = campaign.run.evidence.put("stale-native-driver", {"command": command,
            "executable_sha256": self.digest, "returncode": process.returncode,
            "stdout": stdout, "stderr": stderr, "parsed": result, "elapsed_ns": elapsed,
            "environment_names": sorted(environment), "source_api_access": False}, "candidate_report")
        campaign.run.timing.append({"phase": "stale-native-driver", "elapsed_ns": elapsed,
                                    "returncode": process.returncode})
        require(file_sha(self.binary) == self.digest, "pinned stale driver changed during execution")
        require(process.returncode == 0 and isinstance(result, dict),
                "stale native driver did not complete; see receipt")
        directory = campaign.original.directory
        positive = read_object(directory, result["positive_evaluation"])
        return Evaluation({"positive": (result["positive_evaluation"], positive),
                           "stale": (result["stale_evaluation"], result["stale"])},
                          [result["positive_evaluation"], result["stale_evaluation"], result["state_binding"]],
                          [receipt], {"driver": result})


class Campaign:
    def __init__(self, run, inputs, client, *, endpoint, relative, label, allowed_documents=None):
        self.run, self.inputs, self.client = run, inputs, client
        self.endpoint, self.label = endpoint, label
        self.relative = Path(relative)
        require(not self.relative.is_absolute() and ".." not in self.relative.parts,
                "native campaign must remain inside its run")
        self.allowed_documents = allowed_documents
        self.members = []

    @property
    def original(self):
        return self.members[0]

    @property
    def probe(self):
        return self.members[1]

    def command(self, label, arguments):
        adapter = getattr(self.run, "invoke", None)
        return (adapter(label, arguments, self.endpoint) if adapter is not None
                else invoke(self.run, label, arguments, self.endpoint))

    def prepare(self):
        require(not self.members, "native campaign cannot create its pair twice")
        for side in ("candidate", "probe"):
            root = self.run.root / self.relative / side
            capture, directory = root / "capture", root / "run"
            self.inputs.copy_capture(capture)
            assessed = self.command(self.label + "-" + side + "-assess", ["assess", "--capture",
                capture, "--out", directory, *self.inputs.assess_args])
            require(assessed["code"] == 0, "native pair assessment failed")
            require(json.loads(bounded_bytes(directory / "contract.ref", 16384))["digest"]
                    == self.inputs.contract_key, "native pair re-freezing changed the declared contract")
            migrated = self.command(self.label + "-" + side + "-migrate", ["migrate", "--run",
                directory, "--grist-url", self.endpoint, "--workspace", self.run.workspace])
            require(migrated["code"] in {0, 2}, "native pair migration failed")
            candidate = read_ref(directory, "candidate")
            document = candidate["destination"]["document_id"]
            require((self.allowed_documents is None or document in self.allowed_documents)
                    and candidate["capture"] == self.inputs.capture
                    and candidate["contract"] == self.inputs.contract_key
                    and candidate["destination"]["base_url"].rstrip("/") == self.endpoint.rstrip("/"),
                    "native candidate differs from its owned source or destination dependencies")
            if document not in self.client.owned:
                self.client.register(document)
            self.run.created.append(document)
            self.inputs.copy_traces(directory)
            self.members.append(Member(directory, candidate, self.client.snapshot(document)))
        require(self.original.document != self.probe.document
                and self.original.candidate["tables"] == self.probe.candidate["tables"]
                and self.original.before["tables"] == self.probe.before["tables"],
                "native pair correspondence or initial contents differ")
        return self

    def mutate(self, mechanism, change):
        require(len(self.members) == 2, "native mutation requires an owned pair")
        changes = []
        for member in self.members:
            change(member.candidate)
            after = self.client.snapshot(member.document)
            changes.append({"document": member.document, "before": member.before, "after": after})
            member.before = after
        require(self.original.before["tables"] == self.probe.before["tables"],
                "native mutation left unequal paired contents")
        return self.run.evidence.put("native-" + self.label + "-mutation", {
            "mechanism": mechanism, "actual_native_mutations": changes,
            "candidate_mapping_changed": False, "source_evidence_changed": False}, "mutant_manifest")

    def evaluate(self, adapter):
        require(len(self.members) == 2, "native evaluation requires an owned pair")
        directory, candidate = self.original.directory, self.original.candidate
        candidate_key = json.loads(bounded_bytes(directory / "candidate.ref", 16384))["digest"]
        outcome = None
        try:
            outcome = adapter.execute(self)
            return self._validate_and_retain(outcome, candidate_key)
        except Exception as error:
            self.run.evidence.put("native-" + self.label + "-failure", {
                "error": self.run.evidence.safe(str(error)), "candidate": candidate,
                "before": self.original.before,
                "reports": {name: {"digest": key, "report": report}
                            for name, (key, report) in outcome.reports.items()} if outcome else {},
                "scope": "Failed execution is retained without behavior credit."}, "runner_error")
            if outcome is not None:
                try:
                    retain_closure(self.run.evidence, directory,
                        Path("native-destination-objects") / (self.label + "-failed"),
                        [candidate_key, *outcome.roots], purpose="failed_native_campaign")
                except Exception as closure_error:
                    self.run.evidence.put("native-" + self.label + "-incomplete-closure", {
                        "error": self.run.evidence.safe(str(closure_error)),
                        "roots": [candidate_key, *outcome.roots], "complete": False}, "runner_error")
            raise

    def _validate_and_retain(self, outcome, candidate_key):
        directory, candidate = self.original.directory, self.original.candidate
        inventory = {o["id"] for o in self.inputs.contract["obligations"]}
        for key, report in outcome.reports.values():
            require(report == read_object(directory, key)
                    and report["capture"] == self.inputs.capture
                    and report["contract"] == self.inputs.contract_key and report["candidate"] == candidate_key
                    and report["source_origin"] == getattr(self.inputs, "origin", "native")
                    and report["destination"] == candidate["destination"],
                    "native report CAS or dependency binding differs")
            ids = [f["obligation"] for f in report["findings"]]
            require(len(ids) == len(set(ids)) and set(ids) == inventory, "native finding inventory differs")
        after = self.client.snapshot(self.original.document)
        restored = self.client.snapshot(self.probe.document)
        require(self.original.before == after and after["tables"] == restored["tables"],
                "native candidate or disposable copy contents were not restored")
        execution = self.run.evidence.put("native-" + self.label + "-execution", {
            "source_origin": getattr(self.inputs, "origin", "native"),
            "source_api_access": False, "candidate": candidate,
            "reports": {name: {"digest": key, "report": report}
                        for name, (key, report) in outcome.reports.items()},
            "before": self.original.before, "after": after, "restored_probe": restored,
            **outcome.details}, "native_destination_trace")
        closure = retain_closure(self.run.evidence, directory,
            Path("native-destination-objects") / self.label, [candidate_key, *outcome.roots],
            purpose="native_campaign")
        outcome.receipts.extend([execution, *closure])
        return outcome
