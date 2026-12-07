"""Bounded synthetic tests for null evidence and finding admission."""

import copy
from pathlib import Path
import tempfile
import unittest

from extended_controls import FORMULA_EDIT
from gap_controls import TASK_QUERY, fixture_payloads
from null_controls import collect, execute, prepare
from run import SystemRun, frozen_protocol
from support import SOURCE_TASK, SOURCE_TASKS, prepare_fixture, read_json


class NullControls(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="uncede-null-unit-")
        self.root = Path(self.temporary.name)
        seed = read_json(Path(__file__).with_name("seed-workspace.json"))
        self.fixture = prepare_fixture(self.root / "input", seed)
        self.subject_count = 0

    def tearDown(self):
        self.temporary.cleanup()

    def test_variant_retains_present_null_and_separate_synthetic_zero(self):
        original = self.fixture.read_bytes()
        path = prepare(self.fixture, self.root / "null")
        manifest, payloads = fixture_payloads(path)
        self.assertEqual(self.fixture.read_bytes(), original)
        task = next(row for observation, body in payloads
                    if observation["request"]["path"] == TASK_QUERY
                    for row in body["results"] if row["id"] == SOURCE_TASK)
        self.assertIn("number", task["properties"]["Estimate"])
        self.assertIsNone(task["properties"]["Estimate"]["number"])
        self.assertIs(type(task["properties"]["Double"]["formula"]["number"]), int)
        self.assertEqual(task["properties"]["Double"]["formula"]["number"], 0)
        self.assertEqual(manifest["channel"]["mode"], "synthetic")
        self.assertTrue(all(observation["synthetic"] for observation, _ in payloads))

    def subject(self):
        self.subject_count += 1
        run = SystemRun("uncede", self.root / f"run-{self.subject_count}", frozen_protocol(), Path("/unit/uncede"),
                        "http://127.0.0.1:1", None, 4, False)
        snapshot = {"tables": {"Tasks": {"columns": [
            {"id": "Double", "fields": {"isFormula": False, "formula": ""}}],
            "rows": [{"id": 9, "fields": {"Estimate": None, "Double": 0}}]}}}
        class Observer:
            def register(self, document):
                self.document = document
            def snapshot(self, document):
                return copy.deepcopy(snapshot)
        run.client = Observer()
        contract = {"obligations": [{"id": FORMULA_EDIT, "required": True,
                                     "scenario": {"type": "edit_trace"}}]}
        candidate = {"destination": {"base_url": run.grist_url, "document_id": "unit-null"},
            "tables": [{"source_data_source": SOURCE_TASKS, "destination_table": "Tasks",
                "rows": [{"source_record": SOURCE_TASK, "destination_row": 9}],
                "properties": [
                    {"source_property": "estM", "destination_column": "Estimate", "disposition": {"type": "native"}},
                    {"source_property": "calc", "destination_column": "Double", "disposition": {"type": "materialized"}}]}]}
        report = {"result": {"findings": [{"obligation": FORMULA_EDIT, "status": "unresolved"}]}}
        calls = []
        def cli(label, arguments, allowed=(0,), native=False):
            calls.append((arguments, native))
            if arguments[0] == "capture":
                result = {"origin": "synthetic"}
            elif arguments[0] == "assess":
                directory = Path(arguments[arguments.index("--out") + 1])
                (directory / "objects").mkdir(parents=True)
                run.object_input(directory, contract, "contract")
                result = {"assessment": {"ready": True}}
            elif arguments[0] == "migrate":
                directory = Path(arguments[arguments.index("--run") + 1])
                run.object_input(directory, candidate, "candidate")
                result = report
            else:
                result = report
            return result, run.evidence.put(label, result, "candidate_report"), 1
        run.cli_run = cli
        return run, snapshot, contract, report, calls

    def test_public_route_uses_explicit_choice_and_preserves_actual_finding(self):
        run, _, _, report, calls = self.subject()
        report["result"]["findings"][0]["status"] = "changed"
        observations, receipts = collect(run, self.fixture)
        self.assertEqual(observations["findings"]["formula_edits"], "changed")
        self.assertEqual(observations["state"]["operand_knowledge"], "observed_null")
        self.assertEqual(run.created, ["unit-null"])
        self.assertIn("--materialize-unsupported-formulas", calls[1][0])
        self.assertTrue(any(receipt["kind"] == "native_destination_snapshot" for receipt in receipts))

    def test_zero_or_missing_native_operand_cannot_satisfy_null(self):
        for absent in [False, True]:
            with self.subTest(absent=absent):
                run, snapshot, _, _, _ = self.subject()
                fields = snapshot["tables"]["Tasks"]["rows"][0]["fields"]
                if absent:
                    fields.pop("Estimate")
                else:
                    fields["Estimate"] = 0
                with self.assertRaisesRegex(ValueError, "non-null native operand"):
                    collect(run, self.fixture)

    def test_missing_edit_inventory_and_live_formula_do_not_gain_credit(self):
        for missing in [False, True]:
            with self.subTest(missing=missing):
                run, snapshot, contract, _, _ = self.subject()
                if missing:
                    contract["obligations"] = []
                else:
                    snapshot["tables"]["Tasks"]["columns"][0]["fields"]["isFormula"] = True
                with self.assertRaises(ValueError):
                    collect(run, self.fixture)

    def test_materialized_result_requires_numeric_zero_without_boolean_coercion(self):
        for value in [False, "0", None, 1]:
            with self.subTest(value=value):
                run, snapshot, _, _, _ = self.subject()
                snapshot["tables"]["Tasks"]["rows"][0]["fields"]["Double"] = value
                with self.assertRaisesRegex(ValueError, "captured typed literal"):
                    collect(run, self.fixture)
        run, snapshot, _, _, _ = self.subject()
        snapshot["tables"]["Tasks"]["rows"][0]["fields"]["Double"] = 0.0
        self.assertEqual(collect(run, self.fixture)[0]["findings"]["formula_edits"], "unresolved")

    def test_aggregator_keeps_missing_report_findings_missing(self):
        run, _, _, report, _ = self.subject()
        report["result"]["findings"] = []
        execute(run, self.fixture)
        self.assertEqual(run.rows["G01"]["observations"]["findings"], {})


if __name__ == "__main__":
    unittest.main()
