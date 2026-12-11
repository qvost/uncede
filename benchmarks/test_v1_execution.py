"""Authored local transport and recipe controls, never native-source admission."""

import contextlib
import copy
import http.server
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
import urllib.request
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "v1"))
from baselines import baseline_recipe
from execution import TypedProxy, pinned_command
from inputs import validate_formula_trace
from protocol import manifest
from support import Evidence, NoRedirect, encoded, file_sha


class IndependentFormulaLiterals(unittest.TestCase):
    def test_declared_inputs_and_actual_query_outputs_are_separate_literal_checks(self):
        suite = manifest()
        record = {"data_source": "authored-projects", "id": "project"}
        trace, bodies = {"steps": [], "observations": []}, {}
        for index, (value, answer) in enumerate(zip(suite["formula_inputs"], suite["formula_outputs"], strict=True)):
            trace["steps"].extend([
                {"type": "edit", "edit": {"type": "set_field", "record": record, "property": "estimate", "value": value}},
                {"type": "query", "query": {"type": "field", "record": record, "property": "double"}}])
            key = str(index)
            bodies[key] = {"object": "property_item", "id": "double", "type": "formula",
                           "formula": {"type": "number", "number": answer}}
            trace["observations"].append({"kind": {"step": 2 * index + 1}, "response": {"body": key}})
        def validate():
            validate_formula_trace(trace, bodies.__getitem__, record, "double", "estimate",
                                   suite["formula_inputs"], suite["formula_outputs"])
        validate()
        for label in ["operand", "query", "answer", "boolean"]:
            old_trace, old_bodies = copy.deepcopy(trace), copy.deepcopy(bodies)
            if label == "operand":
                trace["steps"][0]["edit"]["property"] = "other"
            elif label == "query":
                trace["steps"][1]["query"]["property"] = "estimate"
            else:
                bodies["0"]["formula"]["number"] = True if label == "boolean" else 6
            with self.subTest(label=label), self.assertRaises(ValueError):
                validate()
            trace, bodies = old_trace, old_bodies


class Recipes(unittest.TestCase):
    def source(self):
        people, projects = "authored-people", "authored-projects"
        source = SimpleNamespace(fixture={"sources": {"People": {"data_source": people},
            "Projects": {"data_source": projects}}, "pages": {}}, tables={}, fields={}, relations={})
        source.tables[people] = {"Name": {"id": "name", "type": "title"},
                                "Score": {"id": "score", "type": "number"}}
        source.tables[projects] = {"Name": {"id": "name", "type": "title"},
            "Estimate": {"id": "estimate", "type": "number"},
            "People": {"id": "people", "type": "relation", "relation": {"data_source_id": people}},
            "Double": {"id": "double", "type": "formula", "formula": {"expression": 'prop("Estimate") * 2'}}}
        for index in range(27):
            rid = f"person-{index:02d}"
            source.fixture["pages"][rid] = {"id": rid, "data_source": people}
            source.fields[rid] = {"Name": {"type": "title", "title": [{"plain_text": "Acme"}]},
                                  "Score": {"type": "number", "number": None if index == 0 else index}}
        for count in (0, 2, 26):
            rid = f"project-{count}"
            source.fixture["pages"][rid] = {"id": rid, "data_source": projects}
            source.fields[rid] = {"Name": {"type": "title", "title": [{"plain_text": rid}]},
                "Estimate": {"type": "number", "number": 3},
                "People": {"type": "relation", "has_more": count > 25,
                           "relation": [{"id": f"person-{i:02d}"} for i in range(min(count, 25))]},
                "Double": {"type": "formula", "formula": {"type": "number", "number": 6}}}
            source.relations[(rid, "people")] = [f"person-{index:02d}" for index in range(count)]
        return source

    def test_manual_native_retains_empty_and_paginated_members_and_formula(self):
        recipe = baseline_recipe(self.source(), "manual-native")
        project = next(a for a in recipe["actions"] if a[1] == "Projects")
        columns = {c["id"]: c for c in project[2]}
        self.assertEqual(columns["People"]["type"], "RefList:People")
        self.assertEqual(columns["Double"]["formula"], "$Estimate * 2")
        rows = {r["fields"]["UncedeSourceId"]: r for r in recipe["rows"]["authored-projects"]}
        self.assertEqual(rows["project-0"]["fields"]["People"], ["L"])
        self.assertEqual(len(rows["project-26"]["fields"]["People"]), 27)
        self.assertNotIn("Double", rows["project-2"]["fields"])
        people = {r["fields"]["UncedeSourceId"]: r for r in recipe["rows"]["authored-people"]}
        self.assertEqual(rows["project-2"]["fields"]["People"],
                         ["L", people["person-00"]["id"], people["person-01"]["id"]])
        self.assertIsNone(people["person-00"]["fields"]["Score"])

    def test_api_derived_csv_is_frozen_relation_text_and_preserves_null_scalars(self):
        recipe = baseline_recipe(self.source(), "api_derived_csv")
        columns = {c["id"]: c for a in recipe["actions"] if a[1] == "Projects" for c in a[2]}
        self.assertEqual(columns["People"]["type"], "Text")
        self.assertFalse(columns["Double"]["isFormula"])
        rows = {r["fields"]["UncedeSourceId"]: r for r in recipe["rows"]["authored-projects"]}
        self.assertEqual(json.loads(rows["project-26"]["fields"]["People"]),
                         [f"person-{i:02d}" for i in range(26)])
        self.assertEqual(rows["project-2"]["fields"]["Double"], 6)
        people = {r["fields"]["UncedeSourceId"]: r for r in recipe["rows"]["authored-people"]}
        self.assertIsNone(people["person-00"]["fields"]["Score"])
        self.assertTrue(recipe["csv"]["Projects"].startswith(b"UncedeSourceId,"))


