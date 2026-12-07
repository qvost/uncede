"""Test local evidence admission using authored data, never vendor proof."""

import copy
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from native_trace_controls import (BoundedCas, NativeInputs, numeric_query_values,
                                   probe_receipt, retain_destination_closure)
from support import Evidence, encoded, sha


def store(directory, value):
    raw = encoded(value)
    key = sha(raw)
    objects = directory / "objects"
    objects.mkdir(exist_ok=True)
    (objects / key).write_bytes(raw)
    return key


class NativeEvidenceAdmission(unittest.TestCase):
    def test_authored_synthetic_capture_is_rejected_and_tampered_bytes_do_not_parse(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            capture = store(root, {"format_version": 1, "origin": "synthetic"})
            contract = store(root, {"capture": capture})
            for kind, key in (("capture", capture), ("contract", contract)):
                (root / (kind + ".ref")).write_bytes(encoded({"format_version": 1, "kind": kind, "digest": key}))
            with self.assertRaisesRegex(ValueError, "reject synthetic"):
                NativeInputs(root)
            (root / "objects" / capture).write_text('{"origin":"native"}')
            with self.assertRaisesRegex(ValueError, "integrity"):
                NativeInputs(root)

    def test_queries_require_numbers_and_preserve_full_integer_values(self):
        values = [14, -14, 0, -4294967296, 4294967294]
        self.assertEqual(numeric_query_values({"queries": [{"actual": v} for v in values]}), values)
        for value in ("14", True, None, float("inf"), float("nan")):
            with self.assertRaisesRegex(ValueError, "not numeric"):
                numeric_query_values({"queries": [{"actual": value}]} )

    def test_trace_requires_exact_steps_original_source_binding_and_successful_restore(self):
        steps = [{"type": "edit", "edit": {"value": 7}}, {"type": "query", "query": {"property": "x"}}]
        trace = {"kind": "destination_probe_trace", "comparison": "admitted_native_source_trace",
                 "steps": steps, "queries": [{"actual": 14}], "counterexample": None,
                 "forward_writes": 1, "restoration_writes": 1}
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = store(root, {"authored": "source test receipt"})
            key = store(root, trace)
            finding = {"evidence": [source, key]}
            self.assertEqual(probe_receipt(root, finding, source, steps)[0], key)
            with self.assertRaisesRegex(ValueError, "original source trace"):
                probe_receipt(root, {"evidence": [key]}, source, steps)
            for changed in ({"steps": []}, {"restoration_error": "lost reply"},
                            {"comparison": "destination_observation_only"}, {"restoration_writes": 0}):
                bad = copy.deepcopy(trace)
                bad.update(changed)
                bad_key = store(root, bad)
                with self.assertRaisesRegex(ValueError, "not executed and restored"):
                    probe_receipt(root, {"evidence": [source, bad_key]}, source, steps)

    def test_negative_reference_execution_does_not_claim_a_native_trace_comparison(self):
        steps = [{"type": "edit", "edit": {"value": "renamed"}}, {"type": "query", "query": {"type": "reference"}}]
        trace = {"kind": "destination_probe_trace", "comparison": "reference_representation_counterexample",
                 "steps": steps, "queries": [{"actual": "Acme"}], "counterexample": None,
                 "forward_writes": 1, "restoration_writes": 1}
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            key = store(root, trace)
            self.assertEqual(probe_receipt(root, {"evidence": [key]}, "unused", steps,
                                          negative=True, changed=True)[0], key)
            with self.assertRaisesRegex(ValueError, "original source trace"):
                probe_receipt(root, {"evidence": [key]}, "unused", steps, changed=True)


class NativeCasBoundaries(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-cas-unit-")
        self.root = Path(self.temporary.name)

    def tearDown(self):
        self.temporary.cleanup()

    def test_source_graphs_share_one_distinct_object_budget(self):
        first, second = store(self.root, {"authored": 1}), store(self.root, {"authored": 2})
        loader = SimpleNamespace(cas=BoundedCas(self.root))
        capture_graph, trace_graph = {}, {}
        with patch("native_trace_controls.MAX_OBJECTS", 1):
            NativeInputs.object(loader, first, capture_graph)
            NativeInputs.object(loader, first, trace_graph)
            with patch("native_trace_controls.bounded_bytes") as read:
                with self.assertRaisesRegex(ValueError, "aggregate bounds"):
                    NativeInputs.object(loader, second, trace_graph)
                read.assert_not_called()
        self.assertIs(capture_graph[first], trace_graph[first])
        self.assertEqual(loader.cas.bytes, len(capture_graph[first]))
        self.assertNotIn(second, trace_graph)

    def test_remaining_byte_budget_is_checked_before_opening_next_object(self):
        first, second = store(self.root, {"authored": 1}), store(self.root, {"authored": 222})
        sizes = [(self.root / "objects" / key).stat().st_size for key in (first, second)]
        cas = BoundedCas(self.root)
        with patch("native_trace_controls.MAX_TOTAL", sum(sizes) - 1):
            cas.read(first)
            with patch.object(Path, "open", side_effect=AssertionError("oversized object was opened")):
                with self.assertRaisesRegex(ValueError, "bounded regular file"):
                    cas.read(second)
        self.assertEqual(cas.bytes, sizes[0])
        self.assertNotIn(second, cas.objects)

    def test_missing_nested_response_object_prevents_closure_retention(self):
        missing = "a" * 64
        receipt = store(self.root, {"format_version": 1, "kind": "grist_read", "body": missing})
        probe = store(self.root, {"format_version": 1, "kind": "destination_probe_trace", "receipts": [receipt]})
        report = store(self.root, {"format_version": 1, "findings": [{"evidence": [probe]}]})
        evidence = Evidence(self.root / "portable")
        with self.assertRaises(FileNotFoundError):
            retain_destination_closure(evidence, self.root, "authored", [report])
        self.assertEqual(evidence.entries, [])


if __name__ == "__main__":
    unittest.main()
