"""Credential-free instrumentation checks. No servers or native evidence."""

import contextlib
import copy
import json
from pathlib import Path
import sqlite3
import tempfile
import threading
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from gap_controls import TASK_QUERY, fixture_payloads
from operational_controls import (OperationalProxy, execute, prepare, reverse_customer_insertion,
                                  sensitive_actions, validation_rejected)
from support import Evidence, SOURCE_CUSTOMERS, encoded, file_sha, prepare_fixture, read_json, sha


class FixtureVariants(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-operational-unit-")
        self.root = Path(self.temporary.name)
        self.source = prepare_fixture(self.root / "seed", read_json(Path(__file__).with_name("seed-workspace.json")))

    def tearDown(self):
        self.temporary.cleanup()

    def task_bytes(self, path):
        manifest = read_json(path)
        observation = next(item for item in manifest["observations"] if item["request"]["path"] == TASK_QUERY)
        body = path.parent / observation["response"]["body_path"]
        self.assertEqual(file_sha(body), observation["response"]["body_sha256"])
        self.assertEqual(manifest["evidence_kind"], "synthetic_api_fixture")
        self.assertTrue(all(item["synthetic"] is True for item in manifest["observations"]))
        return body.read_bytes()

    def test_nonfinite_preserves_invalid_nan_token_without_null_coercion(self):
        path = prepare(self.source, self.root / "nonfinite", "nonfinite")
        raw = self.task_bytes(path)
        self.assertIn(b'"number":NaN', raw)
        self.assertNotIn(b"Infinity", raw)
        def reject_nonfinite(value):
            raise ValueError("nonfinite token " + value)
        with self.assertRaisesRegex(ValueError, "nonfinite token NaN"):
            json.loads(raw, parse_constant=reject_nonfinite)
        task = json.loads(raw.replace(b'"number":NaN', b'"number":"retained invalid NaN"'))["results"][0]
        self.assertEqual(task["properties"]["Estimate"]["number"], "retained invalid NaN")
        self.assertEqual(task["properties"]["Double"]["formula"]["number"], 6)

    def test_malformed_typed_value_remains_string_without_coercion(self):
        path = prepare(self.source, self.root / "malformed", "malformed")
        task = json.loads(self.task_bytes(path))["results"][0]
        self.assertEqual(task["properties"]["Estimate"]["type"], "number")
        self.assertEqual(task["properties"]["Estimate"]["number"], "three")

    def test_enumeration_reversal_preserves_id_bound_fields_and_pagination(self):
        path = prepare(self.source, self.root / "permuted", "source-order")
        query = f"/v1/data_sources/{SOURCE_CUSTOMERS}/query"
        def pages(source):
            return [(observation, body) for observation, body in fixture_payloads(source)[1]
                    if observation["request"]["path"] == query]
        before, after = pages(self.source), pages(path)
        rows_before = [row for _, page in before for row in page["results"]]
        rows_after = [row for _, page in after for row in page["results"]]
        self.assertEqual(rows_after, list(reversed(rows_before)))
        self.assertEqual({row["id"]: row for row in rows_before}, {row["id"]: row for row in rows_after})
        for (old_observation, old), (new_observation, new) in zip(before, after):
            self.assertEqual(old_observation.get("pagination"), new_observation.get("pagination"))
            self.assertEqual({key: value for key, value in old.items() if key != "results"},
                             {key: value for key, value in new.items() if key != "results"})

    def test_unrelated_rejection_does_not_earn_validation_credit(self):
        for error in ("permission denied", "destination returned HTTP 401", "output directory exists"):
            for variant in ("malformed", "nonfinite"):
                self.assertFalse(validation_rejected({"code": 1, "stderr": error, "result": None}, variant))
        self.assertTrue(validation_rejected({"code": 1, "stderr": "invalid numeric value", "result": None}, "malformed"))
        self.assertTrue(validation_rejected({"code": 1, "stderr": "fixture response body is not JSON: expected value at line 1", "result": None}, "nonfinite"))
        self.assertFalse(validation_rejected({"code": 3, "stderr": "", "result": {"assessment": {"blockers": ["formula operand outside declared exact integer domain"]}}}, "nonfinite"))
        self.assertFalse(validation_rejected({"code": 0, "stderr": "invalid numeric value", "result": None}, "malformed"))


class ScopedInstrumentation(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-proxy-unit-")
        self.root = Path(self.temporary.name)
        self.evidence = Evidence(self.root)
        evidence = self.evidence
        class UnitTransport:
            workspace = 4
            def __init__(self):
                self.owned, self.calls = set(), []
            def register(self, document):
                self.owned.add(document)
            def request(self, method, *segments, payload=None, query=None):
                self.calls.append((method, segments, copy.deepcopy(payload)))
                result = "unit-document" if segments == ("api", "workspaces", "4", "docs") else {"unit_only": True, "actual_test_transport_response": len(self.calls)}
                evidence.put("unit-transport", {"unit_only": True, "response": result}, "unit_transport_receipt")
                return result
        self.client = UnitTransport()

    def tearDown(self):
        self.temporary.cleanup()

    def test_insertion_reversal_keeps_each_explicit_id_with_its_fields(self):
        body = [["BulkAddRecord", "Customers", [1, 2], {"Code": ["north", "south"], "Active": [True, False]}]]
        original = copy.deepcopy(body)
        forwarded, changes = reverse_customer_insertion(body)
        self.assertEqual(body, original)
        self.assertEqual(forwarded[0][2], [2, 1])
        self.assertEqual(forwarded[0][3], {"Code": ["south", "north"], "Active": [False, True]})
        self.assertEqual(changes[0]["requested_ids"], [1, 2])
        with self.assertRaises(ValueError):
            reverse_customer_insertion([["BulkAddRecord", "Customers", [1, 2], {"Code": ["north"]}]])

    def test_out_of_scope_attempt_is_logged_and_never_forwarded(self):
        proxy = OperationalProxy(self.client, self.evidence)
        self.assertIsNone(proxy.server)
        with self.assertRaises(ValueError):
            proxy.forward("POST", "/api/docs/unowned/apply", [["AddRecord", "Tasks", 1, {}]])
        self.assertEqual(self.client.calls, [])
        self.assertEqual(len(proxy.attempts), 1)
        self.assertEqual(proxy.sensitive_attempts, 1)

    def test_recording_does_not_suppress_or_replace_actual_response(self):
        proxy = OperationalProxy(self.client, self.evidence)
        response, dropped = proxy.forward("GET", "/api/profile/user", None)
        self.assertFalse(dropped)
        self.assertEqual(response, {"unit_only": True, "actual_test_transport_response": 1})
        receipt = read_json(self.root / proxy.receipts[-1]["path"])
        self.assertEqual(receipt["native_response"], response)
        self.assertEqual(receipt["native_receipts"][0]["kind"], "unit_transport_receipt")

    def test_permutation_receipt_records_both_requests_and_actual_response(self):
        proxy = OperationalProxy(self.client, self.evidence, "reverse-customers")
        proxy.forward("POST", "/api/workspaces/4/docs", {"name": "unit", "urlId": "unit-alias"})
        body = [["BulkAddRecord", "Customers", [1, 2], {"Code": ["north", "south"]}]]
        response, dropped = proxy.forward("POST", "/api/docs/unit-document/apply", body)
        self.assertFalse(dropped)
        self.assertEqual(self.client.calls[-1][2][0][2], [2, 1])
        receipt = read_json(self.root / proxy.receipts[-1]["path"])
        self.assertEqual(receipt["request"], body)
        self.assertEqual(receipt["forwarded_request"][0][2], [2, 1])
        self.assertEqual(receipt["native_response"], response)

    def test_checker_gate_requires_sealed_candidate_and_complete_effects(self):
        proxy = OperationalProxy(self.client, self.evidence, "checker-gate", self.root)
        proxy.forward("POST", "/api/workspaces/4/docs", {"name": "unit"})
        objects = self.root / "objects"
        objects.mkdir()
        candidate = {"destination": {"document_id": "unit-document"}}
        raw = encoded(candidate)
        (objects / sha(raw)).write_bytes(raw)
        (self.root / "candidate.ref").write_bytes(encoded({"format_version": 1, "kind": "candidate", "digest": sha(raw)}))
        with contextlib.closing(sqlite3.connect(self.root / "run.sqlite")) as db, db:
            db.execute("CREATE TABLE effects(seq INTEGER PRIMARY KEY,completed INTEGER)")
            db.execute("INSERT INTO effects VALUES(0,1)")
        before = len(self.client.calls)
        outcome = []
        worker = threading.Thread(target=lambda: outcome.append(proxy.forward("GET", "/api/profile/user", None)))
        worker.start()
        try:
            self.assertTrue(proxy.gate.wait(2))
            self.assertTrue(proxy.gate_state["completed_import"])
            self.assertEqual(len(self.client.calls), before)
        finally:
            proxy.release_gate.set()
            worker.join(timeout=2)
        self.assertFalse(worker.is_alive())
        self.assertEqual(outcome, [(None, True)])

    def test_unknown_apply_actions_are_conservatively_sensitive(self):
        self.assertEqual(sensitive_actions([["BulkAddRecord", "Tasks", [1], {"Estimate": [3]}]]), 1)
        self.assertEqual(sensitive_actions([["UnknownMutation", "Tasks"]]), 1)
        self.assertEqual(sensitive_actions([["AddTable", "Tasks", []]]), 0)

    def test_insertion_order_alone_does_not_admit_the_full_allocation_case(self):
        rows = {}
        def set_case(case, observations, receipts, elapsed):
            rows[case] = {"status": "executed", "observations": observations}
        run = SimpleNamespace(name="uncede", client=object(), evidence=self.evidence,
                              rows=rows, set_case=set_case)
        with patch("operational_controls.validation", return_value=({}, [])), \
             patch("operational_controls.stale_run", return_value=({}, [])), \
             patch("operational_controls.interrupted_checker", return_value=({}, [])), \
             patch("operational_controls.permutations", return_value=({"allocation_boundary": "same explicit IDs"}, [])):
            execute(run, Path("/unused"))
        self.assertEqual(rows["P05"]["status"], "unavailable")
        self.assertIn("allocation", rows["P05"]["reason"])
        self.assertEqual(rows["V01"]["status"], "executed")


if __name__ == "__main__":
    unittest.main()
