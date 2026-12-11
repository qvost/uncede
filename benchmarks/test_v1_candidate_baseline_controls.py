"""Offline controls for v1 typed candidate fingerprints and RefList write order."""

from pathlib import Path
import json
import sys
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

BENCHMARKS = Path(__file__).resolve().parent
sys.path[:0] = [str(BENCHMARKS / "v1"), str(BENCHMARKS)]

from baselines import prepare_pair
from inputs import encode_candidate_manifest, put_candidate_manifest, read_reference
from native_campaign import Member
from protocol import write_once
from support import Evidence, encoded, sha
from variants import bind_checking_view


def candidate_fixture():
    return {
        "format_version": 1,
        "capture": "a" * 64,
        "contract": "b" * 64,
        "plan": "c" * 64,
        "run_id": "candidate-run",
        "destination": {"base_url": "http://127.0.0.1:4090", "document_id": "document-1"},
        "tables": [{
            "source_data_source": "people-source",
            "destination_table": "People",
            "properties": [
                {"source_property": "name", "destination_column": "Name", "disposition": {"type": "native"}},
                {"source_property": "notes", "destination_column": "Notes",
                 "disposition": {"type": "materialized", "reason": "authored"}},
                {"source_property": "archive", "destination_column": "Archive",
                 "disposition": {"type": "archived", "blob": "d" * 64}},
                {"source_property": "private", "destination_column": "Private",
                 "disposition": {"type": "omitted", "reason": "outside scope"}},
            ],
            "rows": [
                {"source_record": "person-2", "destination_row": 102},
                {"source_record": "person-1", "destination_row": 101},
            ],
        }],
        "created_ms": 123456789,
    }


def people_projects_source():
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
        record = f"person-{index:02d}"
        source.fixture["pages"][record] = {"id": record, "data_source": people}
        source.fields[record] = {"Name": {"type": "title", "title": [{"plain_text": "Acme"}]},
                                 "Score": {"type": "number", "number": None if index == 0 else index}}
    for count in (0, 2, 26):
        record = f"project-{count}"
        source.fixture["pages"][record] = {"id": record, "data_source": projects}
        source.fields[record] = {"Name": {"type": "title", "title": [{"plain_text": record}]},
            "Estimate": {"type": "number", "number": 3},
            "People": {"type": "relation", "has_more": count > 25,
                       "relation": [{"id": f"person-{i:02d}"} for i in range(min(count, 25))]},
            "Double": {"type": "formula", "formula": {"type": "number", "number": 6}}}
        source.relations[(record, "people")] = [f"person-{index:02d}" for index in range(count)]
    return source


class CandidateManifestEncoding(unittest.TestCase):
    def test_struct_and_disposition_fields_follow_rust_order(self):
        value = candidate_fixture()
        encoded_value = json.loads(encode_candidate_manifest(value))
        self.assertEqual(list(encoded_value), [
            "format_version", "capture", "contract", "plan", "run_id", "destination", "tables", "created_ms",
        ])
        self.assertEqual(list(encoded_value["destination"]), ["base_url", "document_id"])
        table = encoded_value["tables"][0]
        self.assertEqual(list(table), ["source_data_source", "destination_table", "properties", "rows"])
        self.assertEqual(list(table["properties"][0]), ["source_property", "destination_column", "disposition"])
        self.assertEqual([list(prop["disposition"]) for prop in table["properties"]], [
            ["type"], ["type", "reason"], ["type", "blob"], ["type", "reason"],
        ])
        self.assertEqual(list(table["rows"][0]), ["source_record", "destination_row"])
        self.assertNotIn(b": ", encode_candidate_manifest(value))
        self.assertNotIn(b", ", encode_candidate_manifest(value))

    def test_typed_candidate_cas_bytes_and_ordinary_object_encoding_stay_distinct(self):
        with tempfile.TemporaryDirectory(prefix="uncede-candidate-manifest-") as temporary:
            root = Path(temporary)
            digest = put_candidate_manifest(root, candidate_fixture())
            raw = (root / "objects" / digest).read_bytes()
            generic = encoded({"z": 1, "a": 2})
        self.assertEqual(raw, encode_candidate_manifest(candidate_fixture()))
        self.assertEqual(sha(raw), digest)
        self.assertEqual(generic, b'{"a":2,"z":1}')

    def test_unknown_typed_fields_are_rejected(self):
        value = candidate_fixture()
        value["unexpected"] = True
        with self.assertRaisesRegex(ValueError, "candidate manifest has an unknown typed field"):
            encode_candidate_manifest(value)


