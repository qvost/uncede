"""Authored offline protocol controls. These tests establish no native admission."""

import copy
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "v1"))
from collect_source import merge_objects
from evidence_integrity import retain_closure
from inputs import SourceInputs, validate_literal_schema
from protocol import PROFILE, admission_binding, admitted_ids, manifest
from score_v1 import score_verified
from support import Evidence, encoded, sha
from verify_v1 import Portable, backup_roots, declared_edges, physical_findings, validate_source_view


class AdmissionProtocol(unittest.TestCase):
    def setUp(self):
        self.run = {"campaign": "authored-local-control", "system": "uncede", "freeze": {"literal": "fixed"},
                    "tools": {"checker": {"sha256": "a" * 64}}, "bindings_sha256": "b" * 64,
                    "source_roots": {"schema": "c" * 64},
                    "cases": [{"id": "H01", "status": "complete", "channel": "native_pending",
                               "execution_channel": "current_native", "expected": {"snapshot:a": "matched"},
                               "roots": {"candidate": "d" * 64}}]}
        self.index = "e" * 64

    def decision(self):
        return {"format_version": 1, "kind": "coordinator_native_admission", "reviewed": True,
                "binding": admission_binding(self.run, self.index),
                "cases": [{"id": "H01", "obligations": ["snapshot:a"],
                           "roots": copy.deepcopy(self.run["cases"][0]["roots"])}]}

    def test_native_flags_and_hashes_cannot_self_admit(self):
        self.run["native"] = self.run["native_qualified"] = True
        self.assertEqual(admitted_ids(self.run, self.index), {})
        self.assertEqual(admitted_ids(self.run, self.index, self.decision()), {"H01": {"snapshot:a"}})

    def test_changed_expectation_seal_tools_or_roots_cannot_reuse_decision(self):
        for key, value in [("bindings_sha256", "f" * 64), ("tools", {}), ("source_roots", {})]:
            with self.subTest(key=key):
                decision = self.decision()
                changed = copy.deepcopy(self.run)
                changed[key] = value
                with self.assertRaisesRegex(ValueError, "different campaign"):
                    admitted_ids(changed, self.index, decision)
        with self.assertRaisesRegex(ValueError, "different campaign"):
            admitted_ids(self.run, "f" * 64, self.decision())

    def test_hybrid_failed_and_unknown_obligations_never_acquire_native_credit(self):
        for update in [{"channel": "synthetic"}, {"channel": "hybrid"}, {"status": "failed"},
                       {"execution_channel": "historical_replay"}]:
            with self.subTest(update=update):
                changed = copy.deepcopy(self.run)
                changed["cases"][0].update(update)
                decision = self.decision()
                decision["binding"] = admission_binding(changed, self.index)
                with self.assertRaisesRegex(ValueError, "cannot acquire"):
                    admitted_ids(changed, self.index, decision)
        for identifiers in [["unknown"], ["snapshot:a", "snapshot:a"]]:
            decision = self.decision()
            decision["cases"][0]["obligations"] = identifiers
            with self.assertRaisesRegex(ValueError, "unknown or duplicate"):
                admitted_ids(self.run, self.index, decision)


