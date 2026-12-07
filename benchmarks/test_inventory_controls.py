"""Submission and result admission checks, not native migration evidence."""

import copy
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from inventory_controls import REASONS, collect, rejected, submissions
from support import Evidence, encoded, sha


class InventorySubmissions(unittest.TestCase):
    def setUp(self):
        self.contract = {"obligations": [{"id": "required", "required": True},
                                         {"id": "optional", "required": False}]}
        self.ids = ["required", "optional"]

    def test_controls_submit_each_exact_attack_without_mutating_baseline(self):
        old = copy.deepcopy(self.contract)
        controls = submissions(self.contract, self.ids)
        self.assertEqual(self.contract, old)
        self.assertEqual(self.ids, ["required", "optional"])
        self.assertEqual(controls["omitted_finding"]["finding_ids"], ["optional"])
        self.assertEqual(controls["duplicate_obligation"]["contract"]["obligations"][-1],
                         self.contract["obligations"][0])
        self.assertEqual(controls["unknown_finding"]["finding_ids"][-1], "benchmark:unrecognized-finding")
        self.assertEqual(controls["duplicate_finding"]["finding_ids"], ["required", "optional", "required"])

    def test_bad_baseline_cannot_make_the_negative_controls_pass(self):
        for ids in (["required"], ["required", "required"], ["required", "optional", "unknown"]):
            with self.assertRaisesRegex(ValueError, "baseline report"):
                submissions(self.contract, ids)

    def test_transport_parse_or_unrelated_errors_are_not_inventory_rejection(self):
        for stderr in ("permission denied", "inventory rejected: unknown field", "not found"):
            self.assertFalse(rejected({"code": 1, "parsed": None, "stderr": stderr}, "omitted_finding"))
        expected = "inventory rejected: missing finding for obligation: required\n"
        self.assertTrue(rejected({"code": 1, "parsed": None, "stderr": expected}, "omitted_finding"))
        self.assertFalse(rejected({"code": 0, "parsed": None, "stderr": expected}, "omitted_finding"))
        self.assertFalse(rejected({"code": 1, "parsed": {"verdict": "checked"}, "stderr": expected}, "omitted_finding"))


class PinnedInventoryHelper(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-inventory-unit-")
        self.root = Path(self.temporary.name)
        objects = self.root / "candidate/objects"
        objects.mkdir(parents=True)
        contract = encoded({"obligations": [{"id": "required", "required": True}]})
        key = sha(contract)
        (objects / key).write_bytes(contract)
        (objects.parent / "contract.ref").write_bytes(encoded({"format_version": 1,
            "kind": "contract", "digest": key}))
        self.selected = self.root / "selected-helper"
        self.selected.write_bytes(b"authored selected helper, never executed")
        self.other = self.root / "conflicting-helper"
        self.other.write_bytes(b"authored conflicting helper, never executed")
        self.run = SimpleNamespace(root=self.root, run_directory=objects.parent,
            cli=self.root / "uncede", inventory_validator=self.selected, evidence=Evidence(self.root),
            report={"result": {"findings": [{"obligation": "required"}]}}, timing=[], command_count=0)

    def tearDown(self):
        self.temporary.cleanup()

    def response(self, command, **_kwargs):
        self.assertEqual(Path(command[0]).read_bytes(), self.selected.read_bytes())
        variant = Path(command[1]).stem
        if variant == "valid":
            return subprocess.CompletedProcess(command, 0,
                encoded({"inventory": "valid", "preservation": "not evaluated"}), b"")
        return subprocess.CompletedProcess(command, 1, b"", ("inventory rejected: " + REASONS[variant]).encode())

    def test_pinned_retained_helper_wins_over_conflicting_environment_override(self):
        with patch.dict(os.environ, {"UNCEDE_INVENTORY_VALIDATOR": str(self.other)}), \
                patch("inventory_controls.subprocess.run", side_effect=self.response) as process:
            observations, receipts = collect(self.run)
        self.assertEqual(set(observations["validation"].values()), {"rejected"})
        self.assertEqual(process.call_count, 5)
        helper = next(item for item in receipts if item["kind"] == "checker_inventory_validator")
        retained = self.root / helper["path"]
        self.assertEqual(retained.read_bytes(), self.selected.read_bytes())
        self.assertTrue(all(call.args[0][0] == str(retained) for call in process.call_args_list))
        boundary = next(json.loads((self.root / item["path"]).read_bytes()) for item in receipts
                        if item["path"].endswith("V02-validator-boundary.json"))
        self.assertEqual(boundary["executable_sha256"], sha(self.selected.read_bytes()))

    def test_helper_mutation_after_execution_is_rejected(self):
        def altered(command, **kwargs):
            result = self.response(command, **kwargs)
            executable = Path(command[0])
            executable.chmod(0o700)
            executable.write_bytes(b"changed helper")
            return result
        with patch("inventory_controls.subprocess.run", side_effect=altered):
            with self.assertRaisesRegex(ValueError, "pinned inventory validator changed"):
                collect(self.run)
        self.assertEqual(self.run.command_count, 1)


if __name__ == "__main__":
    unittest.main()
