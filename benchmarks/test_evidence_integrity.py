"""Structural closure limits and publication, using authored local objects."""

import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from evidence_integrity import BoundedCas, artifact_dependencies, bounded_bytes, retain_closure
from support import Evidence, encoded, sha


class IntegrityClosure(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-integrity-")
        self.root = Path(self.temporary.name)
        self.source = self.root / "source"
        (self.source / "objects").mkdir(parents=True)
        self.evidence = Evidence(self.root / "portable")

    def tearDown(self):
        self.temporary.cleanup()

    def store(self, value):
        raw = encoded(value)
        key = sha(raw)
        (self.source / "objects" / key).write_bytes(raw)
        return key

    def test_unversioned_stale_receipts_include_all_bound_graphs_and_bodies(self):
        body = self.store({"original_native_response": "authored"})
        request = self.store({"kind": "stale_probe_native_request", "body": body})
        source = self.store({"format_version": 1, "observations": [{"response": {"body": body}}]})
        probe = self.store({"format_version": 1, "kind": "destination_probe_trace", "receipts": [request]})
        report = self.store({"format_version": 1, "findings": [{"evidence": [probe, source]}]})
        binding = self.store({"kind": "stale_probe_state_binding", "source_trace": source,
            "positive_evaluation": report, "positive_destination_probe": probe, "native_requests": [request]})
        receipts = retain_closure(self.evidence, self.source, "stale", [report, binding], purpose="stale")
        index = json.loads((self.evidence.root / receipts[0]["path"]).read_bytes())
        self.assertEqual(index["distinct_objects"], 6)
        self.assertEqual(set(index["dependencies"]), {body, request, source, probe, report, binding})
        self.assertEqual(index["dependencies"][request], [body])
        self.assertEqual(len(self.evidence.entries), 7)
        self.assertEqual(self.evidence.bytes, sum((self.evidence.root / x["path"]).stat().st_size
                                                for x in self.evidence.entries))

    def test_destination_observation_retains_receipt_edges_and_fails_closed(self):
        body = self.store({"rows": [{"id": 1}]})
        receipt = self.store({"format_version": 1, "kind": "grist_read", "body": body})
        observation = self.store({"format_version": 1, "kind": "destination_observation",
                                  "receipts": [receipt]})
        self.assertEqual(artifact_dependencies(json.loads(
            (self.source / "objects" / observation).read_bytes())), [receipt])
        retained = retain_closure(self.evidence, self.source, "destination", [observation],
                                  purpose="destination-observation")
        index = json.loads((self.evidence.root / retained[0]["path"]).read_bytes())
        self.assertEqual(set(index["dependencies"]), {observation, receipt, body})
        malformed = self.store({"format_version": 1, "kind": "destination_observation",
                                "receipts": ["a" * 64]})
        with self.assertRaises(FileNotFoundError):
            retain_closure(self.evidence, self.source, "malformed", [malformed],
                           purpose="destination-observation")
        (self.source / "objects" / receipt).write_bytes(b"tampered receipt")
        with self.assertRaisesRegex(ValueError, "integrity"):
            retain_closure(self.evidence, self.source, "tampered", [observation],
                           purpose="destination-observation")
        self.assertFalse((self.evidence.root / "malformed").exists())
        self.assertFalse((self.evidence.root / "tampered").exists())

    def test_destination_observation_known_kind_rejects_versions_and_receipt_shapes_before_generic_guard(self):
        valid = {"kind": "destination_observation", "format_version": 1, "receipts": []}
        values = [
            {k: v for k, v in valid.items() if k != "format_version"},
            {**valid, "format_version": 2},
            {**valid, "format_version": "1"},
            {**valid, "format_version": True},
            {**valid, "format_version": 1.0},
            {k: v for k, v in valid.items() if k != "receipts"},
            {**valid, "receipts": None},
            {**valid, "receipts": {}},
            {**valid, "receipts": "a" * 64},
            {**valid, "receipts": ["bad"]},
            {**valid, "receipts": ["A" * 64]},
            {**valid, "receipts": [7]},
            {**valid, "receipts": [None]},
            {**valid, "receipts": [{}]},
            {**valid, "receipts": [[]]},
        ]
        for value in values:
            with self.subTest(value=value):
                with self.assertRaises(ValueError):
                    artifact_dependencies(value)
        self.assertEqual(artifact_dependencies({"kind": "other", "format_version": 2}), [])

    def test_shared_and_flat_findings_keep_all_direct_extras_receipts_and_bodies(self):
        bodies = [self.store({"raw_response": index}) for index in [1, 2]]
        receipts = [self.store({"format_version": 1, "kind": "grist_read", "body": body})
                    for body in bodies]
        sequence = [receipts[1], receipts[0], receipts[1]]
        bundle = self.store({"format_version": 1, "kind": "destination_observation",
                             "receipts": sequence})
        extra = self.store({"direct_extra": "unchanged"})
        shared = self.store({"format_version": 1, "findings": [{"evidence": [bundle, extra]}]})
        flat = self.store({"format_version": 1, "findings": [{"evidence": [*sequence, extra]}]})
        shared_edges = BoundedCas(self.source).closure([shared])
        flat_edges = BoundedCas(self.source).closure([flat])
        self.assertEqual(set(shared_edges), {shared, bundle, extra, *receipts, *bodies})
        self.assertEqual(set(flat_edges), {flat, extra, *receipts, *bodies})
        self.assertEqual(shared_edges[bundle], sorted(receipts))
        self.assertEqual(shared_edges[shared], sorted([bundle, extra]))
        retained = retain_closure(self.evidence, self.source, "shared", [shared], purpose="test")
        index = json.loads((self.evidence.root / retained[0]["path"]).read_bytes())
        self.assertEqual(index["dependencies"], shared_edges)
        self.assertEqual(json.loads((self.evidence.root / "shared" / bundle).read_bytes())["receipts"],
                         sequence)

    def test_normalized_evaluation_keeps_each_result_evidence_edge(self):
        body = self.store({"response": "retained"})
        receipt = self.store({"format_version": 1, "kind": "grist_read", "body": body})
        capture, contract, candidate = (
            self.store({"fixture": label}) for label in ("capture", "contract", "candidate")
        )
        evaluation = self.store({"format_version": 1, "evaluation_encoding": "finding_dictionary_v1",
            "capture": capture, "contract": contract, "candidate": candidate,
            "finding_results": [{"status": "matched", "detail": "same", "evidence": [receipt]}],
            "findings": [{"obligation": "record:one", "result": 0},
                         {"obligation": "record:two", "result": 0}]})
        dependencies = set(artifact_dependencies(json.loads((self.source / "objects" / evaluation).read_bytes())))
        self.assertEqual(dependencies, {capture, contract, candidate, receipt})
        closure = BoundedCas(self.source).closure([evaluation])
        self.assertEqual(set(closure), {evaluation, capture, contract, candidate, receipt, body})

    def test_shared_bundle_missing_tampered_or_indirect_nested_objects_never_publish(self):
        body = self.store({"raw_response": "authored original body"})
        receipt = self.store({"format_version": 1, "kind": "grist_read", "body": body})
        bundle = self.store({"format_version": 1, "kind": "destination_observation",
                             "receipts": [receipt]})
        report = self.store({"format_version": 1, "findings": [{"evidence": [bundle]}]})
        for location, key in [("bundle", bundle), ("receipt", receipt), ("body", body)]:
            path = self.source / "objects" / key
            raw = path.read_bytes()
            for action in ["missing", "tampered", "symlink"]:
                name = location + "-" + action
                with self.subTest(location=location, action=action):
                    path.unlink()
                    if action == "tampered":
                        path.write_bytes(b"modified evidence")
                    elif action == "symlink":
                        saved = self.root / name
                        saved.write_bytes(raw)
                        path.symlink_to(saved)
                    with self.assertRaises((ValueError, FileNotFoundError)):
                        retain_closure(self.evidence, self.source, name, [report], purpose="test")
                    self.assertFalse((self.evidence.root / name).exists())
                    if path.exists() or path.is_symlink():
                        path.unlink()
                    path.write_bytes(raw)
        self.assertEqual(self.evidence.entries, [])
        self.assertEqual(self.evidence.bytes, 0)

    def test_stage_failure_never_publishes_a_partial_success_or_spends_budget(self):
        body = self.store({"response": 1})
        receipt = self.store({"format_version": 1, "kind": "grist_read", "body": body})
        original = Evidence.write
        writes = []
        def fail_second(writer, *arguments):
            writes.append(arguments[0])
            if len(writes) == 2:
                raise OSError("authored disk failure")
            return original(writer, *arguments)
        with patch.object(Evidence, "write", fail_second):
            with self.assertRaisesRegex(OSError, "disk failure"):
                retain_closure(self.evidence, self.source, "failed", [receipt], purpose="test")
        self.assertFalse((self.evidence.root / "failed").exists())
        self.assertEqual(self.evidence.entries, [])
        self.assertEqual(self.evidence.bytes, 0)
        self.assertTrue((self.source / "objects" / body).exists())
        self.assertEqual(list(self.evidence.root.glob(".closure-*")), [])

    def test_remaining_budget_prevents_open_and_duplicate_roots_do_not_spend_twice(self):
        first, second = self.store({"response": 1}), self.store({"response": 222})
        cas = BoundedCas(self.source)
        size = (self.source / "objects" / first).stat().st_size
        with patch("evidence_integrity.MAX_TOTAL", size):
            self.assertEqual(set(cas.closure([first, first])), {first})
            with patch("evidence_integrity.os.open", side_effect=AssertionError("must not open")):
                with self.assertRaisesRegex(ValueError, "aggregate bounds"):
                    cas.read(second)
        self.assertEqual(cas.bytes, size)

    def test_hash_looking_values_are_not_edges_and_known_missing_edges_fail(self):
        missing = "a" * 64
        self.assertEqual(artifact_dependencies({"format_version": 1, "compiler": missing,
                                                "fingerprint": missing, "value": missing}), [])
        request = self.store({"kind": "stale_probe_native_request", "body": missing})
        with self.assertRaises(FileNotFoundError):
            retain_closure(self.evidence, self.source, "missing", [request], purpose="test")
        self.assertEqual(self.evidence.entries, [])
        self.assertFalse((self.evidence.root / "missing").exists())

    def test_symlinks_and_post_capture_mutation_do_not_pass_integrity(self):
        key = self.store({"response": "original"})
        object_path = self.source / "objects" / key
        saved = self.source / "saved"
        object_path.rename(saved)
        object_path.symlink_to(saved)
        with self.assertRaisesRegex(ValueError, "regular file"):
            bounded_bytes(object_path)
        object_path.unlink()
        object_path.write_bytes(b"changed bytes")
        with self.assertRaisesRegex(ValueError, "integrity"):
            BoundedCas(self.source).read(key)

    def test_backup_blob_and_plan_nested_archive_edges_are_required(self):
        raw = b"SQLite format 3\0authored standalone closure test"
        blob = sha(raw)
        (self.source / "objects" / blob).write_bytes(raw)
        archive = self.store({"archived": "original bytes"})
        mapping = {"properties": [{"disposition": {"type": "archived", "blob": archive}}]}
        plan = self.store({"format_version": 1, "tables": [{"mapping": mapping}]})
        candidate = self.store({"format_version": 1, "plan": plan, "tables": [mapping]})
        extra = self.store({"additional_evidence": True})
        backup = self.store({"format_version": 1, "candidate": candidate,
                             "document_blob": blob, "evidence_roots": [extra]})
        receipts = retain_closure(self.evidence, self.source, "backup", [backup], purpose="backup")
        index = json.loads((self.evidence.root / receipts[0]["path"]).read_bytes())
        self.assertEqual(set(index["dependencies"]), {backup, candidate, plan, archive, extra, blob})
        self.assertEqual(index["dependencies"][plan], [archive])
        for action in ("changed", "deleted"):
            with self.subTest(action=action):
                path = self.source / "objects" / blob
                if action == "changed":
                    path.write_bytes(b"mutated SQLite bytes")
                else:
                    path.unlink()
                with self.assertRaises((ValueError, FileNotFoundError)):
                    retain_closure(self.evidence, self.source, action, [backup], purpose="backup")
                self.assertFalse((self.evidence.root / action).exists())


if __name__ == "__main__":
    unittest.main()