class FixedScore(unittest.TestCase):
    def setUp(self):
        self.suite = manifest()
        self.run = {"campaign": "authored-local-control", "system": "uncede", "cases": [
            {"id": c["id"], "status": "unavailable", "expected": {}, "observed": {},
             "obligation_families": {}} for c in self.suite["cases"]]}

    def verified(self):
        return {"integrity": "verified", "run": self.run, "admitted": {},
                "admission": "missing_unqualified"}

    def test_every_missing_case_stays_visible_with_no_native_qualification(self):
        self.assertEqual(len(self.suite["cases"]), 25)
        self.assertEqual([sum(c["channel"] == channel for c in self.suite["cases"])
                          for channel in ["native_pending", "hybrid", "synthetic"]], [13, 5, 7])
        score = score_verified(self.verified(), self.suite)
        for family, value in score["families"].items():
            declared = sum(family in c["families"] for c in self.suite["cases"])
            self.assertEqual(value["declared_cases"], declared)
            self.assertEqual(value["unavailable_cases"], declared)
            self.assertEqual(value["unbound_cases"], declared)
            self.assertEqual(value["native_qualified_cases"], 0)
        self.assertEqual(score["weighted_total"], "not_defined")

    def test_scalar_obligations_do_not_inflate_reference_family_counts(self):
        row = self.run["cases"][0]
        row.update(status="complete", expected={"scalar:a": "matched", "ref:b": "matched"},
                   observed={"scalar:a": "matched", "ref:b": "changed"},
                   obligation_families={"scalar:a": ["scalar"], "ref:b": ["ref_list"]})
        score = score_verified(self.verified(), self.suite)
        self.assertEqual(score["families"]["scalar"]["supported_preservation"], {"expected": 1, "matched": 1})
        refs = score["families"]["ref_list"]
        self.assertEqual(refs["supported_preservation"], {"expected": 1, "matched": 0})
        self.assertEqual(refs["report_error_metrics"]["false_alarms"], 1)

    def test_baseline_reports_remain_unavailable_despite_external_observer_results(self):
        self.run["system"] = "api_derived_csv"
        score = score_verified(self.verified(), self.suite)
        self.assertEqual(score["report_metrics"], "unavailable")
        self.assertTrue(all(v["report_error_metrics"] == "unavailable" for v in score["families"].values()))
        self.assertIn("not a Notion export", score["baseline_channel"])