class CatalogSource:
    def __init__(self):
        orders, lines, products = "a-orders", "b-lines", "c-products"
        self.capture = "1" * 64
        self.contract_key = "2" * 64
        self.graph = []
        self.fixture = {"sources": {
            "Orders": {"data_source": orders},
            "Lines": {"data_source": lines},
            "Products": {"data_source": products},
        }, "pages": {}}
        self.tables = {
            products: {
                "Name": {"id": "product-name", "type": "title"},
                "Price": {"id": "price", "type": "number"},
            },
            lines: {
                "Name": {"id": "line-name", "type": "title"},
                "Product": {"id": "product", "type": "relation", "relation": {"data_source_id": products}},
                "Quantity": {"id": "quantity", "type": "number"},
                "Double": {"id": "double", "type": "formula",
                           "formula": {"expression": 'prop("Quantity") * 2'}},
            },
            orders: {
                "Name": {"id": "order-name", "type": "title"},
                "Lines": {"id": "lines", "type": "relation", "relation": {"data_source_id": lines}},
                "Status": {"id": "status", "type": "select"},
            },
        }
        self.fields, self.relations = {}, {}
        self._page(products, "product-1", {"Name": self._title("Product one"), "Price": self._number(4)})
        self._page(products, "product-2", {"Name": self._title("Product two"), "Price": self._number(7)})
        self._page(products, "product-3", {"Name": self._title("Product three"), "Price": self._number(9)})
        self._page(lines, "line-1", {"Name": self._title("Line one"), "Product": {"type": "relation"},
                                      "Quantity": self._number(3), "Double": self._formula(6)})
        self._page(lines, "line-2", {"Name": self._title("Line two"), "Product": {"type": "relation"},
                                      "Quantity": self._number(5), "Double": self._formula(10)})
        self._page(lines, "line-3", {"Name": self._title("Line three"), "Product": {"type": "relation"},
                                      "Quantity": self._number(2), "Double": self._formula(4)})
        self._page(orders, "order-1", {"Name": self._title("Three line order"), "Lines": {"type": "relation"},
                                        "Status": {"type": "select", "select": {"name": "Open"}}})
        self._page(orders, "order-0", {"Name": self._title("Empty order"), "Lines": {"type": "relation"},
                                        "Status": {"type": "select", "select": {"name": "Open"}}})
        self.relations.update({
            ("line-1", "product"): ["product-1"],
            ("line-2", "product"): ["product-2"],
            ("line-3", "product"): ["product-3"],
            ("order-1", "lines"): ["line-2", "line-1", "line-3"],
            ("order-0", "lines"): [],
        })

    @staticmethod
    def _title(value):
        return {"type": "title", "title": [{"plain_text": value}]}

    @staticmethod
    def _number(value):
        return {"type": "number", "number": value}

    @staticmethod
    def _formula(value):
        return {"type": "formula", "formula": {"type": "number", "number": value}}

    def _page(self, source, record, fields):
        self.fixture["pages"][record] = {"id": record, "data_source": source}
        self.fields[record] = fields

    def copy_objects(self, *_):
        pass


