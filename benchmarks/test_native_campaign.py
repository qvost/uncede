"""Paired execution contract tests without native provenance claims."""

import copy
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from native_campaign import Campaign, CliEvaluation, Member
from support import Evidence, encoded, sha


class NativeCampaign(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-campaign-")
        self.root = Path(self.temporary.name)
        self.directory = self.root / "source"
        (self.directory / "objects").mkdir(parents=True)
        capture = self.store({"format_version": 1, "origin": "native", "observations": []})
        contract = self.store({"format_version": 1, "capture": capture, "obligations": []})
        plan = self.store({"format_version": 1, "capture": capture, "contract": contract})
        self.candidate = {"format_version": 1, "capture": capture, "contract": contract, "plan": plan,
                          "tables": [], "destination": {"base_url": "http://127.0.0.1:1", "document_id": "a"}}
        self.candidate_key = self.store(self.candidate)
        (self.directory / "candidate.ref").write_bytes(encoded({"digest": self.candidate_key}))
        self.inputs = SimpleNamespace(capture=capture, contract_key=contract,
            contract={"obligations": [{"id": "authored", "required": True}]},
            trace_arguments=lambda: ["--source-trace", "retained-native-input"])
        self.run = SimpleNamespace(root=self.root, evidence=Evidence(self.root / "portable"))
        self.snapshots = {key: {"document": key, "tables": {"Records": {"value": 3}}} for key in ("a", "b")}
        client = SimpleNamespace(snapshot=lambda key: copy.deepcopy(self.snapshots[key]))
        self.campaign = Campaign(self.run, self.inputs, client, endpoint="http://127.0.0.1:1",
                                 relative="pair", label="arbitrary-scenario")
        probe = copy.deepcopy(self.candidate)
        probe["destination"]["document_id"] = "b"
        self.campaign.members = [Member(self.directory, self.candidate, copy.deepcopy(self.snapshots["a"])),
                                 Member(self.directory, probe, copy.deepcopy(self.snapshots["b"]))]

    def tearDown(self):
        self.temporary.cleanup()

    def store(self, value):
        raw = encoded(value)
        key = sha(raw)
        (self.directory / "objects" / key).write_bytes(raw)
        return key

    def command(self, report):
        key = self.store(report)
        return {"code": 0, "result": {"evaluation": key, "result": report},
                "receipt": self.run.evidence.put("authored-command", {"executed": True}, "candidate_report")}

    def report(self):
        return {"format_version": 1, "capture": self.inputs.capture, "contract": self.inputs.contract_key,
                "candidate": self.candidate_key, "destination": self.candidate["destination"],
                "source_origin": "native", "findings": [{"obligation": "authored", "status": "matched", "evidence": []}]}

    def test_cli_receives_declared_traces_and_owned_copy_and_retains_complete_closure(self):
        result = self.command(self.report())
        with patch("native_campaign.invoke", return_value=result) as invoke:
            outcome = self.campaign.evaluate(CliEvaluation(SimpleNamespace(edits=[])))
        arguments = invoke.call_args.args[2]
        self.assertEqual(arguments, ["check", "--run", self.directory, "--source-trace",
                                     "retained-native-input", "--probe-copy", "b"])
        index = next(item for item in outcome.receipts if item["kind"] == "native_destination_cas_index")
        self.assertTrue((self.run.evidence.root / index["path"]).is_file())
        self.assertEqual(outcome.reports["evaluation"][1], result["result"]["result"])

    def test_wrong_candidate_and_missing_obligations_fail_before_publication(self):
        for changes in ({"candidate": "a" * 64}, {"findings": []}):
            with self.subTest(changes=changes):
                report = self.report()
                report.update(changes)
                with patch("native_campaign.invoke", return_value=self.command(report)):
                    with self.assertRaises(ValueError):
                        self.campaign.evaluate(CliEvaluation(SimpleNamespace(edits=[])))
                self.assertFalse((self.run.evidence.root / "native-destination-objects/arbitrary-scenario").exists())

    def test_scratch_failure_retains_command_but_cannot_publish_success(self):
        self.snapshots["b"]["tables"]["Records"]["value"] = 7
        with patch("native_campaign.invoke", return_value=self.command(self.report())):
            with self.assertRaisesRegex(ValueError, "not restored"):
                self.campaign.evaluate(CliEvaluation(SimpleNamespace(edits=[])))
        self.assertTrue(any(item["kind"] == "runner_error" for item in self.run.evidence.entries))
        self.assertTrue((self.run.evidence.root / "native-destination-objects/arbitrary-scenario-failed/index.json").exists())
        self.assertFalse((self.run.evidence.root / "native-destination-objects/arbitrary-scenario").exists())

    def test_mutants_must_leave_both_real_copies_in_same_state(self):
        def change(candidate):
            self.snapshots[candidate["destination"]["document_id"]]["tables"]["Records"]["value"] = 9
        receipt = self.campaign.mutate("authored-mechanism", change)
        self.assertEqual(receipt["kind"], "mutant_manifest")
        self.assertEqual(self.campaign.original.before["tables"], self.campaign.probe.before["tables"])

    def test_edit_and_restore_of_original_cannot_be_called_untouched(self):
        self.snapshots["a"]["state"] = [{"n": 2, "h": "external action then restore"}]
        with patch("native_campaign.invoke", return_value=self.command(self.report())):
            with self.assertRaisesRegex(ValueError, "not restored"):
                self.campaign.evaluate(CliEvaluation(SimpleNamespace(edits=[])))


if __name__ == "__main__":
    unittest.main()
