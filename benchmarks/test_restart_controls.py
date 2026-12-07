"""Restart receipt admission tests with authored unit evidence only."""

from __future__ import annotations

import copy
import json
from pathlib import Path
from types import SimpleNamespace
import tempfile
import unittest
from unittest.mock import patch

from restart_controls import (REQUIRED_WORKER_CHECKS, admit_restart, execute,
                              restart_environment)
from support import (SOURCE_CUSTOMERS, SOURCE_SOUTH, SOURCE_TASK, SOURCE_TASKS,
                     encoded, sha)


class RestartAdmission(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-restart-unit-")
        self.root = Path(self.temporary.name)
        self.session, self.owner = "unit-session", 42
        self.document = "unitDocument"
        self.old = {"pid": 101, "start_ticks": 10, "boot_id": "unit-boot"}
        self.new = {"pid": 102, "start_ticks": 20, "boot_id": "unit-boot"}
        self.hashes = {"cli": "1" * 64, "harness": "2" * 64, "worker": "3" * 64}
        self.path = f"/api/docs/{self.document}/tables/Tasks/records?hidden=true"
        self.paths = [f"/api/docs/{self.document}/{name}" for name in ("tables", "states", "access")]
        self.paths += [f"/api/docs/{self.document}/tables/{table}/{part}?hidden=true"
            for table in ("Customers", "Tasks") for part in ("columns", "records")]
        self.ready = {"base_url": "http://127.0.0.1:4000", "named_url": "https://grist.uncede.localhost:8443",
                      "owner": {"id": 5}, "manifest": "unit-image"}
        self.write("run.json", {"cli_sha256": self.hashes["cli"], "harness_sha256": self.hashes["harness"],
            "worker_sha256": self.hashes["worker"], "environment_names": ["PATH", "LANG", "GRIST_API_KEY"],
            "argv": ["bwrap", "--unshare-net", "--unshare-pid", "--_worker-config", str(self.root / "worker-config.json")]})
        self.write("worker-config.json", {"out": str(self.root), "socket": str(self.root / "grist-bridge.sock"),
            "host_netns": "net:[1]", "cli": "/unit/uncede"})
        self.write("namespace-process.json", {"exit_code": 0})
        self.write("result.json", {"status": "passed", "document": self.document,
            "whole_managed_backend_process_restart": True, "required_external_successes": 0,
            "source_origin": "synthetic"})
        self.write("namespace/result.json", {"status": "passed", "document": self.document,
            "workspace": 4, "source_origin": "synthetic", "assertions": 34})
        self.write("namespace/assertions.json", [{"name": name, "passed": True}
            for name in sorted(REQUIRED_WORKER_CHECKS)] + [
                {"name": "unit additional retained assertion", "passed": True}
                for _ in range(34 - len(REQUIRED_WORKER_CHECKS))])
        self.write("namespace/network.json", {"namespace": "net:[2]", "host_namespace": "net:[1]",
            "interfaces": [{"ifname": "lo", "flags": ["UP"]}], "ipv4_routes": [{"dev": "lo"}], "ipv6_routes": [],
            "external_tcp_probe": {"target": "1.1.1.1:443", "failed": True, "error": {"errno": 101}},
            "environment_names": ["PATH", "LANG", "GRIST_API_KEY", "PWD"]})
        self.write("host/policy.json", {"workspace": 4, "fixed_grist_origin": self.ready["base_url"],
            "initial_document_allowlist": [], "external_origins_from_request": False, "redirects_followed": False})
        self.write("host/documents.json", {"imported_documents": [self.document]})
        self.write("host/bridge-closed.json", {"socket_removed": True, "thread_stopped": True})
        self.write("namespace/bridge-closed.json", {"loopback_socket_closed": True, "thread_stopped": True})
        self.write("backend-unavailable.json", {"old_supervisor_exited": True, "native_socket_refused": True,
            "old_origin": self.ready["base_url"], "error": {"type": "ConnectionRefusedError", "errno": 111}})
        self.write("restart.json", {"document": self.document, "whole_managed_backend_process_restart": True,
            "old_supervisor": self.old, "new_supervisor": self.new, "old_listener_refused": True,
            "old_origin": self.ready["base_url"], "new_origin": "http://127.0.0.1:4001",
            "named_url": self.ready["named_url"], "full_native_observations_equal": True,
            "observation_paths": self.paths, "before_receipt": "receipts/before.json",
            "release_receipt": "receipts/release.json", "start_receipt": "receipts/start.json"})
        runtime = str(Path(__file__).resolve().parents[1] / ".uncede-work/runtime/grist")
        before = {"app_directory": runtime, "owners": [self.session], "managed": True,
                  "status": "running", "supervisor": self.old}
        self.managed("before", {"records": [before]}, ["status"])
        self.managed("release", {"action": "stopped", "owners": [], "supervisor": self.old}, ["release"])
        self.managed("start", {"action": "started", "managed": True, "status": "running",
            "owners": [self.session], "supervisor": self.new, "url": self.ready["named_url"]}, ["start"])
        index = 0
        for path in self.paths:
            value = {"tables": [{"id": "Customers"}, {"id": "Tasks"}]} if path.endswith("/tables") else {"records": []}
            for _ in range(2):
                index += 1
                self.write(f"host/receipts/{index:04d}-native-http.json", self.native("GET", path, value))
        self.write("host/receipts/0015-native-http.json", self.native("POST", f"/api/docs/{self.document}/force-reload", None))
        final_records = {"Customers": {"records": [{"id": 2, "fields": {"Name": "Offline restored customer"}}]},
                         "Tasks": {"records": [{"id": 1, "fields": {"Estimate": 7, "Double": 14, "Customer": 2}}]}}
        for index, table in enumerate(("Customers", "Tasks"), 16):
            value = self.native("GET", f"/api/docs/{self.document}/tables/{table}/records?hidden=true", final_records[table])
            self.write(f"host/receipts/{index:04d}-native-http.json", value)
            self.write(f"namespace/receipts/{index:04d}-loopback-http.json", value)
        candidate = {"destination": {"document_id": self.document, "base_url": "http://127.0.0.1:4999/"},
                     "capture": "4" * 64, "contract": "5" * 64, "plan": "6" * 64,
                     "tables": [
                         {"source_data_source": SOURCE_CUSTOMERS, "destination_table": "Customers",
                          "properties": [{"source_property": "title", "destination_column": "Name"}],
                          "rows": [{"source_record": SOURCE_SOUTH, "destination_row": 2}]},
                         {"source_data_source": SOURCE_TASKS, "destination_table": "Tasks",
                          "properties": [{"source_property": prop, "destination_column": column}
                              for prop, column in (("estM", "Estimate"), ("calc", "Double"), ("cust", "Customer"))],
                          "rows": [{"source_record": SOURCE_TASK, "destination_row": 1}]}]}
        raw = encoded(candidate)
        objects = self.root / "restored-run/objects"
        objects.mkdir(parents=True)
        (objects / sha(raw)).write_bytes(raw)
        self.write("restored-run/candidate.ref", {"format_version": 1, "kind": "candidate", "digest": sha(raw)})
        report = {"result": {"source_origin": "synthetic", "verdict": "partial",
            "findings": [{"obligation": "snapshot:unit", "status": "matched"}]}}
        self.write("namespace/receipts/0001-cli.json", {"argv": ["/unit/uncede", "check", "--run", str(self.root / "restored-run")],
            "exit_code": 2, "stdout": json.dumps(report), "network_namespace": "net:[2]"})

    def tearDown(self):
        self.temporary.cleanup()

    def write(self, path, value):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(encoded(value))

    def update(self, path, mutate):
        value = json.loads((self.root / path).read_bytes())
        mutate(value)
        self.write(path, value)

    def managed(self, name, value, command):
        self.write("receipts/" + name + ".json", {"argv": ["agent-server", "--session", self.session,
            "--owner-pid", str(self.owner), *command], "exit_code": 0, "stdout": json.dumps(value)})

    def native(self, method, path, body):
        return {"request": {"method": method, "path": path}, "response": {"status": 200, "body": {"json": body}}}

    def admit(self):
        return admit_restart(self.root, self.hashes, self.session, self.owner, self.ready)

    def test_valid_authored_receipts_bind_the_actual_new_origin(self):
        admitted = self.admit()
        self.assertEqual(admitted["new_origin"], "http://127.0.0.1:4001")
        self.assertEqual(admitted["candidate"]["destination"]["base_url"], "http://127.0.0.1:4999/")

    def test_same_supervisor_or_live_old_socket_is_rejected(self):
        self.update("restart.json", lambda v: v.update(new_supervisor=copy.deepcopy(self.old)))
        with self.assertRaisesRegex(ValueError, "supervisor"):
            self.admit()

    def test_claimed_restart_without_refused_listener_receipt_is_rejected(self):
        self.update("backend-unavailable.json", lambda v: v.update(native_socket_refused=False))
        with self.assertRaisesRegex(ValueError, "listener"):
            self.admit()

    def test_native_pre_and_post_restart_reads_must_actually_agree(self):
        self.write("host/receipts/0002-native-http.json", self.native("GET", self.paths[0], {"tables": []}))
        with self.assertRaisesRegex(ValueError, "native observations"):
            self.admit()

    def test_network_policy_alone_cannot_replace_actual_external_denial(self):
        self.update("namespace/network.json", lambda v: v["external_tcp_probe"].update(failed=False))
        with self.assertRaisesRegex(ValueError, "external TCP"):
            self.admit()

    def test_worker_must_have_a_distinct_namespace_and_only_loopback(self):
        self.update("namespace/network.json", lambda v: v.update(namespace=v["host_namespace"]))
        with self.assertRaisesRegex(ValueError, "namespace"):
            self.admit()

    def test_one_missing_worker_assertion_prevents_credit(self):
        checks = json.loads((self.root / "namespace/assertions.json").read_bytes())
        self.write("namespace/assertions.json", checks[:-1])
        with self.assertRaisesRegex(ValueError, "34"):
            self.admit()

    def test_pinned_tool_mismatch_prevents_credit(self):
        self.update("run.json", lambda v: v.update(worker_sha256="0" * 64))
        with self.assertRaisesRegex(ValueError, "pinned"):
            self.admit()

    def test_extra_worker_secret_environment_prevents_credit(self):
        self.update("namespace/network.json", lambda v: v["environment_names"].append("NOTION_TOKEN"))
        with self.assertRaisesRegex(ValueError, "environment"):
            self.admit()

    def test_lifecycle_owner_mismatch_prevents_credit(self):
        self.update("receipts/start.json", lambda v: v.update(argv=["agent-server", "--session", "foreign", "--owner-pid", str(self.owner), "start"]))
        with self.assertRaisesRegex(ValueError, "session"):
            self.admit()

    def test_candidate_binding_corruption_prevents_credit(self):
        path = next((self.root / "restored-run/objects").iterdir())
        path.write_bytes(b'{}')
        with self.assertRaisesRegex(ValueError, "identity"):
            self.admit()

    def test_true_worker_assertions_cannot_hide_a_wrong_actual_formula_output(self):
        for path in ("host/receipts/0017-native-http.json", "namespace/receipts/0017-loopback-http.json"):
            self.update(path, lambda v: v["response"]["body"]["json"]["records"][0]["fields"].update(Double=13))
        with self.assertRaisesRegex(ValueError, "actual native edit"):
            self.admit()

    def test_worker_final_read_must_have_actual_native_corroboration(self):
        self.update("namespace/receipts/0017-loopback-http.json",
            lambda v: v["response"]["body"]["json"]["records"][0]["fields"].update(Double=13))
        with self.assertRaisesRegex(ValueError, "fixed-origin native receipt"):
            self.admit()


class ExplicitOptIn(unittest.TestCase):
    def test_default_execution_never_launches_a_restart(self):
        run = SimpleNamespace(name="uncede", client=object(), workspace=4,
            rows={"O01": {"status": "unavailable", "reason": "not executed"}})
        with patch("restart_controls.subprocess.run") as start:
            self.assertIsNone(execute(run))
        start.assert_not_called()
        self.assertEqual(run.rows["O01"]["status"], "unavailable")

    def test_host_environment_has_only_destination_credentials_and_lifecycle_paths(self):
        source = {"PATH": "/unit/bin", "HOME": "/unit/home", "FNM_DIR": "/unit/fnm",
            "NOTION_TOKEN": "unit-secret", "OPENAI_API_KEY": "unit-secret", "HTTP_PROXY": "unit-proxy"}
        with patch.dict("restart_controls.os.environ", source, clear=True):
            environment = restart_environment("http://127.0.0.1:4000", "unit-destination")
        self.assertEqual(set(environment), {"PATH", "HOME", "FNM_DIR", "LANG", "GRIST_URL", "GRIST_API_KEY"})
        self.assertEqual(environment["GRIST_API_KEY"], "unit-destination")


if __name__ == "__main__":
    unittest.main()