class RetainedExecution(unittest.TestCase):
    def test_timeout_records_failed_process_and_never_inherits_source_or_llm_secrets(self):
        with tempfile.TemporaryDirectory(prefix="uncede-v1-command-") as temporary:
            root = Path(temporary)
            binary = root / "authored-tool"
            binary.write_bytes(b"authored executable identity")
            run = SimpleNamespace(evidence=Evidence(root / "e"), command_count=0, timing=[],
                                  client=SimpleNamespace(_token="authored-destination-token"))
            with patch("execution.subprocess.run", side_effect=subprocess.TimeoutExpired("authored", 1, output=b"{}")) as command:
                with self.assertRaisesRegex(ValueError, "timed out"):
                    pinned_command(run, "authored-timeout", binary, file_sha(binary), [], endpoint="http://127.0.0.1:1")
            self.assertEqual(set(command.call_args.kwargs["env"]), {"PATH", "LANG", "GRIST_URL", "GRIST_API_KEY"})
            receipt = json.loads((run.evidence.root / run.evidence.entries[-1]["path"]).read_bytes())
            self.assertTrue(receipt["timed_out"])
            self.assertIsNone(receipt["returncode"])
            self.assertFalse(receipt["source_api_access"])

    def test_real_loopback_binary_transport_preserves_bytes_and_bounds_import_scope(self):
        with tempfile.TemporaryDirectory(prefix="uncede-v1-binary-") as temporary:
            observed = []
            sqlite = b"SQLite format 3\0" + b"authored loopback fixture"
            class Handler(http.server.BaseHTTPRequestHandler):
                def log_message(self, *_):
                    pass
                def do_GET(self):
                    self.respond(sqlite, "application/octet-stream")
                def do_POST(self):
                    raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                    observed.append((self.path, self.headers.get("Content-Type"), raw))
                    self.respond(encoded({"id": "authored-import-" + str(len(observed))}), "application/json")
                def respond(self, raw, kind):
                    self.send_response(200)
                    self.send_header("Content-Type", kind)
                    self.send_header("Content-Length", str(len(raw)))
                    self.end_headers()
                    self.wfile.write(raw)
            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
            thread = threading.Thread(target=server.serve_forever)
            thread.start()
            try:
                owned = set()
                client = SimpleNamespace(base=f"http://127.0.0.1:{server.server_port}",
                    workspace=5, _token="authored-test-token", requests=0, errors=0,
                    opener=urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect()),
                    register=owned.add)
                evidence = Evidence(Path(temporary) / "e", secret=client._token)
                with TypedProxy(client, evidence) as proxy:
                    boundary = "uncede" + "a" * 32
                    kind = "multipart/form-data; boundary=" + boundary
                    raw = (f'--{boundary}\r\nContent-Disposition: form-data; name="upload"; filename="restored.grist"\r\n'
                           'Content-Type: application/octet-stream\r\n\r\n').encode() + sqlite + f"\r\n--{boundary}--\r\n".encode()
                    for _ in range(2):
                        request = urllib.request.Request(proxy.url + "/api/workspaces/5/import", data=raw,
                                                          headers={"Content-Type": kind})
                        with urllib.request.urlopen(request, timeout=3) as response:
                            self.assertEqual(response.status, 200)
                    self.assertEqual(observed[0], ("/api/workspaces/5/import", kind, raw))
                    with urllib.request.urlopen(proxy.url + "/api/docs/authored-import-1/download", timeout=3) as response:
                        self.assertEqual(response.read(), sqlite)
                    request = urllib.request.Request(proxy.url + "/api/workspaces/5/import", data=raw,
                                                      headers={"Content-Type": kind})
                    with self.assertRaises(Exception):
                        urllib.request.urlopen(request, timeout=3)
                    self.assertEqual(len(observed), 2)
                    self.assertEqual(owned, {"authored-import-1", "authored-import-2"})
            finally:
                server.shutdown()
                server.server_close()
                thread.join(timeout=3)


if __name__ == "__main__":
    unittest.main()
