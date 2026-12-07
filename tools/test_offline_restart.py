"""Restart authorization failures must stop before any lifecycle mutation."""

import json
from pathlib import Path
import tempfile
import unittest

import offline_restart as restart


class RestartAuthorizationTests(unittest.TestCase):
    def run_guard(self, record, expected):
        with tempfile.TemporaryDirectory() as directory:
            runtime = Path(directory)
            (runtime / "fixture-ready.json").write_text(json.dumps({"base_url": "http://127.0.0.1:1234"}))
            controller = restart.ManagedRestart(runtime, "session-a", 1, None)
            calls = []
            def call(label, arguments):
                calls.append((label, arguments))
                return {"records": record}, "status-receipt"
            controller.call = call
            with self.assertRaisesRegex(AssertionError, expected):
                controller(None, "new-owned-document")
            self.assertEqual(calls, [("before", ["status"])])
            self.assertFalse(controller.completed)

    def test_missing_and_ambiguous_records_cannot_release(self):
        self.run_guard([], "missing or ambiguous")
        with tempfile.TemporaryDirectory() as directory:
            # Every record must refer to the exact selected app directory.
            self.run_guard([{"app_directory": directory}], "missing or ambiguous")

    def test_foreign_owner_cannot_release(self):
        original_call = restart.ManagedRestart.call
        with tempfile.TemporaryDirectory() as directory:
            runtime = Path(directory)
            (runtime / "fixture-ready.json").write_text("{}")
            controller = restart.ManagedRestart(runtime, "session-a", 1, None)
            calls = []
            def call(label, arguments):
                calls.append(label)
                return {"records": [{"app_directory": str(runtime), "managed": True,
                    "status": "running", "keep": False, "owners": ["session-a", "another-session"]}]}, "receipt"
            controller.call = call
            with self.assertRaisesRegex(AssertionError, "another owner's"):
                controller(None, "new-owned-document")
            self.assertEqual(calls, ["before"])
        self.assertIs(restart.ManagedRestart.call, original_call)

    def test_kept_preview_cannot_release(self):
        with tempfile.TemporaryDirectory() as directory:
            runtime = Path(directory)
            (runtime / "fixture-ready.json").write_text("{}")
            controller = restart.ManagedRestart(runtime, "session-a", 1, None)
            controller.call = lambda *_: ({"records": [{"app_directory": str(runtime),
                "managed": True, "status": "running", "keep": True}]}, "receipt")
            with self.assertRaisesRegex(AssertionError, "retained preview"):
                controller(None, "new-owned-document")


if __name__ == "__main__":
    unittest.main()
