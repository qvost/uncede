"""The offline destination grant must stay inside the selected disposable workspace."""

from pathlib import Path
import tempfile
import unittest

import offline_destination as offline


class OfflineWorkspaceTests(unittest.TestCase):
    def test_only_selected_workspace_and_new_documents_are_admitted(self):
        with tempfile.TemporaryDirectory() as directory:
            bridge = offline.HostBridge("http://127.0.0.1:1234", "test-only-token", Path(directory), 5)
            try:
                for method, path in (("GET", "/api/workspaces/5/access"),
                                     ("POST", "/api/workspaces/5/import")):
                    bridge.admit(method, path)
                for workspace in (4, 6):
                    for method, suffix in (("GET", "access"), ("POST", "import")):
                        with self.assertRaises(AssertionError):
                            bridge.admit(method, f"/api/workspaces/{workspace}/{suffix}")
                for path in ("/api/docs/historical/access", "/api/docs/historical/force-reload",
                             "/api/workspaces/5/import?other=4", "/api/workspaces/%35/access",
                             "https://example.invalid/api/workspaces/5/import"):
                    with self.assertRaises(AssertionError):
                        bridge.admit("POST", path)
                bridge.documents.add("new-owned")
                bridge.admit("GET", "/api/docs/new-owned/access")
                bridge.admit("POST", "/api/docs/new-owned/force-reload")
            finally:
                bridge.server.server_close()
                bridge.path.unlink(missing_ok=True)

    def test_missing_or_invalid_workspace_is_rejected(self):
        for value in (None, 0, -1, True, "5", 5.0):
            with self.subTest(value=value), self.assertRaises(AssertionError):
                offline.validate_workspace(value)
        self.assertEqual(offline.validate_workspace(5), 5)


if __name__ == "__main__":
    unittest.main()
