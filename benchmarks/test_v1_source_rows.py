"""Literal source admission must accept complete row chains, not individual terminal pages."""

import copy
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "v1"))
from inputs import SourceInputs


class RowAdmission(unittest.TestCase):
    def setUp(self):
        source = self.source = SourceInputs.__new__(SourceInputs)
        source.fixture = {"scope": {"data_sources": ["people"]},
            "sources": {"People": {"data_source": "people"}},
            "pages": {key: {"id": key, "data_source": "people"} for key in ("a", "b")}}
        self.literal = {"tables": {"People": 2}, "properties": {"People": {"Name": "title", "Code": "rich_text"}},
            "relations": {}, "formula_operands": {}, "distinguishing_property": "Code",
            "relation_memberships": {}, "duplicate_names": ["a", "b"]}
        self.bodies = {"schema": {"object": "data_source", "id": "people", "properties": {
            name: {"id": name.lower(), "type": kind} for name, kind in self.literal["properties"]["People"].items()}}}
        receipts = [{"id": "schema", "kind": {"type": "schema", "data_source": "people"},
                     "response": {"status": 200, "body": "schema"}}]
        for index, key in enumerate(("a", "b")):
            self.bodies[key] = {"object": "list", "results": [{"object": "page", "id": key,
                "parent": {"data_source_id": "people"}, "properties": {
                    "Name": {"type": "title", "title": [{"plain_text": "Acme"}]},
                    "Code": {"type": "rich_text", "rich_text": [{"plain_text": key}]}}}],
                "has_more": index == 0, "next_cursor": "sha256:" + "a" * 64 if index == 0 else None,
                "request_status": {"type": "complete"}}
            body = {"page_size": 100, "result_type": "page", "archive_status": "active"}
            if index:
                body["start_cursor"] = "sha256:" + "a" * 64
            receipts.append({"id": key, "kind": {"type": "rows", "data_source": "people"},
                "request": {"method": "POST", "path": "/v1/data_sources/people/query",
                    "headers": {"Notion-Version": "2026-12-01"}, "query": {"filter_properties": ["name", "code"]}, "body": body},
                "response": {"status": 200, "body": key},
                "enumeration": {"series": "rows:people", "ordinal": index, "has_more": index == 0,
                                "next_receipt": "b" if index == 0 else None}})
        source.captured = {"api_version": "2026-12-01", "observations": receipts}
        source.object = self.bodies.__getitem__

    def check(self):
        return self.source._read_source(self.literal)

    def property_chain(self):
        self.literal["properties"]["People"]["Targets"] = "relation"
        self.literal["relations"]["People.Targets"] = "People"
        self.literal["relation_memberships"]["a.Targets"] = ["a", "b"]
        self.bodies["schema"]["properties"]["Targets"] = {"id": "targets", "name": "Targets", "type": "relation",
            "relation": {"data_source_id": "people"}}
        for receipt in self.source.captured["observations"][1:]:
            receipt["request"]["query"]["filter_properties"].append("targets")
            row = self.bodies[receipt["response"]["body"]]["results"][0]
            row["properties"]["Targets"] = {"type": "relation", "has_more": row["id"] == "a",
                "relation": [{"id": "a"}] if row["id"] == "a" else []}
        for index, target in enumerate(("a", "b")):
            key = "property-" + target
            self.bodies[key] = {"object": "list", "has_more": index == 0,
                "next_cursor": "sha256:" + "c" * 64 if index == 0 else None,
                "results": [{"object": "property_item", "id": "targets", "type": "relation",
                             "relation": {"id": target}}]}
            self.source.captured["observations"].append({"id": key,
                "kind": {"type": "property", "data_source": "people", "page": "a", "property": "targets"},
                "request": {"method": "GET", "path": "/v1/pages/a/properties/targets",
                    "headers": {"Notion-Version": "2026-12-01"}, "body": None,
                    "query": {"page_size": ["25"], **({"start_cursor": ["sha256:" + "c" * 64]} if index else {})}},
                "response": {"status": 200, "body": key},
                "enumeration": {"series": "property:people:a:targets", "ordinal": index,
                    "has_more": index == 0, "next_receipt": "property-b" if index == 0 else None}})

    def extend_chain(self, property):
        tail = self.source.captured["observations"][-1]
        last = copy.deepcopy(tail)
        key = "property-last" if property else "rows-last"
        last["id"] = last["response"]["body"] = key
        last["enumeration"]["ordinal"] = 2
        self.bodies[key] = copy.deepcopy(self.bodies[tail["response"]["body"]])
        self.bodies[key]["results"] = []
        tail["enumeration"].update(has_more=True, next_receipt=key)
        self.bodies[tail["response"]["body"]].update(has_more=True, next_cursor="sha256:" + "d" * 64)
        request = last["request"]["query" if property else "body"]
        request["start_cursor"] = ["sha256:" + "d" * 64] if property else "sha256:" + "d" * 64
        self.source.captured["observations"].append(last)
        return tail, last

    def test_healthy_two_page_chain_and_reordered_receipt_storage(self):
        self.assertEqual(set(self.check()[1]), {"a", "b"})
        self.source.captured["observations"].reverse()
        self.assertEqual(set(self.check()[1]), {"a", "b"})

    def test_missing_tail_and_chain_or_row_corruption_are_rejected(self):
        mutations = ["missing_tail", "duplicate", "misplaced", "series", "ordinal", "link", "cursor",
                     "terminal_cursor", "incomplete", "method", "path", "projection", "version", "duplicate_receipt"]
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                saved_receipts, saved_bodies = copy.deepcopy(self.source.captured), copy.deepcopy(self.bodies)
                first, tail = self.source.captured["observations"][1:]
                if mutation == "missing_tail": self.source.captured["observations"].pop()
                elif mutation == "duplicate": self.bodies["b"]["results"] = copy.deepcopy(self.bodies["a"]["results"])
                elif mutation == "misplaced": self.bodies["b"]["results"][0]["parent"]["data_source_id"] = "other"
                elif mutation == "series": tail["enumeration"]["series"] = "rows:other"
                elif mutation == "ordinal": tail["enumeration"]["ordinal"] = 2
                elif mutation == "link": first["enumeration"]["next_receipt"] = "other"
                elif mutation == "cursor": tail["request"]["body"]["start_cursor"] = "sha256:" + "b" * 64
                elif mutation == "duplicate_receipt":
                    tail["id"] = first["id"]
                    first["enumeration"]["next_receipt"] = first["id"]
                elif mutation == "terminal_cursor": self.bodies["b"]["next_cursor"] = "sha256:" + "b" * 64
                elif mutation == "incomplete": self.bodies["b"]["request_status"]["type"] = "incomplete"
                elif mutation == "method": tail["request"]["method"] = "GET"
                elif mutation == "path": tail["request"]["path"] = "/v1/data_sources/other/query"
                elif mutation == "projection": tail["request"]["query"]["filter_properties"].pop()
                elif mutation == "version": tail["request"]["headers"]["Notion-Version"] = "other"
                with self.assertRaises(ValueError):
                    self.check()
                self.source.captured, self.bodies = saved_receipts, saved_bodies
                self.source.object = self.bodies.__getitem__

    def test_property_request_identity_and_complete_chain_are_independently_admitted(self):
        self.property_chain()
        self.assertEqual(self.check()[2][("a", "targets")], ["a", "b"])
        for mutation in ("method", "path", "cursor", "redacted", "version", "series", "ordinal", "link",
                         "missing_tail", "terminal_cursor", "item_identity", "incomplete", "kind", "duplicate_receipt"):
            with self.subTest(mutation=mutation):
                saved_receipts, saved_bodies = copy.deepcopy(self.source.captured), copy.deepcopy(self.bodies)
                first, tail = self.source.captured["observations"][-2:]
                if mutation == "method": tail["request"]["method"] = "POST"
                elif mutation == "path": tail["request"]["path"] = "/v1/pages/other/properties/targets"
                elif mutation in {"cursor", "redacted"}:
                    tail["request"]["query"]["start_cursor"] = ["[REDACTED]" if mutation == "redacted" else "sha256:" + "e" * 64]
                elif mutation == "version": tail["request"]["headers"]["Notion-Version"] = "other"
                elif mutation == "series": tail["enumeration"]["series"] = "property:other"
                elif mutation == "ordinal": tail["enumeration"]["ordinal"] = 2
                elif mutation == "link": first["enumeration"]["next_receipt"] = None
                elif mutation == "missing_tail": self.source.captured["observations"].pop()
                elif mutation == "terminal_cursor": self.bodies["property-b"]["next_cursor"] = "sha256:" + "e" * 64
                elif mutation == "item_identity": self.bodies["property-b"]["results"][0]["id"] = "other"
                elif mutation == "incomplete": self.bodies["property-b"]["request_status"] = {"type": "incomplete"}
                elif mutation == "kind": tail["kind"]["data_source"] = "other"
                elif mutation == "duplicate_receipt":
                    tail["id"] = first["id"]
                    first["enumeration"]["next_receipt"] = first["id"]
                with self.assertRaises(ValueError):
                    self.check()
                self.source.captured, self.bodies = saved_receipts, saved_bodies
                self.source.object = self.bodies.__getitem__

    def test_three_page_cycle_is_rejected_with_other_chain_metadata_valid(self):
        for property in (False, True):
            with self.subTest(property=property):
                self.setUp()
                if property: self.property_chain()
                tail, last = self.extend_chain(property)
                self.check()
                repeated = "sha256:" + ("c" if property else "a") * 64
                self.bodies[tail["response"]["body"]]["next_cursor"] = repeated
                last["request"]["query" if property else "body"]["start_cursor"] = [repeated] if property else repeated
                with self.assertRaises(ValueError):
                    self.check()


if __name__ == "__main__":
    unittest.main()
