"""Authored admission tests, without native service or provenance claims."""

import copy
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest

from stale_trace_controls import STALE_REASON, admit_execution, execute
from support import encoded, sha


class StaleTraceAdmission(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-stale-unit-")
        self.root = Path(self.temporary.name)
        (self.root / "objects").mkdir()
        self.obligation = "edits:authored-local-unit"
        self.record = {"data_source": "tasks", "id": "task"}
        self.operand = {"type": "set_field", "record": self.record, "property": "estimate", "value": 7}
        self.steps = [{"type": "edit", "edit": self.operand},
                      {"type": "query", "query": {"type": "field", "record": self.record, "property": "double"}}]
        self.source = self.store({"authored_unit_source": True, "steps": self.steps})
        self.inputs = SimpleNamespace(capture="a" * 64, contract_key="b" * 64,
            contract={"obligations": [{"id": self.obligation, "required": True}]},
            controls={"formula_obligation": self.obligation, "operand": self.operand},
            traces={self.obligation: (self.source, {"steps": self.steps})})
        self.candidate = {"destination": {"base_url": "http://127.0.0.1:1", "document_id": "original"},
            "tables": [{"source_data_source": "tasks", "destination_table": "Tasks",
                "rows": [{"source_record": "task", "destination_row": 1}],
                "properties": [{"source_property": "estimate", "destination_column": "Estimate",
                                "disposition": {"type": "native"}}]}]}
        self.candidate_key = self.store(self.candidate)
        (self.root / "candidate.ref").write_bytes(encoded({"digest": self.candidate_key}))

    def tearDown(self):
        self.temporary.cleanup()

    def store(self, value):
        raw = encoded(value)
        key = sha(raw)
        (self.root / "objects" / key).write_bytes(raw)
        return key

    def scenario(self):
        probe = {"kind": "destination_probe_trace", "comparison": "admitted_native_source_trace",
            "candidate": self.candidate["destination"], "disposable_document": "copy",
            "steps": self.steps, "queries": [{"actual": 14}], "counterexample": None,
            "forward_writes": 1, "restoration_writes": 1}
        return probe, {"format_version": 1, "capture": self.inputs.capture,
            "contract": self.inputs.contract_key, "candidate": self.candidate_key,
            "destination": self.candidate["destination"], "source_origin": "native", "verdict": "checked"}

    def result(self, alter_probe=None, alter_positive=None, alter_stale=None, alter_binding=None):
        probe, report = self.scenario()
        if alter_probe:
            alter_probe(probe)
        probe_key = self.store(probe)
        positive = copy.deepcopy(report)
        healthy = {"obligation": self.obligation, "status": "matched", "detail": "authored local test",
                   "evidence": [self.source, probe_key]}
        positive["findings"] = [healthy]
        if alter_positive:
            alter_positive(positive)
        positive_key = self.store(positive)
        stale = copy.deepcopy(report)
        stale.update(verdict="partial", findings=[{"obligation": self.obligation,
            "status": "unresolved", "detail": STALE_REASON, "evidence": [self.source]}])
        if alter_stale:
            alter_stale(stale, probe_key)
        stale_key = self.store(stale)
        def state(estimate, revision):
            return {"tables": {"Tasks": {"columns": {"columns": []},
                "records": {"records": [{"id": 1, "fields": {"Estimate": estimate}}]}}},
                "head": {"n": revision, "h": str(revision)}}
        requests = []
        for estimate in (7, 3):
            requests.append(self.store({"kind": "stale_probe_native_request", "method": "PATCH",
                "path": "/api/docs/copy/tables/Tasks/records", "status": 200,
                "request": {"records": [{"id": 1, "fields": {"Estimate": estimate}}]},
                "body": self.store({"records": [{"id": 1}]})}))
        binding = {"kind": "stale_probe_state_binding", "candidate": self.candidate_key,
            "disposable_document": "copy", "formula_obligation": self.obligation, "source_trace": self.source,
            "positive_evaluation": positive_key, "positive_destination_probe": probe_key,
            "before": state(3, 1), "mutated": state(7, 2), "after_stale": state(7, 2),
            "restored": state(3, 3), "restoration_verified": True, "native_requests": requests}
        if alter_binding:
            alter_binding(binding)
        return {"positive_evaluation": positive_key, "positive_formula_finding": healthy,
            "positive_destination_probe": probe_key, "stale": stale, "stale_evaluation": stale_key,
            "state_binding": self.store(binding), "restoration_verified": True,
            "formula_obligation": self.obligation}

    def admit(self, result):
        return admit_execution(self.root, result, self.inputs, self.candidate, "copy")

    def test_positive_and_actual_stale_rejection_are_both_required(self):
        observations, positive, stale, binding = self.admit(self.result())
        self.assertEqual(observations, {"findings": {"formula_edits": "unresolved"}})
        self.assertEqual(positive["verdict"], "checked")
        self.assertEqual(stale["findings"][0]["status"], "unresolved")
        self.assertNotEqual(binding["before"]["head"], binding["restored"]["head"])

    def test_cached_match_or_unrelated_failure_cannot_receive_credit(self):
        for changes in ({"status": "matched"}, {"status": "changed"}, {"detail": "missing source trace"}):
            with self.subTest(changes=changes):
                result = self.result(alter_stale=lambda report, _: report["findings"][0].update(changes))
                with self.assertRaisesRegex(ValueError, "reused a positive result"):
                    self.admit(result)
        result = self.result(alter_stale=lambda report, key: report["findings"][0]["evidence"].append(key))
        with self.assertRaisesRegex(ValueError, "reused a positive result"):
            self.admit(result)

    def test_positive_source_and_destination_sequences_must_be_real_bound_inputs(self):
        for changes in ({"comparison": "destination_observation_only"}, {"restoration_writes": 0},
                        {"steps": []}, {"restoration_error": "failed"}):
            with self.subTest(changes=changes):
                result = self.result(alter_probe=lambda probe: probe.update(changes))
                with self.assertRaises(ValueError):
                    self.admit(result)
        result = self.result(alter_positive=lambda report: report["findings"][0]["evidence"].remove(self.source))
        with self.assertRaisesRegex(ValueError, "original source trace"):
            self.admit(result)

    def test_external_edit_zero_write_rejection_and_restoration_need_native_state(self):
        changes = [lambda binding: binding.update(mutated=copy.deepcopy(binding["before"])),
                   lambda binding: binding["after_stale"].update(head={"n": 99}),
                   lambda binding: binding.update(restored=copy.deepcopy(binding["mutated"])),
                   lambda binding: binding.update(restoration_verified=False),
                   lambda binding: binding.update(native_requests=[])]
        for change in changes:
            with self.subTest(change=change):
                with self.assertRaises(ValueError):
                    self.admit(self.result(alter_binding=change))

    def test_report_substitution_and_wrong_candidate_are_rejected(self):
        result = self.result()
        result["stale"]["verdict"] = "checked"
        with self.assertRaisesRegex(ValueError, "actual CAS object"):
            self.admit(result)
        result = self.result(alter_stale=lambda report, _: report.update(candidate="f" * 64))
        with self.assertRaisesRegex(ValueError, "source or candidate binding"):
            self.admit(result)

    def test_missing_native_scope_keeps_case_unavailable(self):
        run = SimpleNamespace(name="uncede", rows={"M08": {"status": "unavailable"}})
        execute(run)
        self.assertEqual(run.rows["M08"], {"status": "unavailable"})


if __name__ == "__main__":
    unittest.main()
