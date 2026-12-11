"""Runner package integrity and ordering without native product access."""

from contextlib import ExitStack, redirect_stderr, redirect_stdout
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import run as runner
from native_trace_controls import retain_destination_closure
from support import ROOT, encoded, read_json, sha
from verify import verify


class BundleControls(unittest.TestCase):
    def setUp(self):
        parent = ROOT / ".uncede-work/benchmark-runs"
        parent.mkdir(parents=True, exist_ok=True)
        self.temporary = tempfile.TemporaryDirectory(prefix="bundle-unit-", dir=parent)
        self.root = Path(self.temporary.name)
        self.cli = self.root / "authored-cli"
        self.cli.write_bytes(b"authored test CLI bytes, never executed")
        self.cli.chmod(0o700)
        self.validator = self.root / "validate_inventory"
        self.validator.write_bytes(b"authored inventory helper, never executed")
        self.driver = self.root / "stale_probe"
        self.driver.write_bytes(b"authored stale helper, never executed")
        self.count = 0

    def tearDown(self):
        self.temporary.cleanup()

    def arguments(self, out, extra=()):
        return ["run.py", "--cli", str(self.cli), "--workspace", "4", "--systems", "uncede",
                "--out", str(out), "--inventory-validator", str(self.validator),
                "--stale-probe-driver", str(self.driver), *extra]

    def bundle(self, extra=(), setup_result=None, environment=None):
        self.count += 1
        out = self.root / ("run-" + str(self.count))
        with patch.dict(os.environ, environment or {}, clear=True), patch("sys.argv", self.arguments(out, extra)), \
                patch.object(runner.SystemRun, "setup", return_value=setup_result), \
                redirect_stdout(io.StringIO()):
            self.assertEqual(runner.main(), 0)
        return out, read_json(out / "summary.json")

    def test_both_checker_helpers_and_native_collectors_are_retained(self):
        out, summary = self.bundle()
        environment = read_json(out / summary["environment"]["path"])
        for name, original in (("inventory_validator", self.validator), ("stale_probe_driver", self.driver)):
            retained = out / environment[name]["path"]
            self.assertEqual(retained.read_bytes(), original.read_bytes())
            self.assertTrue(os.access(retained, os.X_OK))
        sources = {Path(item["path"]).name for item in environment["implementation"]}
        self.assertTrue({"native_trace_controls.py", "stale_trace_controls.py",
                         "native_campaign.py", "evidence_integrity.py"} <= sources)
        self.assertEqual(verify(out)["status"], "bundle_integrity_and_scoring_verified")

    def test_changed_checker_helper_bytes_fail_bundle_verification(self):
        for name in ("inventory_validator", "stale_probe_driver"):
            with self.subTest(helper=name):
                out, summary = self.bundle()
                environment = read_json(out / summary["environment"]["path"])
                (out / environment[name]["path"]).write_bytes(b"changed helper")
                with self.assertRaisesRegex(ValueError, "evidence integrity mismatch"):
                    verify(out)

    def test_explicit_inventory_selection_precedes_environment_before_packaging(self):
        other = self.root / "conflicting-helper"
        other.write_bytes(b"authored environment helper, never executed")
        out, summary = self.bundle(environment={"UNCEDE_INVENTORY_VALIDATOR": str(other)})
        environment = read_json(out / summary["environment"]["path"])
        self.assertEqual((out / environment["inventory_validator"]["path"]).read_bytes(), self.validator.read_bytes())

    def test_portable_verification_detects_changed_or_missing_nested_cas_body(self):
        objects = self.root / "authored-cas/objects"
        objects.mkdir(parents=True)
        def store(value):
            raw = encoded(value)
            key = sha(raw)
            (objects / key).write_bytes(raw)
            return key
        body = store({"authored": "response"})
        receipt = store({"format_version": 1, "kind": "grist_read", "body": body})
        probe = store({"format_version": 1, "kind": "destination_probe_trace", "receipts": [receipt]})
        report = store({"format_version": 1, "findings": [{"evidence": [probe]}]})
        finish = runner.SystemRun.finish
        def retain_before_finish(run):
            retain_destination_closure(run.evidence, objects.parent, "authored", [report])
            return finish(run)
        for action in ("change", "delete"):
            with self.subTest(action=action), patch.object(runner.SystemRun, "finish", autospec=True,
                                                         side_effect=retain_before_finish):
                out, _ = self.bundle()
                self.assertEqual(verify(out)["status"], "bundle_integrity_and_scoring_verified")
                nested = out / "uncede/native-destination-objects/authored" / body
                if action == "change":
                    nested.write_bytes(b"changed nested body")
                else:
                    nested.unlink()
                with self.assertRaises(ValueError):
                    verify(out)

    def test_supplied_native_input_does_not_claim_executed_native_evidence(self):
        source = self.root / "unexecuted-input"
        source.mkdir()
        out, summary = self.bundle(["--native-source-run", str(source)])
        environment = read_json(out / summary["environment"]["path"])
        self.assertIs(environment["native_source_evidence_available"], True)
        self.assertIs(summary["native_source_evidence"], False)
        self.assertIs(summary["systems"][0]["retained_native_source_evidence"], False)
        bundle = read_json(out / "uncede/results.json")
        self.assertEqual(bundle["evidence_class"], "synthetic_control")
        self.assertIs(bundle["native_source_access"], False)
        self.assertEqual(verify(out)["systems"][0]["native_qualified_cases"]["passed"], 0)

    def test_missing_explicit_helper_rejects_before_output_creation(self):
        for flag in ("--inventory-validator", "--stale-probe-driver"):
            with self.subTest(flag=flag):
                out = self.root / ("rejected-" + flag.removeprefix("--"))
                args = self.arguments(out, [flag, str(self.root / "missing")])
                with patch("sys.argv", args), redirect_stderr(io.StringIO()):
                    with self.assertRaises(SystemExit) as error:
                        runner.main()
                self.assertEqual(error.exception.code, 2)
                self.assertFalse(out.exists())

    def test_native_and_stale_controls_precede_offline_and_restart_is_last(self):
        order = []
        with ExitStack() as stack:
            for name in ("source_gap_controls", "native_edits", "extra_identity_mutants",
                         "adversarial_artifacts", "recovery_controls"):
                stack.enter_context(patch.object(runner.SystemRun, name))
            stack.enter_context(patch.object(runner.SystemRun, "base_cases", return_value=({}, {})))
            stack.enter_context(patch.object(runner.SystemRun, "offline_restore",
                                            side_effect=lambda *_: order.append("offline")))
            for name in ("extended", "operational", "permission", "inventory", "null", "allocation",
                         "native_trace", "stale_trace", "restart"):
                stack.enter_context(patch.object(runner, "execute_" + name + "_controls",
                    side_effect=lambda *_, name=name: order.append(name)))
            self.bundle(setup_result="authored-owned-document")
        self.assertEqual(order[-4:], ["native_trace", "stale_trace", "offline", "restart"])


if __name__ == "__main__":
    unittest.main()
