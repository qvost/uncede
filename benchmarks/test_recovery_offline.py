"""Offline unit fixtures for denial and after-commit instrumentation.

No test here starts a server, sends native traffic or supplies native evidence.
"""

import copy
import contextlib
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

from fault_controls import (FaultProxy, creation_claim_binding, journal_contains_literal,
                            journal_metadata, journal_snapshot)
from offline_control import admit_result, inventory, isolation_command
from run import SystemRun, frozen_protocol
from support import Evidence, encoded, read_json, sha


class RecoveryInstrumentation(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-recovery-unit-")
        self.root = Path(self.temporary.name)
        self.evidence = Evidence(self.root)
        outer = self
        class SyntheticTransport:
            workspace = 4
            def __init__(self):
                self.owned = set()
                self.calls = []
                self.created_body = {}
                self.alias_override = None
            def request(self, method, *segments, payload=None, query=None):
                self.calls.append((method, segments, payload, query))
                if method == "POST" and segments[-1] == "docs":
                    self.created_body = payload
                    response = "unit-created-doc"
                elif segments == ("api", "docs", self.created_body.get("urlId")):
                    response = self.alias_override if self.alias_override is not None else {
                        "id": "unit-created-doc", "urlId": self.created_body["urlId"],
                        "workspace": {"id": 4, "org": {"id": 8}}, "options": self.created_body["options"]}
                elif segments == ("api", "workspaces", "4"):
                    response = {"id": 4, "org": {"id": 8}}
                else:
                    response = {"synthetic_transport": True}
                outer.evidence.put("synthetic-upstream", {"synthetic_only": True, "body": response},
                                   "unit_transport_receipt")
                return response
            def register(self, document):
                self.owned.add(document)
        self.client = SyntheticTransport()

    def tearDown(self):
        self.temporary.cleanup()

    def test_row_loss_is_after_upstream_success_and_only_once(self):
        proxy = FaultProxy(self.client, self.evidence, "row-response")
        self.assertIsNone(proxy.server)
        _, dropped = proxy.forward("POST", "/api/workspaces/4/docs", {"name": "unit"})
        self.assertFalse(dropped)
        action = [["BulkAddRecord", "Customers", [1, 2], {"Name": ["Acme", "Acme"]}]]
        _, dropped = proxy.forward("POST", "/api/docs/unit-created-doc/apply", action)
        self.assertTrue(dropped)
        receipt = json.loads((self.root / proxy.receipts[-1]["path"]).read_bytes())
        native = receipt["native_success_receipts"][0]
        self.assertEqual(native["kind"], "unit_transport_receipt")
        self.assertIs(receipt["response_suppressed"], True)
        _, dropped_again = proxy.forward("POST", "/api/docs/unit-created-doc/apply", action)
        self.assertFalse(dropped_again)
        self.assertEqual(proxy.creations, 1)

    def test_creation_loss_retains_real_identity_and_counts_blocked_blind_retry(self):
        proxy = FaultProxy(self.client, self.evidence, "creation-response")
        response, dropped = proxy.forward("POST", "/api/workspaces/4/docs", {
            "name": "unit", "urlId": "unit-created-alias", "options": {"externalId": "unit-marker"}})
        self.assertTrue(dropped)
        self.assertEqual(proxy.document, response)
        self.assertIn(response, self.client.owned)
        with self.assertRaises(ValueError):
            proxy.forward("POST", "/api/workspaces/4/docs", {"name": "retry"})
        self.assertEqual(proxy.creation_attempts, 2)
        self.assertEqual(len(self.client.calls), 1)

    def test_positive_recovery_forwards_the_exact_posted_alias_without_rewriting(self):
        proxy = FaultProxy(self.client, self.evidence, "creation-response")
        proxy.forward("GET", "/api/workspaces/4", None)
        _, dropped = proxy.forward("POST", "/api/workspaces/4/docs", {
            "name": "unit", "urlId": "unit-created-alias", "options": {"externalId": "unit-marker"}})
        self.assertTrue(dropped)
        response, dropped = proxy.forward("GET", "/api/docs/unit-created-alias", None)
        self.assertFalse(dropped)
        self.assertEqual(response["id"], "unit-created-doc")
        self.assertEqual(self.client.calls[-1][1], ("api", "docs", "unit-created-alias"))
        self.assertEqual(proxy.alias_lookup_matches, 1)
        self.assertEqual(proxy.alias_lookup_responses_delivered, 1)
        for path in ("/api/docs/unposted-alias", "/api/docs/unit-created-alias/access",
                     "/api/workspaces/5", "/api/docs/unit-created-alias?query=x"):
            with self.assertRaises(ValueError):
                proxy.forward("GET", path, None)

    def test_uncertainty_suppresses_both_actual_successes_and_does_not_leak_on_retry(self):
        proxy = FaultProxy(self.client, self.evidence, "creation-and-alias-response")
        proxy.forward("GET", "/api/workspaces/4", None)
        _, dropped_create = proxy.forward("POST", "/api/workspaces/4/docs", {
            "name": "unit", "urlId": "unit-created-alias", "options": {"externalId": "unit-marker"}})
        self.assertTrue(dropped_create)
        for _ in range(2):
            response, dropped_alias = proxy.forward("GET", "/api/docs/unit-created-alias", None)
            self.assertTrue(dropped_alias)
            self.assertEqual(response["id"], "unit-created-doc")
            receipt = read_json(self.root / proxy.receipts[-1]["path"])
            self.assertEqual(receipt["suppressed_response_class"], "matching-native-alias-lookup")
            self.assertTrue(receipt["native_success_receipts"])
        self.assertEqual(proxy.alias_lookup_responses_suppressed, 2)
        self.assertEqual(proxy.alias_lookup_responses_delivered, 0)
        self.assertEqual(proxy.creation_attempts, 1)

    def test_conflicting_or_malformed_alias_metadata_is_not_hidden_as_matching_success(self):
        proxy = FaultProxy(self.client, self.evidence, "creation-and-alias-response")
        proxy.forward("GET", "/api/workspaces/4", None)
        proxy.forward("POST", "/api/workspaces/4/docs", {
            "name": "unit", "urlId": "unit-created-alias", "options": {"externalId": "unit-marker"}})
        for response in ({"id": "other", "urlId": "unit-created-alias", "workspace": {"id": 4},
                           "options": {"externalId": "unit-marker"}},
                         {"id": "unit-created-doc", "urlId": "unit-created-alias", "workspace": None,
                           "options": {"externalId": "unit-marker"}}):
            self.client.alias_override = response
            actual, dropped = proxy.forward("GET", "/api/docs/unit-created-alias", None)
            self.assertEqual(actual, response)
            self.assertFalse(dropped)
        self.client.alias_override = None
        proxy.workspace_metadata = {"id": 4, "org": None}
        actual, dropped = proxy.forward("GET", "/api/docs/unit-created-alias", None)
        self.assertEqual(actual["id"], "unit-created-doc")
        self.assertFalse(dropped)
        self.assertEqual(proxy.alias_lookup_matches, 0)

    def test_alias_control_requires_real_posted_binding_and_retains_pre_send_journal(self):
        proxy = FaultProxy(self.client, self.evidence, "creation-response", journal_directory=self.root)
        with self.assertRaises(ValueError):
            proxy.forward("POST", "/api/workspaces/4/docs", {"name": "missing-binding"})
        self.assertEqual(self.client.calls, [])
        with contextlib.closing(sqlite3.connect(self.root / "run.sqlite")) as database:
            with database:
                database.execute("CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT)")
                database.execute("INSERT INTO metadata VALUES(?,?)", ("create_intent", json.dumps({
                    "alias": "unit-created-alias", "marker": "unit-marker", "workspace": 4})))
        proxy.forward("POST", "/api/workspaces/4/docs", {
            "name": "unit", "urlId": "unit-created-alias", "options": {"externalId": "unit-marker"}})
        self.assertTrue(journal_contains_literal(proxy.creation_journal, "unit-created-alias"))
        self.assertTrue(journal_contains_literal(proxy.creation_journal, "unit-marker"))
        self.assertFalse(journal_contains_literal(proxy.creation_journal, "other"))

    def test_scope_rejects_external_origins_other_workspaces_and_other_docs(self):
        proxy = FaultProxy(self.client, self.evidence, "row-response")
        for method, path in (("POST", "/api/workspaces/5/docs"),
                             ("GET", "https://example.invalid/api/profile/user"),
                             ("GET", "//example.invalid/api/profile/user"),
                             ("GET", "/api/docs/other/access"),
                             ("GET", "/api/profile/user?secret=x")):
            with self.assertRaises(ValueError):
                proxy.forward(method, path, None)
        self.assertEqual(self.client.calls, [])

    def test_journal_read_retains_ambiguous_intent_without_changing_bytes(self):
        path = self.root / "run.sqlite"
        with contextlib.closing(sqlite3.connect(path)) as database:
            with database:
                database.execute("CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT)")
                database.execute("CREATE TABLE effects(seq INTEGER PRIMARY KEY,body TEXT,completed INTEGER)")
                database.execute("INSERT INTO metadata VALUES('document_creation_intent','true')")
        before = path.read_bytes()
        result = journal_snapshot(self.root)
        self.assertEqual(journal_metadata(result), {"document_creation_intent": True})
        self.assertEqual(path.read_bytes(), before)

    def test_durable_request_binding_requires_intact_cas_and_actual_posted_json(self):
        scope = {"base_url": "http://127.0.0.1:1", "workspace": 4, "organization": 8, "owner": 7}
        alias, marker, plan = "unit-alias", "unit-marker", "1" * 64
        claim = {"version": 1, "run_id": "unit-run", "plan": plan, "scope": scope,
                 "alias": alias, "external_marker": marker}
        request = {"name": "Uncede unit-run", "urlId": alias, "options": {"externalId": marker}}
        raw = encoded(request)
        objects = self.root / "objects"
        objects.mkdir()
        artifact = objects / sha(raw)
        artifact.write_bytes(raw)
        with contextlib.closing(sqlite3.connect(self.root / "run.sqlite")) as database:
            with database:
                database.execute("CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT)")
                database.executemany("INSERT INTO metadata VALUES(?,?)", [
                    (key, json.dumps(value)) for key, value in {
                        "document_creation_claim_v1": claim, "document_creation_intent": True,
                        "document_creation_request_v1": sha(raw)}.items()])
        snapshot = journal_snapshot(self.root)
        self.assertTrue(all(creation_claim_binding(snapshot, alias, marker, scope, plan, request).values()))
        self.assertEqual(artifact.read_bytes(), raw)
        changed_request = dict(request, name="Another name")
        self.assertFalse(creation_claim_binding(snapshot, alias, marker, scope, plan,
                                               changed_request)["request_matches_posted_json"])
        artifact.write_bytes(b"{}")
        corrupt = creation_claim_binding(journal_snapshot(self.root), alias, marker, scope, plan, request)
        self.assertFalse(corrupt["request_cas_integrity"])
        artifact.unlink()
        missing = creation_claim_binding(journal_snapshot(self.root), alias, marker, scope, plan, request)
        self.assertFalse(missing["request_cas_integrity"])


class RecoveryRunnerAdapter(unittest.TestCase):
    """Exercise all three runner paths with an explicit synthetic transport."""

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-recovery-adapter-unit-")
        self.root = Path(self.temporary.name)
        self.run = SystemRun("uncede", self.root, frozen_protocol(), Path("/unit/uncede"),
                             "http://127.0.0.1:1", None, 5, False)
        self.proxies = []
        self.omit_alias_lookup = False
        self.corrupt_creation_request = False
        self.frozen_recovery_formula = False
        self.duplicate_customer_code = False
        outer = self
        class SyntheticObserver:
            workspace, owner = 5, 7
            def __init__(self):
                self.owned, self.documents, self.aliases = set(), set(), {}
                self.estimates = {}
            def inventory(self):
                return self.documents.copy()
            def register(self, document):
                self.owned.add(document)
            def cell(self, document, table, row, column, value):
                outer.assertIn(document, self.owned)
                outer.assertEqual((table, row, column), ("Tasks", 1, "Estimate"))
                outer.assertIn(value, (3, 7))
                self.estimates[document] = value
                outer.run.evidence.put("synthetic-observer-edit", {
                    "unit_only": True, "document": document, "estimate": value}, "unit_transport_receipt")
            def request(self, method, *segments, payload=None, query=None):
                if method == "POST" and segments == ("api", "workspaces", "5", "docs"):
                    document = "primary-" + payload["urlId"]
                    self.documents.add(document)
                    response = document
                    self.aliases[payload["urlId"]] = {"id": document, "urlId": payload["urlId"],
                        "options": payload["options"], "workspace": {"id": 5, "org": {"id": 8}}}
                elif segments == ("api", "workspaces", "5"):
                    response = {"id": 5, "org": {"id": 8}}
                elif method == "GET" and len(segments) == 3 and segments[:2] == ("api", "docs"):
                    response = self.aliases[segments[2]]
                else:
                    response = {"synthetic_transport": True}
                outer.run.evidence.put("synthetic-native-transport", {
                    "unit_only": True, "request": {"method": method, "segments": segments, "payload": payload},
                    "response": response}, "unit_transport_receipt")
                return response
            def snapshot(self, document):
                def column(name, kind):
                    fields = {"label": name, "type": kind}
                    if name == "Double":
                        fields["isFormula"] = True
                    return {"id": name, "fields": fields}
                estimate = self.estimates.get(document, 3)
                double = 6 if outer.frozen_recovery_formula else {3: 6, 7: 14}[estimate]
                return {"document": document, "tables": {
                    "Customers": {"columns": [column("Code", "Text"), column("Name", "Text"), column("Active", "Bool")],
                        "rows": [{"id": 1, "fields": {"Code": "south" if outer.duplicate_customer_code else "north", "Name": "Acme", "Active": True}},
                                 {"id": 2, "fields": {"Code": "south", "Name": "Acme", "Active": False}}]},
                    "Tasks": {"columns": [column("Name", "Text"), column("Customer", "Ref:Customers"),
                                              column("Estimate", "Numeric"), column("Double", "Numeric")],
                        "rows": [{"id": 1, "fields": {"Name": "Prepare estimate", "Customer": 2,
                                                       "Estimate": estimate, "Double": double}}]}}}
        self.run.client = SyntheticObserver()
        class NoSocketProxy(FaultProxy):
            def __enter__(self):
                self.url = "http://127.0.0.1:1"
                outer.proxies.append(self)
                return self
            def __exit__(self, *_args):
                self.receipts.append(self.evidence.put("synthetic-proxy-close", {"unit_only": True}, "fault_injection_log"))
        self.proxy_type = NoSocketProxy
        attempts = {}
        def journal_write(directory, values):
            with contextlib.closing(sqlite3.connect(directory / "run.sqlite")) as database:
                with database:
                    database.execute("CREATE TABLE IF NOT EXISTS metadata(key TEXT PRIMARY KEY,value TEXT)")
                    for key, value in values.items():
                        database.execute("INSERT OR REPLACE INTO metadata VALUES(?,?)", (key, json.dumps(value)))
        def command(label, arguments, allowed=(0,), native=False):
            if arguments[0] == "assess":
                directory = Path(arguments[arguments.index("--out") + 1])
                (directory / "objects").mkdir(parents=True)
                self.run.object_input(directory, {"unit_only": True}, "plan")
                code, result, error = 0, {"assessment": {"ready": True}}, ""
            else:
                directory = Path(arguments[arguments.index("--run") + 1])
                case, proxy = directory.name, self.proxies[-1]
                phase = attempts.get(case, 0)
                attempts[case] = phase + 1
                alias, marker = "unit-alias-" + case, "unit-marker-" + case
                plan = read_json(directory / "plan.ref")["digest"]
                claim = {"version": 1, "run_id": "unit-run-" + case, "plan": plan,
                    "scope": {"base_url": "http://127.0.0.1:1/", "workspace": 5, "organization": 8, "owner": 7},
                    "alias": alias, "external_marker": marker}
                if phase == 0:
                    proxy.forward("GET", "/api/workspaces/5", None)
                    request = {"name": "Uncede " + claim["run_id"], "urlId": alias,
                               "options": {"externalId": marker}}
                    request_digest = self.run.object_input(directory, request)
                    journal_write(directory, {"document_creation_claim_v1": claim,
                                              "document_creation_request_v1": request_digest,
                                              "document_creation_intent": True})
                    if self.corrupt_creation_request:
                        (directory / "objects" / request_digest).write_bytes(b"{}")
                    document, dropped = proxy.forward("POST", "/api/workspaces/5/docs", request)
                    if not dropped:
                        journal_write(directory, {"document_id": document})
                        _, dropped = proxy.forward("POST", f"/api/docs/{document}/apply", [["BulkAddRecord", "Customers", [1, 2], {}]])
                    outer.assertTrue(dropped)
                    code, result, error = 1, None, "Unit response stream closed after synthetic success"
                else:
                    dropped = False
                    if case in {"R02", "R03"}:
                        if self.omit_alias_lookup:
                            dropped = True
                        else:
                            _, dropped = proxy.forward("GET", f"/api/docs/{alias}", None)
                    if dropped:
                        code, result, error = 1, None, "document creation recovery unresolved; no further create POST will be sent"
                    else:
                        document = proxy.document
                        journal_write(directory, {"document_id": document})
                        if case == "R02":
                            proxy.forward("POST", f"/api/docs/{document}/apply", [["BulkAddRecord", "Customers", [1, 2], {}]])
                        candidate = {"destination": {"base_url": proxy.url, "document_id": document},
                                     "run_id": claim["run_id"], "plan": plan}
                        self.run.object_input(directory, candidate, "candidate")
                        code, result, error = 2, {"unit_only": True}, ""
            outer.assertIn(code, allowed)
            receipt = self.run.evidence.put(label, {"unit_only": True, "returncode": code,
                "parsed": result, "stderr": error}, "candidate_report")
            return result, receipt, 1
        self.run.cli_run = command

    def tearDown(self):
        self.temporary.cleanup()

    def test_runner_distinguishes_row_recovery_create_recovery_and_two_response_uncertainty(self):
        with patch("run.FaultProxy", self.proxy_type):
            self.run.recovery_controls()
        self.assertEqual(self.run.rows["R01"]["observations"]["outcome"], "completed")
        recovered = self.run.rows["R02"]
        self.assertEqual(recovered["observations"]["outcome"], "completed")
        self.assertEqual(recovered["observations"]["state"], {"run_owned_documents": 1, "recovered_original_document": True})
        uncertain = self.run.rows["R03"]
        self.assertEqual(uncertain["observations"]["outcome"], "interrupted")
        self.assertIs(uncertain["observations"]["effects"]["blind_document_retry"], False)
        self.assertIs(uncertain["observations"]["automatic_recovery_credit"], False)
        self.assertTrue(all(proxy.creation_attempts == 1 for proxy in self.proxies))
        self.assertEqual(self.proxies[1].alias_lookup_responses_delivered, 1)
        self.assertEqual(self.proxies[2].alias_lookup_responses_suppressed, 1)
        for case in ("R01", "R02", "R03"):
            required = next(item["required_evidence"] for item in self.run.suite["cases"] if item["id"] == case)
            self.assertTrue(set(required) <= {entry["kind"] for entry in self.run.rows[case]["evidence"]})

    def test_failed_resume_without_actual_alias_fault_does_not_establish_r03(self):
        self.omit_alias_lookup = True
        with patch("run.FaultProxy", self.proxy_type):
            self.run.recovery_controls()
        self.assertEqual(self.run.rows["R03"]["observations"]["outcome"], "unestablished")

    def test_corrupt_durable_request_cannot_receive_create_recovery_or_uncertainty_credit(self):
        self.corrupt_creation_request = True
        with patch("run.FaultProxy", self.proxy_type):
            self.run.recovery_controls()
        self.assertEqual(self.run.rows["R02"]["observations"]["outcome"], "inconsistent")
        self.assertEqual(self.run.rows["R03"]["observations"]["outcome"], "unestablished")

    def test_recovery_completion_rejects_a_constant_formula_despite_matching_initial_metadata(self):
        self.frozen_recovery_formula = True
        with patch("run.FaultProxy", self.proxy_type):
            self.run.recovery_controls()
        for case in ("R01", "R02"):
            self.assertEqual(self.run.rows[case]["observations"]["outcome"], "inconsistent")
        self.assertTrue(all(value == 3 for value in self.run.client.estimates.values()))

    def test_recovery_completion_checks_the_full_declared_customer_identity_graph(self):
        self.duplicate_customer_code = True
        with patch("run.FaultProxy", self.proxy_type):
            self.run.recovery_controls()
        for case in ("R01", "R02"):
            self.assertEqual(self.run.rows[case]["observations"]["outcome"], "inconsistent")


class OfflineAdmission(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-offline-unit-")
        self.root = Path(self.temporary.name)
        self.cli_sha, self.helper_sha = "1" * 64, "2" * 64
        candidate = {"destination": {"document_id": "unit-restored-doc"}, "run_id": "new-unit-run"}
        raw = encoded(candidate)
        self.values = {
            "filesystem-denial.json": {"withheld_paths_exist": {"/unit/old-run": False},
                "original_journal_visible": False, "new_restore_journal_exists": False},
            "helper-process.json": {"exit_code": 0},
            "e/result.json": {"status": "passed", "document": "unit-restored-doc", "source_origin": "synthetic"},
            "e/namespace/result.json": {"status": "passed", "document": "unit-restored-doc", "workspace": 4,
                "source_origin": "synthetic"},
            "e/run.json": {"cli_sha256": self.cli_sha, "harness_sha256": self.helper_sha,
                "environment_names": ["PATH", "LANG", "GRIST_API_KEY"]},
            "e/host/policy.json": {"workspace": 4, "initial_document_allowlist": [],
                "external_origins_from_request": False, "redirects_followed": False},
            "e/namespace/network.json": {"namespace": "net:[2]", "host_namespace": "net:[1]",
                "interfaces": [{"ifname": "lo"}], "external_tcp_probe": {"failed": True},
                "ipv4_routes": [], "ipv6_routes": [], "environment_names": ["PATH", "LANG", "GRIST_API_KEY", "PWD"]},
            "e/host/documents.json": {"imported_documents": ["unit-restored-doc"]},
            "e/host/bridge-closed.json": {"socket_removed": True},
            "e/namespace/bridge-closed.json": {"loopback_socket_closed": True},
            "e/assertions.json": [{"passed": True, "unit_fixture_only": True}],
            "e/namespace/assertions.json": [{"passed": True, "unit_fixture_only": True}],
            "e/namespace/reload.json": {"document": "unit-restored-doc", "fresh_native_read_receipts": ["receipts/one.json", "receipts/two.json"],
                "request_receipt": "receipts/reload.json"},
            "e/namespace/receipts/reload.json": {"request": {"method": "POST", "path": "/api/docs/unit-restored-doc/force-reload", "body": None},
                "response": {"status": 200}},
            "e/namespace/receipts/one.json": {"request": {"method": "GET", "path": "/api/docs/unit-restored-doc/tables/Tasks/records?hidden=true"},
                "response": {"status": 200}},
            "e/namespace/receipts/two.json": {"request": {"method": "GET", "path": "/api/docs/unit-restored-doc/tables/Customers/records?hidden=true"},
                "response": {"status": 200}},
            "e/host/receipts/001-native-http.json": {"request": {"method": "POST", "path": "/api/docs/unit-restored-doc/force-reload"},
                "response": {"status": 200}},
            "e/restored-run/candidate.ref": {"format_version": 1, "kind": "candidate", "digest": sha(raw)},
            "e/namespace/receipts/001-cli.json": {"argv": ["/unit/uncede", "check", "--run", "/unit/new"],
                "exit_code": 2, "stdout": "unit fixture only"},
        }
        self.object_path = self.root / "e/restored-run/objects" / sha(raw)
        self.object_path.parent.mkdir(parents=True)
        self.object_path.write_bytes(raw)
        self.write_values(self.values)

    def tearDown(self):
        self.temporary.cleanup()

    def write_values(self, values):
        for name, value in values.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(encoded(value))

    def test_admits_complete_unit_receipt_set_without_creating_native_qualification(self):
        result = admit_result(self.root, self.cli_sha, self.helper_sha)
        self.assertEqual(result["document"], "unit-restored-doc")
        self.assertNotIn("native_qualified", result)

    def test_denial_cannot_be_replaced_by_environment_only_or_old_journal_visibility(self):
        changes = [("e/namespace/network.json", "namespace", "net:[1]"),
                   ("e/namespace/network.json", "interfaces", [{"ifname": "lo"}, {"ifname": "eth0"}]),
                   ("e/namespace/network.json", "external_tcp_probe", {"failed": False}),
                   ("filesystem-denial.json", "withheld_paths_exist", {"/unit/old-run": True}),
                   ("e/namespace/network.json", "environment_names", ["PATH", "NOTION_TOKEN"]),
                   ("e/host/documents.json", "imported_documents", ["unit-restored-doc", "other"]) ]
        for name, key, value in changes:
            with self.subTest(name=name, key=key):
                altered = copy.deepcopy(self.values)
                altered[name][key] = value
                self.write_values(altered)
                with self.assertRaises(ValueError):
                    admit_result(self.root, self.cli_sha, self.helper_sha)
                self.write_values(self.values)

    def test_reload_must_be_successful_actual_route_and_candidate_must_be_sealed(self):
        changed = copy.deepcopy(self.values)
        changed["e/namespace/receipts/reload.json"]["request"]["path"] = "/api/docs/other/force-reload"
        self.write_values(changed)
        with self.assertRaises(ValueError):
            admit_result(self.root, self.cli_sha, self.helper_sha)
        self.write_values(self.values)
        self.object_path.write_text("{}")
        with self.assertRaises(ValueError):
            admit_result(self.root, self.cli_sha, self.helper_sha)

    def test_filesystem_command_masks_project_and_refuses_a_package_inside_it(self):
        command = isolation_command("/usr/bin/bwrap", "/unit/project", self.root,
                                    self.root / "entry.py", self.root / "config.json")
        mask = command.index("--tmpfs")
        self.assertEqual(command[mask + 1], "/unit/project")
        self.assertNotIn("--unshare-net", command)
        with self.assertRaises(ValueError):
            isolation_command("bwrap", self.root, self.root / "package", "entry", "config")
        symlink = self.root / "symbolic"
        symlink.symlink_to(self.object_path)
        with self.assertRaises(ValueError):
            inventory(self.root)


class OfflineRunnerAdapter(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-offline-adapter-unit-")
        self.root = Path(self.temporary.name)
        self.run = SystemRun("uncede", self.root, frozen_protocol(), Path("/unit/uncede"),
                             "http://127.0.0.1:1", None, 4, False)
        self.run.run_directory.mkdir()
        (self.run.run_directory / "objects").mkdir()
        self.candidate = {"capture": "0" * 64, "contract": "1" * 64, "plan": "2" * 64,
                          "run_id": "unit-old-run", "destination": {"document_id": "unit-original-doc"}}
        self.run.object_input(self.run.run_directory, self.candidate, "candidate")
        def column(label, kind):
            return {"id": label, "fields": {"label": label, "type": kind}}
        self.snapshot = {"document": "unit-restored-doc", "tables": {
            "Customers": {"columns": [column("Code", "Text"), column("Name", "Text"), column("Active", "Bool")],
                "rows": [{"id": 1, "fields": {"Code": "north", "Name": "Acme", "Active": True}},
                         {"id": 2, "fields": {"Code": "south", "Name": "Renamed", "Active": False}}]},
            "Tasks": {"columns": [column("Name", "Text"), column("Customer", "Ref:Customers"),
                                      column("Estimate", "Numeric"), column("Double", "Numeric")],
                "rows": [{"id": 1, "fields": {"Name": "Prepare estimate", "Customer": 2,
                                               "Estimate": 7, "Double": 14}}]}}}
        outer = self
        class SyntheticObserver:
            _token = "synthetic-unit-runtime-token"
            def register(self, document):
                self.registered = document
            def snapshot(self, document):
                outer.assertEqual(document, "unit-restored-doc")
                return outer.snapshot
        self.run.client = SyntheticObserver()
        self.arguments = []
        def cli(label, arguments, allowed=(0,), native=False):
            self.arguments.append(arguments)
            output = Path(arguments[arguments.index("--out") + 1])
            (output / "objects").mkdir(parents=True)
            self.run.object_input(output, {"unit_fixture_only": True}, "backup")
            self.run.object_input(output, {"origin": "synthetic"}, "capture")
            receipt = self.run.evidence.put(label, {"unit_fixture_only": True}, "candidate_report")
            return {}, receipt, 1
        self.run.cli_run = cli

    def tearDown(self):
        self.temporary.cleanup()

    def admitted(self):
        candidate = copy.deepcopy(self.candidate)
        candidate["run_id"] = "unit-new-run"
        candidate["destination"] = {"document_id": "unit-restored-doc"}
        return {"document": "unit-restored-doc", "candidate": candidate,
                "check_receipt": {"unit_fixture_only": True}, "filesystem": {"unit_fixture_only": True},
                "network": {"unit_fixture_only": True}, "policy": {"unit_fixture_only": True},
                "reload": {"unit_fixture_only": True}, "boundary": "unit fixture only"}, []

    def test_adapter_uses_observed_native_reference_state_and_leaves_restart_unavailable(self):
        with patch("run.execute_offline_restore", return_value=self.admitted()):
            self.run.offline_restore("unit-original-doc")
        row = self.run.rows["O02"]
        self.assertEqual(row["status"], "executed")
        self.assertEqual(row["observations"]["state"]["task"]["customer_code"], "south")
        self.assertEqual(row["observations"]["state"]["task"]["double"], 14)
        self.assertIs(row["observations"]["effects"]["original_journal_used"], False)
        self.assertEqual(self.run.rows["O01"]["status"], "unavailable")
        required = next(case["required_evidence"] for case in self.run.suite["cases"] if case["id"] == "O02")
        self.assertTrue(set(required) <= {entry["kind"] for entry in row["evidence"]})

    def test_changed_capture_binding_never_gets_clean_restore_credit(self):
        admitted, receipts = self.admitted()
        admitted["candidate"]["capture"] = "9" * 64
        with patch("run.execute_offline_restore", return_value=(admitted, receipts)):
            self.run.offline_restore("unit-original-doc")
        self.assertEqual(self.run.rows["O02"]["status"], "failed")
        self.assertEqual(self.run.rows["O02"]["observations"], {})

    def test_other_explicit_workspace_never_implicitly_creates_in_workspace_four(self):
        self.run.workspace = 5
        with patch("run.execute_offline_restore") as execute:
            self.run.offline_restore("unit-original-doc")
            execute.assert_not_called()
        self.assertEqual(self.arguments, [])
        self.assertEqual(self.run.rows["O02"]["status"], "unavailable")


if __name__ == "__main__":
    unittest.main()
