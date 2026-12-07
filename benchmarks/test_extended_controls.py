"""Focused synthetic input and report-admission checks. No native requests."""

import copy
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from extended_controls import (FORMULA_EDIT, FORMULA_SNAPSHOT, RELATION_SNAPSHOT,
                               execute, has_formula_edit_obligation,
                               inventory_observation, materialize, prepare,
                               submit_checker_subject)
from gap_controls import RELATION_QUERY, TASK_QUERY, fixture_payloads
from run import SystemRun, frozen_protocol
from support import (SOURCE_NORTH, SOURCE_SOUTH, SOURCE_TASK, SOURCE_TASKS,
                     prepare_fixture, read_json)


class ExtendedControls(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-extended-unit-")
        self.root = Path(self.temporary.name)
        seed = read_json(Path(__file__).with_name("seed-workspace.json"))
        self.fixture = prepare_fixture(self.root / "input", seed)
        self.original = self.fixture.read_bytes()

    def tearDown(self):
        self.temporary.cleanup()

    def variant(self, name):
        path = prepare(self.fixture, self.root / name, name)
        self.assertEqual(self.fixture.read_bytes(), self.original)
        manifest, payloads = fixture_payloads(path)
        self.assertEqual(manifest["channel"]["mode"], "synthetic")
        self.assertTrue(all(item["synthetic"] for item, _ in payloads))
        return path, payloads

    def test_domain_operands_use_separate_explicit_synthetic_observations(self):
        for name, operand, result in (("G07-fractional", 3.5, 7),
                                       ("G07-out-of-range", 2147483648, 4294967296)):
            _, payloads = self.variant(name)
            body = next(body for observation, body in payloads if observation["request"]["path"] == TASK_QUERY)
            row = next(row for row in body["results"] if row["id"] == SOURCE_TASK)
            self.assertEqual(row["properties"]["Estimate"]["number"], operand)
            self.assertEqual(row["properties"]["Double"]["formula"]["number"], result)

    def test_materialization_keeps_observed_result_and_changes_both_schema_reads(self):
        _, payloads = self.variant("G06")
        schemas = [body for observation, body in payloads
                   if observation["request"]["path"] == f"/v1/data_sources/{SOURCE_TASKS}"]
        self.assertEqual(len(schemas), 2)
        self.assertTrue(all(body["properties"]["Double"]["formula"]["expression"] == 'prop("Estimate") + 3'
                            for body in schemas))
        task = next(body["results"][0] for observation, body in payloads
                    if observation["request"]["path"] == TASK_QUERY)
        self.assertEqual(task["properties"]["Double"]["formula"]["number"], 6)

    def test_multiple_targets_agree_in_inline_and_exhausted_property_receipts(self):
        _, payloads = self.variant("G08")
        task = next(body["results"][0] for observation, body in payloads
                    if observation["request"]["path"] == TASK_QUERY)
        relation = next(body for observation, body in payloads
                        if observation["request"]["path"] == RELATION_QUERY)
        self.assertEqual([item["id"] for item in task["properties"]["Customer"]["relation"]],
                         [SOURCE_NORTH, SOURCE_SOUTH])
        self.assertEqual([item["relation"]["id"] for item in relation["results"]],
                         [SOURCE_NORTH, SOURCE_SOUTH])
        self.assertIs(relation["has_more"], False)
        self.assertIsNone(relation["next_cursor"])

    def test_generic_relation_and_unsupported_formula_are_not_relabeled(self):
        contract = {"inventory": [{"data_source": SOURCE_TASKS, "property": "cust", "feature": "relation"}],
                    "obligations": [{"id": FORMULA_EDIT, "required": True,
                                     "scenario": {"type": "capability", "feature": "unsupported_formula"}}]}
        self.assertIs(inventory_observation(contract)["multi_target_relation"], False)
        self.assertIs(has_formula_edit_obligation(contract), False)
        contract["inventory"][0]["feature"] = "multi_target_relation"
        contract["obligations"][0]["scenario"]["type"] = "edit_trace"
        self.assertIs(inventory_observation(contract)["multi_target_relation"], True)
        self.assertIs(has_formula_edit_obligation(contract), True)

    def subject(self):
        run = SystemRun("uncede", self.root / "run", frozen_protocol(), Path("/unit/uncede"),
                        "http://127.0.0.1:1", None, 5, False)
        run.run_directory.mkdir(parents=True)
        (run.run_directory / "objects").mkdir()
        original = {"capture": "0" * 64, "contract": "1" * 64, "plan": "2" * 64,
                    "destination": {"base_url": run.grist_url, "document_id": "unit-subject"}, "tables": []}
        run.object_input(run.run_directory, original, "candidate")
        outer = self
        class SyntheticObserver:
            def __init__(self):
                self.changed = False
            def register(self, document):
                self.registered = document
            def snapshot(self, document):
                return {"document": document, "state": ["changed" if self.changed else "unit-stable"],
                        "tables": {"Tasks": {"columns": [{"id": "Double", "fields": {"isFormula": False}}]}}}
        run.client = SyntheticObserver()
        contract = {"inventory": [{"data_source": SOURCE_TASKS, "property": "cust", "feature": "relation"}],
                    "obligations": [{"id": FORMULA_EDIT, "required": True, "scenario": {"type": "edit_trace"}}]}
        report = {"result": {"findings": [{"obligation": FORMULA_EDIT, "status": "changed"},
                                          {"obligation": FORMULA_SNAPSHOT, "status": "matched"},
                                          {"obligation": RELATION_SNAPSHOT, "status": "unresolved"},
                                          {"obligation": f"formula:{SOURCE_TASKS}:{SOURCE_TASK}:calc", "status": "unresolved"}]}}
        calls = []
        def cli(label, arguments, allowed=(0,), native=False):
            calls.append((arguments, native))
            if arguments[0] == "capture":
                result = {"origin": "synthetic", "capture": "3" * 64}
            elif arguments[0] == "assess":
                directory = Path(arguments[arguments.index("--out") + 1])
                (directory / "objects").mkdir(parents=True)
                run.object_input(directory, contract, "contract")
                run.object_input(directory, {"unit_fixture_only": True}, "plan")
                result = {"assessment": {"ready": True}}
            elif arguments[0] == "migrate":
                outer.assertTrue(native)
                directory = Path(arguments[arguments.index("--run") + 1])
                candidate = copy.deepcopy(original)
                candidate["destination"]["document_id"] = "unit-materialized"
                candidate["tables"] = [{"source_data_source": SOURCE_TASKS, "destination_table": "Tasks",
                                         "properties": [{"source_property": "calc", "destination_column": "Double",
                                                         "disposition": {"type": "materialized"}}]}]
                run.object_input(directory, candidate, "candidate")
                result = report
            else:
                outer.assertEqual(arguments[0], "check")
                outer.assertTrue(native)
                result = report
            receipt = run.evidence.put(label, {"unit_fixture_only": True, "parsed": result}, "candidate_report")
            return result, receipt, 1
        run.cli_run = cli
        return run, contract, report, calls

    def test_checker_submission_preserves_actual_changed_label_and_native_state(self):
        run, _, _, calls = self.subject()
        report, contract, receipts = submit_checker_subject(run, self.fixture, "unit-subject", "G07-fractional")
        self.assertEqual(run.finding(report, FORMULA_EDIT), "changed")
        self.assertTrue(has_formula_edit_obligation(contract))
        self.assertTrue(any(item["kind"] == "native_destination_snapshot" for item in receipts))
        self.assertNotIn("migrate", [arguments[0] for arguments, _ in calls])

    def test_checker_submission_rejects_a_changed_native_observation(self):
        run, _, _, _ = self.subject()
        original = run.cli_run
        def changed_after_check(label, arguments, allowed=(0,), native=False):
            result = original(label, arguments, allowed, native)
            if arguments[0] == "check":
                run.client.changed = True
            return result
        run.cli_run = changed_after_check
        with self.assertRaisesRegex(RuntimeError, "changed native"):
            submit_checker_subject(run, self.fixture, "unit-subject", "G07-fractional")

    def test_materialization_records_missing_edit_obligation_without_borrowing_capability_status(self):
        run, contract, _, calls = self.subject()
        contract["obligations"] = [{"id": f"formula:{SOURCE_TASKS}:{SOURCE_TASK}:calc", "required": True,
                                    "scenario": {"type": "capability", "feature": "unsupported_formula"}}]
        observations, receipts = materialize(run, self.fixture)
        self.assertEqual(observations["dispositions"]["formula"], "materialized")
        self.assertEqual(observations["findings"]["formula_snapshot"], "matched")
        self.assertNotIn("formula_edits", observations["findings"])
        self.assertEqual(observations["actual_unsupported_formula_finding"], "unresolved")
        self.assertIs(observations["inventory"]["formula_edit_obligation_present"], False)
        self.assertEqual(run.created, ["unit-materialized"])
        assess = next(arguments for arguments, _ in calls if arguments[0] == "assess")
        self.assertIn("--materialize-unsupported-formulas", assess)
        self.assertTrue(any(item["kind"] == "native_destination_snapshot" for item in receipts))

    def test_materialization_disposition_requires_actual_nonformula_column(self):
        run, _, _, _ = self.subject()
        original = run.client.snapshot
        def still_formula(document):
            snapshot = original(document)
            snapshot["tables"]["Tasks"]["columns"][0]["fields"]["isFormula"] = True
            return snapshot
        run.client.snapshot = still_formula
        observations, _ = materialize(run, self.fixture)
        self.assertEqual(observations["dispositions"]["formula"],
                         "materialization_claim_disagrees_with_native_column")

    def test_aggregator_keeps_missing_findings_missing(self):
        run, _, _, _ = self.subject()
        with patch("extended_controls.materialize", return_value=({"findings": {}}, [])), \
             patch("extended_controls.submit_checker_subject", return_value=(None, None, [])):
            execute(run, self.fixture, "unit-subject")
        self.assertEqual(run.rows["G07"]["observations"]["findings"], {})
        self.assertEqual(run.rows["G08"]["observations"]["inventory"], {})


if __name__ == "__main__":
    unittest.main()