class IndependentClosure(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-v1-protocol-")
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

    def publish_index(self):
        (self.evidence.root / "index.json").write_bytes(encoded(self.evidence.entries))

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
            {**valid, "receipts": [3]},
            {**valid, "receipts": [None]},
            {**valid, "receipts": [{}]},
            {**valid, "receipts": [[]]},
        ]
        for index, value in enumerate(values):
            with self.subTest(value=value):
                with self.assertRaises(ValueError):
                    declared_edges(value)
                key = self.store(value)
                relative = "malformed-" + str(index)
                with patch("evidence_integrity.artifact_dependencies", return_value=[]):
                    retain_closure(self.evidence, self.source, relative, [key], purpose="test")
                self.publish_index()
                with self.assertRaises(ValueError):
                    Portable(self.evidence.root).closure(relative, [key])
        self.assertEqual(declared_edges({"kind": "other", "format_version": 2}), set())

    def test_verifier_derives_missing_backup_edge_even_if_producer_claims_complete(self):
        blob = self.store({"authored": "stand-in SQLite bytes"})
        backup = self.store({"format_version": 1, "document_blob": blob, "evidence_roots": []})
        with patch("evidence_integrity.artifact_dependencies", return_value=[]):
            retain_closure(self.evidence, self.source, "closure", [backup], purpose="authored-bug-control")
        self.publish_index()
        with self.assertRaisesRegex(ValueError, "omitted"):
            Portable(self.evidence.root).closure("closure", [backup])

    def test_verifier_derives_destination_observation_receipts_independently(self):
        body = self.store({"rows": [{"id": 1}]})
        receipt = self.store({"format_version": 1, "kind": "grist_read", "body": body})
        observation = self.store({"format_version": 1, "kind": "destination_observation",
                                  "receipts": [receipt]})
        retain_closure(self.evidence, self.source, "closure", [observation], purpose="authored-control")
        self.publish_index()
        self.assertEqual(Portable(self.evidence.root).closure("closure", [observation]),
                         {"objects": 3, "bytes": sum((self.source / "objects" / key).stat().st_size
                                                       for key in [observation, receipt, body])})
        path = self.evidence.root / "closure" / receipt
        path.write_bytes(b"tampered")
        with self.assertRaisesRegex(ValueError, "changed"):
            Portable(self.evidence.root)
        path.unlink()
        with self.assertRaises(FileNotFoundError):
            Portable(self.evidence.root)

    def test_verifier_rejects_producer_omission_of_destination_receipt_edge(self):
        body = self.store({"rows": [{"id": 1}]})
        receipt = self.store({"format_version": 1, "kind": "grist_read", "body": body})
        observation = self.store({"format_version": 1, "kind": "destination_observation",
                                  "receipts": [receipt]})
        with patch("evidence_integrity.artifact_dependencies", return_value=[]):
            retain_closure(self.evidence, self.source, "closure", [observation], purpose="authored-control")
        self.publish_index()
        with self.assertRaisesRegex(ValueError, "omitted"):
            Portable(self.evidence.root).closure("closure", [observation])

    def test_shared_and_legacy_flat_closure_require_unchanged_nested_bodies_and_direct_extras(self):
        body = self.store({"raw_response": "authored original body"})
        receipt = self.store({"format_version": 1, "kind": "grist_read", "body": body})
        bundle = self.store({"format_version": 1, "kind": "destination_observation",
                             "receipts": [receipt, receipt]})
        extra = self.store({"direct_extra": "unchanged"})
        shared = self.store({"format_version": 1, "findings": [{"evidence": [bundle, extra]}]})
        flat = self.store({"format_version": 1, "findings": [{"evidence": [receipt, receipt, extra]}]})
        for relative, key in [("shared", shared), ("flat", flat)]:
            retain_closure(self.evidence, self.source, relative, [key], purpose="test")
        self.publish_index()
        portable = Portable(self.evidence.root)
        self.assertEqual(portable.closure("shared", [shared])["objects"], 5)
        self.assertEqual(portable.closure("flat", [flat])["objects"], 4)
        self.assertEqual(portable.object("shared", bundle)["receipts"], [receipt, receipt])
        self.assertEqual(portable.object("shared", shared)["findings"][0]["evidence"], [bundle, extra])
        for location, key in [("bundle", bundle), ("receipt", receipt), ("body", body)]:
            path = self.evidence.root / "shared" / key
            raw = path.read_bytes()
            for action in ["missing", "tampered", "symlink"]:
                with self.subTest(location=location, action=action):
                    path.unlink()
                    if action == "tampered":
                        path.write_bytes(b"modified evidence")
                    elif action == "symlink":
                        saved = self.root / (location + "-saved")
                        saved.write_bytes(raw)
                        path.symlink_to(saved)
                    with self.assertRaises((ValueError, FileNotFoundError)):
                        Portable(self.evidence.root)
                    with self.assertRaises((ValueError, FileNotFoundError)):
                        portable.closure("shared", [shared])
                    if path.exists() or path.is_symlink():
                        path.unlink()
                    path.write_bytes(raw)

    def test_public_verification_detects_changed_and_deleted_nested_blobs(self):
        blob = self.store({"authored": "nested evidence"})
        backup = self.store({"format_version": 1, "document_blob": blob, "evidence_roots": []})
        retain_closure(self.evidence, self.source, "closure", [backup], purpose="authored-control")
        self.publish_index()
        self.assertEqual(Portable(self.evidence.root).closure("closure", [backup])["objects"], 2)
        path = self.evidence.root / "closure" / blob
        path.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "changed"):
            Portable(self.evidence.root)
        path.unlink()
        with self.assertRaises(FileNotFoundError):
            Portable(self.evidence.root)

    def test_source_union_deduplicates_across_graphs_and_charges_before_next_read(self):
        body = self.store({"authored": "body"})
        first = self.store({"format_version": 1, "observations": [{"response": {"body": body}}]})
        second = self.store({"format_version": 1, "contract": first})
        destination = self.root / "merged"
        result = merge_objects(destination, [self.source, self.source], [first, second, first])
        self.assertEqual(result["distinct_objects"], 3)
        reads = []
        from collect_source import bounded_bytes
        def read(path, limit):
            reads.append(path.name)
            return bounded_bytes(path, limit)
        with patch("collect_source.MAX_OBJECTS", 1), patch("collect_source.bounded_bytes", side_effect=read):
            with self.assertRaisesRegex(ValueError, "shared CAS limits"):
                merge_objects(self.root / "limited", [self.source], [first])
        self.assertEqual(reads, [first])

    def test_pending_recovery_requires_its_own_backup_closure_and_native_download(self):
        capture = self.store({"format_version": 1, "authored": "capture"})
        contract = self.store({"format_version": 1, "capture": capture, "behavior_profile": PROFILE})
        plan = self.store({"format_version": 1, "authored": "plan"})
        state = self.store({"authored": "destination state"})
        candidate = {"format_version": 1, "capture": capture, "contract": contract, "plan": plan,
                     "destination": {"document_id": "authored-original"}}
        candidate_key = self.store(candidate)
        blob = b"SQLite format 3\0authored local test bytes"
        blob_key = sha(blob)
        (self.source / "objects" / blob_key).write_bytes(blob)
        backup = self.store({"format_version": 1, "candidate": candidate_key, "document_blob": blob_key,
                             "evidence_roots": [capture, contract, plan, state]})
        download = self.evidence.write("download.bin", blob, "authored_download")
        native = self.evidence.put("download", {"method": "GET", "path": "/api/docs/authored-original/download",
            "status": 200, "response": download, "response_sha256": blob_key}, "authored_native_receipt_shape")
        cli = self.evidence.put("backup", {"returncode": 0, "executable_sha256": "a" * 64,
                                          "parsed": {"backup": backup}}, "authored_command_shape")
        retain_closure(self.evidence, self.source, "backup/objects", [backup], purpose="authored-control")
        pending = {"closure": "backup/objects", "backup": backup,
                   "backup_receipt": cli["path"], "download_receipt": native["path"]}
        source = SimpleNamespace(capture=capture, contract_key=contract)
        self.publish_index()
        self.assertEqual(backup_roots(Portable(self.evidence.root), pending, source, "a" * 64)[1], candidate)
        source.contract_key = "b" * 64
        with self.assertRaisesRegex(ValueError, "source candidate"):
            backup_roots(Portable(self.evidence.root), pending, source, "a" * 64)
        source.contract_key = contract
        self.evidence.entries = [r for r in self.evidence.entries if not r["path"].startswith("backup/")]
        self.publish_index()
        with self.assertRaisesRegex(ValueError, "absent from retained index"):
            backup_roots(Portable(self.evidence.root), pending, source, "a" * 64)


