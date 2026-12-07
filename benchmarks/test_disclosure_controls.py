"""Disclosure observations must come from captured transformations and findings."""

from pathlib import Path
import tempfile
import unittest

from run import SystemRun, frozen_protocol


class DisclosureControls(unittest.TestCase):
    def test_missing_report_does_not_create_an_unresolved_finding(self):
        with tempfile.TemporaryDirectory() as directory:
            run = SystemRun("uncede", Path(directory), frozen_protocol(), Path("/unused"), None, None, 4, False)
            inspected = {"capture": "a" * 64, "manifest": {"observations": [
                {"id": "query", "transformations": ["Opaque cursor redacted"]}]}}
            receipt = run.evidence.put("inspect", inspected, "candidate_report")
            run.execute_local_disclosure(inspected, receipt)
            case = run.rows["D01"]
            self.assertEqual(case["observations"]["findings"], {})
            self.assertTrue(case["observations"]["disclosure"]["transformed_observations"])
            self.assertIn("redaction_manifest", {item["kind"] for item in case["evidence"]})
            for status in ("unresolved", "changed", "matched"):
                run.report = {"result": {"findings": [{"obligation": "source:native_channel_byte_equality", "status": status}]}}
                run.initial_report_evidence = [receipt]
                run.execute_local_disclosure(inspected, receipt)
                self.assertEqual(run.rows["D01"]["observations"]["findings"]["native_channel_byte_equality"], status)


if __name__ == "__main__":
    unittest.main()
