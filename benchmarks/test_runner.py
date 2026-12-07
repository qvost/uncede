"""Focused checks for benchmark authority, input equality and observer typing."""

import copy
import tempfile
import unittest
from pathlib import Path

from run import SystemRun, frozen_protocol
from gap_controls import (RELATION_QUERY, TASK_QUERY, fixture_payloads,
                          gap_observations, prepare_gap_control, raw_control_evidence)
from support import (ROOT, Evidence, Grist, SOURCE_CUSTOMERS, SOURCE_NORTH,
                     SOURCE_SOUTH, independent_state, prepare_fixture, read_json,
                     scalar, source_tables)
from verify import verify_file


class RunnerContracts(unittest.TestCase):
    def setUp(self):
        root = ROOT / ".uncede-work/benchmark-runs"
        root.mkdir(parents=True, exist_ok=True)
        self.temporary = tempfile.TemporaryDirectory(prefix="runner-unit-", dir=root)
        self.root = Path(self.temporary.name)

    def tearDown(self):
        self.temporary.cleanup()

    def test_public_contract_and_scorer_keep_the_frozen_denominator(self):
        suite = frozen_protocol()
        self.assertEqual(len(suite["cases"]), 39)
        self.assertEqual(sum(len(case["assertions"]) for case in suite["cases"]), 92)

    def test_benchmark_input_is_synthetic_and_matches_the_fixed_seed(self):
        seed = read_json(Path(__file__).with_name("seed-workspace.json"))
        manifest = prepare_fixture(self.root / "fixture", seed)
        raw = read_json(manifest)
        self.assertEqual(raw["evidence_kind"], "synthetic_api_fixture")
        self.assertTrue(all(item["synthetic"] for item in raw["observations"]))
        customers = source_tables(manifest)[SOURCE_CUSTOMERS]["rows"]
        north, south = customers[SOURCE_NORTH], customers[SOURCE_SOUTH]
        self.assertEqual(scalar(north["properties"]["Code"]), "north")
        self.assertEqual(scalar(south["properties"]["Code"]), "south")
        self.assertIs(scalar(north["properties"]["Active"]), True)
        self.assertIs(scalar(south["properties"]["Active"]), False)

    def test_runtime_credentials_are_redacted_and_never_written_raw(self):
        secret = "synthetic-test-secret-not-a-real-token"
        evidence = Evidence(self.root, secret)
        item = evidence.put("echo", {"message": secret}, "test")
        raw = (self.root / item["path"]).read_bytes()
        self.assertNotIn(secret.encode(), raw)
        self.assertIn(b"REDACTED_RUNTIME_CREDENTIAL", raw)
        with self.assertRaises(ValueError):
            evidence.write("unsafe.txt", secret.encode(), "test")

    def test_recursive_redaction_handles_json_escaping_in_values_and_keys(self):
        secret = 'synthetic-quote"-backslash\\-credential'
        evidence = Evidence(self.root, secret)
        item = evidence.put("escaped-echo", {secret: [{"nested": "prefix-" + secret}]}, "test")
        decoded = read_json(self.root / item["path"])
        self.assertNotIn(secret, str(decoded))
        self.assertIn("[REDACTED_RUNTIME_CREDENTIAL]", decoded)
        self.assertEqual(decoded["[REDACTED_RUNTIME_CREDENTIAL]"][0]["nested"],
                         "prefix-[REDACTED_RUNTIME_CREDENTIAL]")

    def test_destination_write_guard_rejects_existing_or_unowned_documents(self):
        client = Grist("http://127.0.0.1:1", "synthetic-test-token", 5, Evidence(self.root))
        with self.assertRaises(ValueError):
            client.request("PATCH", "api", "docs", "unowned", "tables", "Tasks", "records", payload={})
        with self.assertRaises(ValueError):
            client.request("POST", "api", "workspaces", 4, "docs", payload={})
        self.assertEqual(client.requests, 0)

    def test_destination_base_rejects_userinfo_and_non_tls_external_origins(self):
        for base in ("http://example.com", "https://token@example.com", "https://example.com/?token=secret"):
            with self.assertRaises(ValueError):
                Grist(base, "synthetic-test-token", 5, Evidence(self.root))

    def test_evidence_integrity_rejects_changed_bytes(self):
        evidence = Evidence(self.root)
        item = evidence.put("original", {"value": 1}, "test")
        verify_file(self.root.resolve(), item)
        (self.root / item["path"]).write_text("{}")
        with self.assertRaises(ValueError):
            verify_file(self.root.resolve(), item)

    def test_observer_requires_an_actual_reference_and_keeps_formula_types(self):
        def column(label, kind):
            return {"id": label, "fields": {"label": label, "type": kind}}
        snapshot = {"document": "synthetic", "tables": {
            "Customers": {"columns": [column("Code", "Text"), column("Name", "Text"), column("Active", "Bool")],
                          "rows": [{"id": 20, "fields": {"Code": "south", "Name": "Acme", "Active": False}}]},
            "Tasks": {"columns": [column("Name", "Text"), column("Customer", "Ref:Customers"),
                                    column("Estimate", "Numeric"), column("Double", "Numeric")],
                      "rows": [{"id": 40, "fields": {"Name": "Prepare estimate", "Customer": 20,
                                                       "Estimate": 7, "Double": "14"}}]}}}
        state, _ = independent_state(snapshot)
        self.assertEqual(state["task"]["customer_code"], "south")
        self.assertIsInstance(state["task"]["double"], str)
        text_reference = copy.deepcopy(snapshot)
        text_reference["tables"]["Tasks"]["columns"][1]["fields"]["type"] = "Text"
        state, _ = independent_state(text_reference)
        self.assertIsNone(state["task"]["customer_code"])

    def gap_fixture(self, control):
        source = self.root / ("source-" + control)
        seed = read_json(Path(__file__).with_name("seed-workspace.json"))
        manifest = prepare_fixture(source, seed)
        before = manifest.read_bytes()
        result = prepare_gap_control(manifest, self.root / control, control)
        self.assertEqual(manifest.read_bytes(), before)
        raw, payloads = fixture_payloads(result)
        self.assertEqual(raw["evidence_kind"], "synthetic_api_fixture")
        self.assertTrue(all(observation["synthetic"] for observation, _ in payloads))
        return result, payloads

    def test_missing_property_remains_unobserved_and_never_becomes_explicit_null(self):
        path, payloads = self.gap_fixture("G02")
        task = next(body["results"][0] for observation, body in payloads
                    if observation["request"]["path"] == TASK_QUERY)
        self.assertNotIn("Estimate", task["properties"])
        self.assertIn("Double", task["properties"])
        schemas = [body for _, body in payloads if body.get("id") == TASK_QUERY.split("/")[3]]
        self.assertTrue(all(schema["properties"]["Estimate"]["id"] == "estM" for schema in schemas))
        self.assertEqual(gap_observations(path, "G02"), {"property_knowledge": "unobserved"})

    def test_inaccessible_linked_source_and_partial_relation_have_distinct_evidence(self):
        path, payloads = self.gap_fixture("G03")
        denied = [(observation, body) for observation, body in payloads
                  if observation["request"]["path"].startswith(f"/v1/data_sources/{SOURCE_CUSTOMERS}")]
        self.assertTrue(denied)
        self.assertTrue(all(observation["response"]["status"] == 404 and body["object"] == "error"
                            for observation, body in denied))
        task = next(body["results"][0] for observation, body in payloads
                    if observation["request"]["path"] == TASK_QUERY)
        self.assertEqual(task["properties"]["Customer"]["relation"], [])
        self.assertEqual(gap_observations(path, "G03"), {"relation_completeness": "unknown"})
        path, payloads = self.gap_fixture("G04")
        relation = next((observation, body) for observation, body in payloads
                        if observation["request"]["path"] == RELATION_QUERY)
        self.assertIs(relation[1]["has_more"], True)
        self.assertTrue(relation[1]["results"])
        self.assertIsNone(relation[0]["pagination"]["next_observation"])
        self.assertEqual(gap_observations(path, "G04"), {"relation_completeness": "partial"})

    def test_schema_conflict_keeps_both_raw_observations(self):
        path, payloads = self.gap_fixture("G05")
        schemas = [body for observation, body in payloads
                   if observation["id"] in {"tasks-schema-before", "tasks-schema-after"}]
        self.assertEqual(len(schemas), 2)
        self.assertEqual(schemas[0]["properties"]["Estimate"]["name"], "Estimate")
        self.assertEqual(schemas[1]["properties"]["Estimate"]["name"], "Changed estimate")
        self.assertEqual(gap_observations(path, "G05"), {"capture_consistency": "conflicted"})

    def test_projection_omission_and_false_exhaustion_are_separate_controls(self):
        path, payloads = self.gap_fixture("G09")
        observation, body = next((observation, body) for observation, body in payloads
                                 if observation["request"]["path"] == TASK_QUERY)
        self.assertEqual(observation["request"]["query"], [["filter_properties", "title"]])
        self.assertEqual(set(body["results"][0]["properties"]), {"Name"})
        self.assertEqual(gap_observations(path, "G09"), {"required_property_knowledge": "unobserved"})
        path, payloads = self.gap_fixture("G10")
        _, body = next((observation, body) for observation, body in payloads
                       if observation["request"]["path"] == TASK_QUERY)
        self.assertIs(body["has_more"], False)
        self.assertIsNone(body["next_cursor"])
        self.assertEqual(body["request_status"]["type"], "incomplete")
        self.assertEqual(body["results"][0]["properties"]["Estimate"]["number"], 3)
        self.assertEqual(gap_observations(path, "G10"), {"enumeration_completeness": "partial"})

    def test_gap_receipts_retain_raw_bodies_without_promoting_native_authority(self):
        path, payloads = self.gap_fixture("G02")
        evidence = raw_control_evidence(path)
        self.assertEqual(len(evidence["bodies"]), len(payloads))
        self.assertEqual(evidence["source_origin"], "synthetic")
        self.assertIs(evidence["native_source_observation"], False)
        with self.assertRaises(ValueError):
            prepare_gap_control(path, self.root / "unknown-gap", "not-a-frozen-case")

    def test_gap_adapter_cannot_replace_changed_missing_or_mixed_findings_with_unresolved(self):
        run = SystemRun("uncede", self.root, frozen_protocol(), Path("/unused"), None, None, 5, False)
        report = {"result": {"findings": [{"obligation": "a", "status": "changed"},
                                           {"obligation": "b", "status": "unresolved"}]}}
        self.assertEqual(run.finding_consensus(report, ["a"]), "changed")
        self.assertEqual(run.finding_consensus(report, ["b"]), "unresolved")
        self.assertIsNone(run.finding_consensus(report, ["a", "b"]))
        self.assertIsNone(run.finding_consensus(report, ["missing"]))
        self.assertIsNone(run.finding_consensus(None, ["b"]))

    def test_public_assessment_failure_never_becomes_an_invented_checker_report(self):
        run = SystemRun("uncede", self.root / "run", frozen_protocol(), Path("/unused"), None, None, 5, False)
        run.run_directory.mkdir(parents=True)
        (run.run_directory / "objects").mkdir()
        run.object_input(run.run_directory, {"capture": "0" * 64, "contract": "1" * 64,
                                            "plan": "2" * 64, "tables": []}, "candidate")
        class ReadOnlySubject:
            def snapshot(self, document):
                return {"document": document, "synthetic_unit_observation": True}
        run.client = ReadOnlySubject()
        calls = []
        def local_cli(label, arguments, allowed=(0,), native=False):
            calls.append(arguments[0])
            self.assertIs(native, False)
            result = {"origin": "synthetic", "capture": "3" * 64} if arguments[0] == "capture" else None
            receipt = run.evidence.put(label, {"synthetic_runner_unit_test": True,
                                               "parsed": result}, "candidate_report")
            return result, receipt, 1
        run.cli_run = local_cli
        seed = read_json(Path(__file__).with_name("seed-workspace.json"))
        fixture = prepare_fixture(self.root / "input", seed)
        run.source_gap_controls(fixture, "unit-subject")
        self.assertNotIn("check", calls)
        for control in ("G02", "G03", "G04", "G05", "G09", "G10"):
            row = run.rows[control]
            self.assertEqual(row["status"], "executed")
            self.assertEqual(row["observations"]["findings"], {})
            self.assertEqual(row["observations"]["outcome"], "blocked_without_frozen_finding_inventory")


if __name__ == "__main__":
    unittest.main()
