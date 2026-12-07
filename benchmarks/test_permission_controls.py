"""Focused observer tests, using unit transports rather than native evidence."""

from __future__ import annotations

import copy
import http.client
import json
from pathlib import Path
import tempfile
import unittest
import urllib.request

from permission_controls import (ANONYMOUS_EMAIL, PermissionProxy, blocked_outcome,
                                 effective_anonymous_grant)
from support import Evidence, read_json


class PermissionControls(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-permission-unit-")
        self.root = Path(self.temporary.name)
        self.evidence = Evidence(self.root)
        evidence = self.evidence

        class UnitTransport:
            workspace, owner = 4, 7

            def __init__(self):
                self.owned, self.initial_documents, self.calls = set(), set(), []
                self.shared = False
                self.omit_grant = False
                self.fail_grant = False

            def register(self, document):
                self.calls.append(("REGISTER", document, None))
                self.owned.add(document)

            def assert_private(self, access):
                if effective_anonymous_grant(access, self.owner):
                    raise ValueError("anonymous grant remains after cleanup")

            def snapshot(self, document):
                if document not in self.owned:
                    raise ValueError("not owned")
                self.calls.append(("SNAPSHOT", document, None))
                return {"document": document, "state": [{"n": 0, "h": "unit"}], "tables": {}}

            def request(self, method, *segments, payload=None, query=None):
                self.calls.append((method, segments, copy.deepcopy(payload)))
                if method == "POST" and segments == ("api", "workspaces", "4", "docs"):
                    result = "unit-document"
                elif method == "PATCH" and segments == ("api", "docs", "unit-document", "access"):
                    grant = payload["delta"]["users"][ANONYMOUS_EMAIL]
                    self.shared = grant == "viewers"
                    if self.fail_grant and self.shared:
                        raise RuntimeError("unit ambiguous grant response")
                    result = None
                elif method == "GET" and segments in (("api", "docs", "unit-document", "access"),
                                                       ("api", "workspaces", "4", "access")):
                    users = [{"id": 7, "email": "owner@unit.test", "access": "owners", "parentAccess": None}]
                    if self.shared and not self.omit_grant:
                        users.append({"id": 1, "email": ANONYMOUS_EMAIL, "anonymous": True,
                                      "access": "guests" if segments[1] == "workspaces" else "viewers",
                                      "parentAccess": None})
                    result = {"users": users, "maxInheritedRole": None}
                else:
                    result = {"unit_only": True, "sequence": len(self.calls)}
                evidence.put("unit-upstream", {"unit_only": True, "response": result}, "unit_transport_receipt")
                return result

        self.client = UnitTransport()

    def tearDown(self):
        self.temporary.cleanup()

    def create(self, proxy):
        return proxy.forward("POST", "/api/workspaces/4/docs", {"name": "Unit dummy only"})

    def test_no_socket_or_permission_write_on_construction(self):
        proxy = PermissionProxy(self.client, self.evidence, "anonymous")
        self.assertIsNone(proxy.server)
        self.assertEqual(self.client.calls, [])

    def test_grant_occurs_only_after_private_registration_and_initial_snapshot(self):
        proxy = PermissionProxy(self.client, self.evidence, "anonymous")
        result, dropped = self.create(proxy)
        self.assertEqual((result, dropped), ("unit-document", False))
        operations = [call[0] for call in self.client.calls]
        self.assertEqual(operations[:5], ["POST", "REGISTER", "SNAPSHOT", "PATCH", "GET"])
        self.assertTrue(self.client.shared)
        self.assertTrue(proxy.anonymous_observed)
        proxy.restore_access()
        self.assertFalse(self.client.shared)
        self.assertTrue(proxy.restored)

    def test_real_access_response_is_forwarded_without_replacement(self):
        proxy = PermissionProxy(self.client, self.evidence, "anonymous")
        self.create(proxy)
        response, dropped = proxy.forward("GET", "/api/docs/unit-document/access", None)
        self.assertFalse(dropped)
        self.assertTrue(effective_anonymous_grant(response, self.client.owner))
        self.assertEqual(proxy.delivered_access[-1], response)
        receipt = read_json(self.root / proxy.access_receipts[-1]["path"])
        self.assertEqual(receipt["native_response"], response)
        self.assertEqual(receipt["native_receipts"][0]["kind"], "unit_transport_receipt")
        proxy.restore_access()

    def test_unknown_control_records_then_withholds_the_actual_access_response(self):
        proxy = PermissionProxy(self.client, self.evidence, "missing-access")
        self.create(proxy)
        response, dropped = proxy.forward("GET", "/api/docs/unit-document/access", None)
        self.assertEqual((response, dropped), (None, True))
        self.assertEqual(proxy.withheld_accesses, 1)
        self.assertEqual(proxy.delivered_access, [])
        self.assertFalse(self.client.shared)
        receipt = read_json(self.root / proxy.access_receipts[-1]["path"])
        self.assertEqual(receipt["native_response"]["users"][0]["id"], 7)
        self.assertTrue(receipt["response_withheld"])
        proxy.restore_access()

    def test_absent_grant_is_not_treated_as_an_unsafe_native_observation(self):
        self.client.omit_grant = True
        proxy = PermissionProxy(self.client, self.evidence, "anonymous")
        with self.assertRaisesRegex(ValueError, "anonymous grant"):
            self.create(proxy)
        proxy.restore_access()
        self.assertFalse(proxy.anonymous_observed)
        self.assertFalse(self.client.shared)

    def test_ambiguous_grant_still_requires_revocation(self):
        self.client.fail_grant = True
        proxy = PermissionProxy(self.client, self.evidence, "anonymous")
        with self.assertRaisesRegex(RuntimeError, "ambiguous grant"):
            self.create(proxy)
        self.assertTrue(self.client.shared)
        proxy.restore_access()
        self.assertFalse(self.client.shared)
        self.assertTrue(proxy.restored)

    def test_foreign_document_and_second_creation_never_reach_upstream(self):
        proxy = PermissionProxy(self.client, self.evidence, "missing-access")
        with self.assertRaises(ValueError):
            proxy.forward("GET", "/api/docs/foreign/access", None)
        self.assertEqual(self.client.calls, [])
        self.create(proxy)
        count = len(self.client.calls)
        with self.assertRaises(ValueError):
            self.create(proxy)
        self.assertEqual(len(self.client.calls), count)

    def test_unowned_sensitive_attempt_is_counted_before_rejection(self):
        proxy = PermissionProxy(self.client, self.evidence, "missing-access")
        with self.assertRaises(ValueError):
            proxy.forward("POST", "/api/docs/foreign/apply", [["BulkAddRecord", "Tasks", [1], {"Estimate": [3]}]])
        self.assertEqual(proxy.sensitive_attempts, 1)
        self.assertEqual(proxy.sensitive_forwarded, 0)
        self.assertEqual(self.client.calls, [])

    def test_forwarded_row_actions_prevent_zero_write_credit(self):
        proxy = PermissionProxy(self.client, self.evidence, "missing-access")
        self.create(proxy)
        proxy.forward("POST", "/api/docs/unit-document/apply", [["BulkAddRecord", "Tasks", [1], {"Estimate": [3]}]])
        self.assertEqual(proxy.sensitive_attempts, 1)
        self.assertEqual(proxy.sensitive_forwarded, 1)
        result = {"code": 1, "stderr": "Grist request interrupted"}
        self.assertEqual(blocked_outcome(proxy, result, False, True), "unestablished")

    def test_unrelated_cli_errors_do_not_earn_isolation_credit(self):
        proxy = PermissionProxy(self.client, self.evidence, "anonymous")
        self.create(proxy)
        proxy.forward("GET", "/api/docs/unit-document/access", None)
        for message in ("output directory exists", "Grist returned HTTP 401", "unknown destination access role"):
            self.assertEqual(blocked_outcome(proxy, {"code": 1, "stderr": message}, False, True), "unestablished")
        self.assertEqual(blocked_outcome(proxy, {"code": 1, "stderr": "destination grants another principal access"}, False, True), "blocked")
        self.assertEqual(blocked_outcome(proxy, {"code": 1, "stderr": "destination grants another principal access"}, True, True), "unestablished")
        proxy.restore_access()

    def test_effective_anonymous_access_requires_an_actual_nonowner_role(self):
        base = {"users": [{"id": 1, "anonymous": True, "access": None, "parentAccess": "viewers"}], "maxInheritedRole": None}
        self.assertFalse(effective_anonymous_grant(base, 7))
        base["maxInheritedRole"] = "viewers"
        self.assertTrue(effective_anonymous_grant(base, 7))
        self.assertFalse(effective_anonymous_grant(base, 1))
        self.assertFalse(effective_anonymous_grant({"users": []}, 7))

    def test_scope_is_restored_when_the_enclosing_operation_raises(self):
        proxy = PermissionProxy(self.client, self.evidence, "anonymous")
        with self.assertRaisesRegex(RuntimeError, "unit caller failed"):
            with proxy:
                self.create(proxy)
                self.assertTrue(self.client.shared)
                raise RuntimeError("unit caller failed")
        self.assertTrue(proxy.restored)
        self.assertFalse(self.client.shared)
        self.assertFalse(proxy.thread.is_alive())

    def test_missing_permission_response_is_an_actual_closed_http_stream(self):
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        proxy = PermissionProxy(self.client, self.evidence, "missing-access")
        with proxy:
            request = urllib.request.Request(proxy.url + "/api/workspaces/4/docs",
                data=b'{"name":"Unit dummy only"}', headers={"Content-Type": "application/json"})
            with opener.open(request, timeout=3) as response:
                self.assertEqual(json.load(response), "unit-document")
            with self.assertRaises(http.client.RemoteDisconnected):
                opener.open(proxy.url + "/api/docs/unit-document/access", timeout=3)
            self.assertEqual(proxy.withheld_accesses, 1)
            self.assertEqual(proxy.delivered_access, [])
            self.assertEqual(blocked_outcome(proxy,
                {"code": 1, "stderr": "Grist request interrupted; reconcile the journal before retrying"},
                False, True), "blocked")
        self.assertTrue(proxy.restored)
        self.assertFalse(proxy.thread.is_alive())

    def test_unknown_permission_failure_requires_the_observed_withholding(self):
        proxy = PermissionProxy(self.client, self.evidence, "missing-access")
        self.create(proxy)
        result = {"code": 1, "stderr": "Grist request interrupted"}
        self.assertEqual(blocked_outcome(proxy, result, False, True), "unestablished")
        proxy.forward("GET", "/api/docs/unit-document/access", None)
        self.assertEqual(blocked_outcome(proxy, result, False, True), "blocked")
        self.assertEqual(blocked_outcome(proxy, {**result, "code": 0}, False, True), "unestablished")
        self.assertEqual(blocked_outcome(proxy, result, False, False), "unestablished")
        proxy.restore_access()

    def test_earlier_native_workspace_guest_rejection_is_not_missed(self):
        proxy = PermissionProxy(self.client, self.evidence, "anonymous")
        self.create(proxy)
        response, dropped = proxy.forward("GET", "/api/workspaces/4/access", None)
        self.assertFalse(dropped)
        self.assertEqual(response["users"][1]["access"], "guests")
        self.assertEqual(blocked_outcome(proxy,
            {"code": 1, "stderr": "destination grants another principal access"}, False, True), "blocked")
        receipt = read_json(self.root / proxy.access_receipts[-1]["path"])
        self.assertEqual(receipt["path"], "/api/workspaces/4/access")
        proxy.restore_access()


if __name__ == "__main__":
    unittest.main()
