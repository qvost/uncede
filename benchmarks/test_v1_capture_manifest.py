"""Typed capture-manifest bytes must match the Rust struct serialization order."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

BENCHMARKS = Path(__file__).resolve().parent
sys.path[:0] = [str(BENCHMARKS / "v1"), str(BENCHMARKS)]
from inputs import encode_capture_manifest, put_object


def manifest_fixture():
    kinds = [
        {"type": "schema", "data_source": "source", "phase": "initial"},
        {"type": "rows", "data_source": "source"},
        {"type": "property", "data_source": "source", "page": "page", "property": "relation"},
        {"type": "access", "data_source": "source"},
        {"type": "source_trace", "trace": "trace", "step": 0},
    ]
    observations = []
    for index, kind in enumerate(kinds):
        observations.append({
            "id": f"receipt-{index}",
            "kind": kind,
            "observed_ms": index + 1,
            "request": {
                "method": "GET",
                "path": "/v1/example",
                "headers": {"z-header": "z", "a-header": "a"},
                "query": {"z-query": ["z"], "a-query": ["a"]},
                "body": {"z-body": 2, "a-body": {"z-child": True, "a-child": None}},
            },
            "response": {
                "status": 200,
                "headers": {"z-header": "z", "a-header": "a"},
                "body": "sha256:" + "0" * 64,
            },
            "enumeration": {
                "series": "series",
                "ordinal": index,
                "has_more": False,
                "next_receipt": None,
            },
            "transformations": [],
        })
    return {
        "format_version": 1,
        "origin": "synthetic",
        "api_version": "2026-12-01",
        "scope": {"instance": "workspace", "data_sources": ["source"]},
        "interval": {"started_ms": 1, "finished_ms": 9},
        "observations": observations,
        "limits": [{"code": "bounded", "detail": "fixture", "observations": ["receipt-0"]}],
        "assumptions": ["authored"],
        "parent": "sha256:" + "1" * 64,
    }


class CaptureManifestEncoding(unittest.TestCase):
    def test_structs_and_all_observation_variants_use_serde_field_order(self):
        raw = encode_capture_manifest(manifest_fixture())
        value = json.loads(raw)

        self.assertEqual(list(value), [
            "format_version", "origin", "api_version", "scope", "interval",
            "observations", "limits", "assumptions", "parent",
        ])
        self.assertEqual(list(value["scope"]), ["instance", "data_sources"])
        self.assertEqual(list(value["interval"]), ["started_ms", "finished_ms"])
        self.assertEqual(list(value["limits"][0]), ["code", "detail", "observations"])
        self.assertEqual(
            [list(item["kind"]) for item in value["observations"]],
            [
                ["type", "data_source", "phase"],
                ["type", "data_source"],
                ["type", "data_source", "page", "property"],
                ["type", "data_source"],
                ["type", "trace", "step"],
            ],
        )
        for item in value["observations"]:
            self.assertEqual(list(item), [
                "id", "kind", "observed_ms", "request", "response", "enumeration", "transformations",
            ])
            self.assertEqual(list(item["request"]), ["method", "path", "headers", "query", "body"])
            self.assertEqual(list(item["request"]["headers"]), ["a-header", "z-header"])
            self.assertEqual(list(item["request"]["query"]), ["a-query", "z-query"])
            self.assertEqual(list(item["request"]["body"]), ["a-body", "z-body"])
            self.assertEqual(list(item["request"]["body"]["a-body"]), ["a-child", "z-child"])
            self.assertEqual(list(item["response"]), ["status", "headers", "body"])
            self.assertEqual(list(item["response"]["headers"]), ["a-header", "z-header"])
            self.assertEqual(list(item["enumeration"]), ["series", "ordinal", "has_more", "next_receipt"])
        self.assertNotIn(b": ", raw)
        self.assertNotIn(b", ", raw)

    def test_serde_defaults_and_optional_nulls_are_materialized(self):
        value = manifest_fixture()
        value.pop("limits")
        value.pop("assumptions")
        value.pop("parent")
        receipt = value["observations"][0]
        receipt.pop("enumeration")
        receipt.pop("transformations")
        receipt["request"].pop("headers")
        receipt["request"].pop("query")
        receipt["request"].pop("body")
        receipt["response"].pop("headers")

        normalized = json.loads(encode_capture_manifest(value))
        self.assertEqual(normalized["limits"], [])
        self.assertEqual(normalized["assumptions"], [])
        self.assertIsNone(normalized["parent"])
        self.assertIsNone(normalized["observations"][0]["enumeration"])
        self.assertEqual(normalized["observations"][0]["transformations"], [])
        self.assertEqual(normalized["observations"][0]["request"]["headers"], {})
        self.assertEqual(normalized["observations"][0]["request"]["query"], {})
        self.assertIsNone(normalized["observations"][0]["request"]["body"])
        self.assertEqual(normalized["observations"][0]["response"]["headers"], {})

    def test_unknown_typed_fields_are_rejected(self):
        value = manifest_fixture()
        value["unexpected"] = True
        with self.assertRaisesRegex(ValueError, "unknown typed field"):
            encode_capture_manifest(value)

    def test_ordinary_cas_objects_keep_sorted_key_encoding(self):
        with tempfile.TemporaryDirectory(prefix="uncede-capture-manifest-") as temporary:
            digest = put_object(temporary, {"z": 1, "a": 2})
            raw = (Path(temporary) / "objects" / digest).read_bytes()
        self.assertEqual(raw, b'{"a":2,"z":1}')


if __name__ == "__main__":
    unittest.main()
