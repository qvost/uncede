"""Offline checks for comparison admission, ordering and immutable receipts."""

import copy
from pathlib import Path
import tempfile
import unittest

from perf_compare import SYSTEMS, summarize
from perf_route import Files


class ComparisonAdmission(unittest.TestCase):
    def fixture(self, root):
        files = Files(root, None)
        builds = {label: {"cli_sha256": label * 8} for label in SYSTEMS}
        manifest = {"sizes": [100], "repetitions": 5, "builds": builds,
                    "inputs": {"100": {"sha256": "fixture"}}, "trials": []}
        profiles = {}
        for excluded, repeat in [(True, 0)] + [(False, value) for value in range(1, 6)]:
            for label in SYSTEMS:
                result = {"status": "passed", "input_sha256": "fixture", "elapsed_ns": (100 if label == "before" else 80) * 1000000,
                          "child_cpu_seconds": 0.01, "phases": {"route": {"executable_sha256": builds[label]["cli_sha256"], "stdout_bytes": 64}},
                          "timed_http": {"errors": 0, "requests": 119}}
                receipt = files.put(f"{label}/{repeat}.json", result)
                manifest["trials"].append({"tasks": 100, "excluded": excluded, "repetition": repeat, "system": label, "result": receipt})
                if excluded:
                    profiles[receipt["path"]] = receipt["sha256"]
        files.put("comparison.json", manifest)
        review = root / "review.json"
        files.put(review.name, {"100": {"profiles": profiles, "limiter": "Synthetic unit fixture, no real performance claim.", "tuned": True}})
        return manifest, review

    def test_profiles_and_five_pairs_cannot_replace_missing_trial_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest, review = self.fixture(root)
            self.assertEqual(summarize(root)["measurements"], {})
            result = summarize(root, review)
            self.assertEqual(result["status"], "inconclusive")
            self.assertEqual(result["measurements"], {})
            self.assertTrue(any("incomplete retained evidence" in gap for gap in result["gaps"]))
            broken = copy.deepcopy(manifest)
            broken["trials"][2:4] = reversed(broken["trials"][2:4])
            Files(root, None).put("comparison.json", broken)
            self.assertEqual(summarize(root, review)["measurements"], {})

    def test_failed_trials_and_changed_receipts_cannot_publish_measurements(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest, review = self.fixture(root)
            trial = manifest["trials"][-1]
            path = root / trial["result"]["path"]
            path.write_text("{}")
            with self.assertRaisesRegex(RuntimeError, "trial result changed"):
                summarize(root, review)
            trial["result"] = Files(root, None).put(trial["result"]["path"], {
                "status": "failed", "input_sha256": "fixture", "phases": {}, "timed_http": {"errors": 1}})
            Files(root, None).put("comparison.json", manifest)
            self.assertEqual(summarize(root, review)["measurements"], {})


if __name__ == "__main__":
    unittest.main()