class RecordingClient:
    def __init__(self):
        self.counter = 0
        self.calls = []
        self.states = {}
        self.applied_rows = 0

    def create(self, _name):
        self.counter += 1
        document = f"authored-document-{self.counter}"
        self.states[document] = {}
        return document

    def apply(self, document, actions):
        self.calls.append((document, actions))
        tables = self.states[document]
        for action in actions:
            if action[0] == "AddTable":
                _, name, columns = action
                for column in columns:
                    target = column["type"].removeprefix("RefList:")
                    if column["type"].startswith("RefList:") and target not in tables:
                        raise AssertionError("RefList schema preceded its target table")
                tables[name] = {"columns": {column["id"]: column for column in columns}, "rows": {}}
            elif action[0] == "BulkAddRecord":
                _, name, row_ids, fields = action
                table = tables[name]
                for index, row_id in enumerate(row_ids):
                    values = {field: cells[index] for field, cells in fields.items()}
                    for field, value in values.items():
                        column_type = table["columns"][field]["type"]
                        if column_type.startswith("RefList:"):
                            self.assert_targets_exist(tables, column_type.removeprefix("RefList:"), value)
                    table["rows"][row_id] = values
            else:
                raise AssertionError(f"unexpected baseline action {action[0]}")

    @staticmethod
    def assert_targets_exist(tables, target, value):
        if not isinstance(value, list) or not value or value[0] != "L":
            raise AssertionError("RefList value lost its typed marker")
        if target not in tables or any(row not in tables[target]["rows"] for row in value[1:]):
            raise AssertionError("RefList write preceded one of its target rows")

    def snapshot(self, document):
        return {"tables": {
            name: {"columns": table["columns"], "rows": table["rows"]}
            for name, table in self.states[document].items()
        }}


class RecordingCampaign:
    def __init__(self, source, client, root):
        self.inputs, self.client = source, client
        self.run = SimpleNamespace(root=root, evidence=Evidence(root / "evidence"), created=[], applied_rows=0)
        self.relative = Path("authored-catalog")
        self.label, self.endpoint, self.members = "catalog-control", "http://127.0.0.1:4090", []

    @property
    def original(self):
        return self.members[0]

    @property
    def probe(self):
        return self.members[1]