class LiteralSourceValidation(unittest.TestCase):
    def setUp(self):
        self.literal = manifest()["schemas"]["projects_people"]
        self.fixture = {"sources": {"People": {"data_source": "people"}, "Projects": {"data_source": "projects"}},
                        "pages": {"person_00": {"id": "a"}, "person_01": {"id": "b"}}}
        self.tables = {"people": {}, "projects": {
            "People": {"type": "relation", "relation": {"data_source_id": "people"}},
            "Double": {"type": "formula", "formula": {"expression": 'prop("Estimate") * 2'}},
            "Estimate": {"type": "number"}}}
        self.fields = {key: {"Code": {"type": "rich_text", "rich_text": [{"plain_text": value}]}}
                       for key, value in [("a", "person-00"), ("b", "person-01")]}

    def check(self):
        validate_literal_schema(self.fixture, self.tables, self.fields, self.literal)

    def test_exact_formula_operand_target_and_distinguishing_scalars_are_checked(self):
        self.check()
        for label in ["expression", "operand", "target", "distinguishing"]:
            with self.subTest(label=label):
                tables, fields = copy.deepcopy(self.tables), copy.deepcopy(self.fields)
                if label == "expression":
                    self.tables["projects"]["Double"]["formula"]["expression"] = 'prop("Estimate") * 3'
                elif label == "operand":
                    self.tables["projects"]["Estimate"]["type"] = "rich_text"
                elif label == "target":
                    self.tables["projects"]["People"]["relation"]["data_source_id"] = "projects"
                else:
                    self.fields["b"]["Code"] = copy.deepcopy(self.fields["a"]["Code"])
                with self.assertRaises(ValueError):
                    self.check()
                self.tables, self.fields = tables, fields