class CandidateAndWriteOrder(unittest.TestCase):
    def test_baseline_candidates_and_actual_apply_order_cover_both_families(self):
        for system in ("manual-native", "api_derived_csv"):
            with self.subTest(system=system), tempfile.TemporaryDirectory(prefix="uncede-v1-order-") as temporary:
                root = Path(temporary)
                source, client = CatalogSource(), RecordingClient()
                campaign = RecordingCampaign(source, client, root)
                proxy = SimpleNamespace(documents=set())
                prepare_pair(campaign, system, proxy)

                add_tables = [action[1] for action in client.calls[0][1]]
                row_tables = [action[1] for _, actions in client.calls for action in actions
                              if action[0] == "BulkAddRecord"]
                self.assertEqual(add_tables, ["Products", "Lines", "Orders"])
                self.assertEqual(row_tables, ["Products", "Lines", "Orders"] * 2)
                self.assertEqual(campaign.original.before, campaign.probe.before)
                self.assertEqual(client.applied_rows, 16)
                for member in campaign.members:
                    candidate_key = read_reference(member.directory, "candidate")
                    candidate_raw = (member.directory / "objects" / candidate_key).read_bytes()
                    self.assertEqual(sha(candidate_raw), candidate_key)
                    self.assertEqual(candidate_raw, encode_candidate_manifest(member.candidate))

                if system == "manual-native":
                    order_mapping = next(table for table in campaign.original.candidate["tables"]
                                         if table["destination_table"] == "Orders")
                    lines = next(table for table in campaign.original.candidate["tables"]
                                 if table["destination_table"] == "Lines")
                    line_rows = {row["source_record"]: row["destination_row"] for row in lines["rows"]}
                    self.assertEqual(line_rows, {"line-1": 102, "line-2": 101, "line-3": 100})
                    self.assertEqual(order_mapping["destination_table"], "Orders")
                    order_write = client.calls[3][1][0]
                    self.assertEqual(order_write[:3], ["BulkAddRecord", "Orders", [100, 101]])
                    self.assertEqual(order_write[3]["UncedeSourceId"], ["order-1", "order-0"])
                    self.assertEqual(order_write[3]["Lines"], [["L", 101, 102, 100], ["L"]])

    def test_people_projects_pair_preserves_empty_and_26_target_rows(self):
        for system in ("manual-native", "api_derived_csv"):
            with self.subTest(system=system), tempfile.TemporaryDirectory(prefix="uncede-v1-people-order-") as temporary:
                source = people_projects_source()
                source.capture, source.contract_key, source.graph = "1" * 64, "2" * 64, []
                source.copy_objects = lambda *_: None
                client = RecordingClient()
                campaign = RecordingCampaign(source, client, Path(temporary))
                prepare_pair(campaign, system, SimpleNamespace(documents=set()))
                table = campaign.original.before["tables"]["Projects"]
                values = {row["UncedeSourceId"]: row for row in table["rows"].values()}
                relation = values["project-26"]["People"]
                if system == "manual-native":
                    self.assertEqual(values["project-0"]["People"], ["L"])
                    self.assertEqual(len(relation), 27)
                else:
                    self.assertEqual(json.loads(values["project-0"]["People"]), [])
                    self.assertEqual(len(json.loads(relation)), 26)
                for member in campaign.members:
                    key = read_reference(member.directory, "candidate")
                    self.assertEqual((member.directory / "objects" / key).read_bytes(),
                                     encode_candidate_manifest(member.candidate))

    def test_relation_dependency_cycle_is_rejected_before_candidate_creation(self):
        source = CatalogSource()
        source.tables["c-products"]["Orders"] = {
            "id": "orders", "type": "relation", "relation": {"data_source_id": "a-orders"}}
        with self.assertRaisesRegex(ValueError, "dependencies contain a cycle"):
            prepare_pair(RecordingCampaign(source, RecordingClient(), Path("unused")),
                         "manual-native", SimpleNamespace(documents=set()))

    def test_relation_target_outside_selected_tables_is_rejected(self):
        source = CatalogSource()
        source.tables["a-orders"]["Missing"] = {
            "id": "missing", "type": "relation", "relation": {"data_source_id": "unselected-source"}}
        with self.assertRaisesRegex(ValueError, "target is outside the selected source tables"):
            prepare_pair(RecordingCampaign(source, RecordingClient(), Path("unused")),
                         "api_derived_csv", SimpleNamespace(documents=set()))

    def test_checking_view_candidate_uses_typed_manifest_storage(self):
        with tempfile.TemporaryDirectory(prefix="uncede-v1-view-") as temporary:
            root, member_dir = Path(temporary), Path(temporary) / "candidate" / "run"
            candidate = candidate_fixture()
            original_digest = put_candidate_manifest(member_dir, candidate)
            write_once(member_dir / "candidate.ref", {"format_version": 1, "kind": "candidate",
                                                        "digest": original_digest})
            member = Member(member_dir, candidate, {"tables": {}})
            variant = SimpleNamespace(capture="3" * 64, contract_key="4" * 64, graph=[],
                                      copy_objects=lambda *_: None)
            campaign = SimpleNamespace(members=[member], inputs=None)
            with patch("variants.copy_closure"):
                bind_checking_view(campaign, variant, {"id": "authored-view"})

            view_dir = member_dir.parent / "checking-view-authored-view"
            candidate_key = read_reference(view_dir, "candidate")
            raw = (view_dir / "objects" / candidate_key).read_bytes()
            self.assertEqual(candidate_key, sha(encode_candidate_manifest(member.candidate)))
            self.assertEqual(raw, encode_candidate_manifest(member.candidate))
            self.assertEqual(member.candidate["capture"], variant.capture)
            self.assertEqual(member.candidate["contract"], variant.contract_key)


if __name__ == "__main__":
    unittest.main()