class FindingBindings(unittest.TestCase):
    def test_missing_evidence_views_cannot_change_unrelated_receipts_or_trace_inventory(self):
        receipts = [{"id": str(index), "kind": {"type": "property", "page": "row", "property": "rel"},
            "enumeration": {"ordinal": index, "next_receipt": "1" if index == 0 else None},
            "response": {"body": str(index) * 64}} for index in range(2)]
        captured = {"origin": "native", "assumptions": [], "observations": receipts}
        source = SimpleNamespace(capture="a" * 64, contract_key="b" * 64, captured=captured,
            traces={"membership:x": ("c" * 64, {}), "rename:x": ("d" * 64, {})},
            address=lambda address: ({"id": "row"}, {"id": "rel", "name": "People"}),
            expected=lambda case: {"membership:x": "unresolved"})
        altered = copy.deepcopy(captured)
        altered.update(origin="synthetic", parent=source.capture)
        altered["assumptions"].append("Authored missing-evidence control G01. Retained parent is the unchanged native capture; this view is not a native response.")
        altered["observations"].pop()
        altered["observations"][0]["enumeration"]["next_receipt"] = None
        portable = SimpleNamespace(object=lambda closure, digest: copy.deepcopy(altered))
        dependencies = {"capture": "e" * 64, "contract": "f" * 64, "origin": "synthetic", "traces": []}
        case = next(c for c in manifest()["cases"] if c["id"] == "G01")
        validate_source_view(portable, "authored", source, case, dependencies)
        altered["observations"][0]["response"]["body"] = "9" * 64
        with self.assertRaisesRegex(ValueError, "exact declared"):
            validate_source_view(portable, "authored", source, case, dependencies)
        case = next(c for c in manifest()["cases"] if c["id"] == "G05")
        dependencies = {"capture": source.capture, "contract": source.contract_key,
                        "origin": "native", "traces": ["d" * 64]}
        validate_source_view(portable, "authored", source, case, dependencies)
        dependencies["traces"] = []
        with self.assertRaisesRegex(ValueError, "independently derived"):
            validate_source_view(portable, "authored", source, case, dependencies)

    def test_formula_snapshot_and_edit_families_stay_separate(self):
        source = SourceInputs.__new__(SourceInputs)
        source.expected = lambda case: {"snapshot:table:row:formula": "matched",
                                        "edits:table:row:formula": "changed"}
        source.tables = {"table": {"Double": {"id": "formula", "type": "formula"}}}
        case = next(c for c in manifest()["cases"] if c["id"] == "D08")
        self.assertEqual(source.family_bindings(case), {
            "snapshot:table:row:formula": ["formula_snapshot"],
            "edits:table:row:formula": ["formula_edits"]})
        case = next(c for c in manifest()["cases"] if c["id"] == "R01")
        self.assertEqual(set(source.family_bindings(case)["snapshot:table:row:formula"]),
                         {"recovery", "offline", "isolation"})
        source.expected = lambda case: {"edits:table:row:formula": "unresolved"}
        case = next(c for c in manifest()["cases"] if c["id"] == "S01")
        self.assertEqual(source.family_bindings(case), {
            "edits:table:row:formula": ["isolation", "formula_edits"]})

    def test_separate_physical_report_must_bind_inventory_dependencies_and_findings(self):
        candidate = {"capture": "a" * 64, "contract": "b" * 64,
                     "destination": {"document_id": "authored"}}
        contract = {"obligations": [{"id": "snapshot:a"}, {"id": "edits:a"}]}
        report = {**candidate, "candidate": "c" * 64, "behavior_profile": PROFILE,
                  "findings": [{"obligation": key, "status": "matched"}
                               for key in ["snapshot:a", "edits:a"]]}
        healthy = {"snapshot:a": "matched", "edits:a": "matched"}
        self.assertEqual(physical_findings(report, healthy, candidate, "c" * 64,
                                          contract, healthy, stale=False), healthy)
        for mutation, message in [({"capture": "d" * 64}, "dependencies"),
                                  ({"findings": report["findings"][:1]}, "inventory"),
                                  ({"findings": [report["findings"][0],
                                    {"obligation": "edits:a", "status": "unresolved"}]}, "findings")]:
            with self.subTest(mutation=mutation), self.assertRaisesRegex(ValueError, message):
                physical_findings({**report, **mutation}, healthy, candidate, "c" * 64,
                                  contract, healthy, stale=False)
        stale = {"snapshot:a": "matched", "edits:a": "unresolved"}
        self.assertEqual(physical_findings(report, stale, candidate, "c" * 64,
                                          contract, healthy, stale=True), healthy)
        report["findings"][1]["status"] = "unresolved"
        with self.assertRaisesRegex(ValueError, "required healthy"):
            physical_findings(report, stale, candidate, "c" * 64, contract, healthy, stale=True)


if __name__ == "__main__":
    unittest.main()
