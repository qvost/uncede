"""Source-bound literals and bounded campaign inputs, with no native self-admission."""

from __future__ import annotations

import copy
import json
from pathlib import Path
import re

from evidence_integrity import BoundedCas, bounded_bytes, retain_closure
from protocol import PROFILE, load_json, require, write_once
from support import encoded, sha


SUPPORTED = {"title", "rich_text", "number", "checkbox", "relation", "formula"}
API_VERSION = "2026-12-01"


def complete_rows(source, pages, properties, version):
    """Independently admit the retained row request/response series before using any row."""
    require(pages and version == API_VERSION, "healthy row series or pinned source version is absent")
    receipt_ids = [r.get("id") for r, _ in pages]
    require(all(isinstance(key, str) and key for key in receipt_ids)
            and len(set(receipt_ids)) == len(receipt_ids), "source row receipt identities are absent or duplicate")
    pages = sorted(pages, key=lambda pair: pair[0].get("enumeration", {}).get("ordinal", -1))
    cursor, cursors, rows, ids = None, set(), [], set()
    for index, (receipt, body) in enumerate(pages):
        request, enumeration = receipt["request"], receipt["enumeration"]
        payload = request.get("body")
        projection = request.get("query", {}).get("filter_properties", [])
        require(receipt["kind"] == {"type": "rows", "data_source": source}
                and request["method"] == "POST" and request["path"] == f"/v1/data_sources/{source}/query"
                and request["headers"] == {"Notion-Version": API_VERSION}
                and set(request["query"]) == {"filter_properties"}
                and len(projection) == len(set(projection)) and set(projection) == set(properties)
                and isinstance(payload, dict) and set(payload) == ({"page_size", "result_type", "archive_status"}
                    | ({"start_cursor"} if cursor is not None else set()))
                and type(payload.get("page_size")) is int and 1 <= payload["page_size"] <= 100
                and payload.get("result_type") == "page" and payload.get("archive_status") == "active"
                and payload.get("start_cursor") == cursor, "source row request identity or cursor differs")
        more = index + 1 < len(pages)
        require(type(enumeration["ordinal"]) is int and enumeration["ordinal"] == index
                and enumeration["series"] == f"rows:{source}" and enumeration["has_more"] is more
                and enumeration["next_receipt"] == (pages[index + 1][0]["id"] if more else None)
                and body.get("object") == "list" and body.get("has_more") is more
                and body.get("request_status", {}).get("type", "complete") == "complete"
                and isinstance(body.get("results"), list) and len(body["results"]) <= payload["page_size"],
                "healthy authored row enumeration chain is incomplete or inconsistent")
        if more:
            cursor = body.get("next_cursor")
            require(isinstance(cursor, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", cursor)
                    and cursor not in cursors, "source row continuation is absent, invalid or repeated")
            cursors.add(cursor)
        else:
            require("next_cursor" in body and body["next_cursor"] is None,
                    "terminal source row response retains or omits its continuation state")
        for row in body["results"]:
            require(row["object"] == "page" and row["id"] not in ids
                    and row["parent"]["data_source_id"] == source,
                    "source row identity is duplicate or misplaced")
            ids.add(row["id"])
            rows.append(row)
    return rows


def complete_property_pages(source, page, property, pages, version):
    """Validate native property GET continuations independently of row admission and Checking."""
    require(pages and len(pages) <= 4 and version == API_VERSION, "source property series or version differs")
    receipt_ids = [r.get("id") for r, _ in pages]
    require(all(isinstance(key, str) and key for key in receipt_ids)
            and len(set(receipt_ids)) == len(receipt_ids), "source property receipt identities are absent or duplicate")
    cursor, cursors = None, set()
    for index, (receipt, body) in enumerate(pages):
        request, enumeration = receipt["request"], receipt["enumeration"]
        query = request.get("query", {})
        more = index + 1 < len(pages)
        require(receipt["kind"] == {"type": "property", "data_source": source, "page": page, "property": property}
                and request["method"] == "GET" and request["path"] == f"/v1/pages/{page}/properties/{property}"
                and request["headers"] == {"Notion-Version": API_VERSION} and request.get("body") is None
                and query == {"page_size": ["25"], **({"start_cursor": [cursor]} if cursor is not None else {})}
                and type(enumeration["ordinal"]) is int and enumeration["ordinal"] == index
                and enumeration["series"] == f"property:{source}:{page}:{property}"
                and enumeration["has_more"] is more
                and enumeration["next_receipt"] == (pages[index + 1][0]["id"] if more else None)
                and body.get("object") == "list" and body.get("has_more") is more
                and body.get("request_status", {}).get("type", "complete") == "complete"
                and isinstance(body.get("results"), list) and len(body["results"]) <= 25,
                "source property request or complete page chain differs")
        if more:
            cursor = body.get("next_cursor")
            require(isinstance(cursor, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", cursor)
                    and cursor not in cursors, "source property continuation is absent, invalid or repeated")
            cursors.add(cursor)
        else:
            require("next_cursor" in body and body["next_cursor"] is None,
                    "terminal source property response retains or omits its continuation state")


def validate_literal_schema(fixture, tables, fields, literal):
    """Validate the declared source semantics without consulting a compiler plan."""
    for address, target_name in literal["relations"].items():
        table_name, property_name = address.split(".")
        source = fixture["sources"][table_name]["data_source"]
        expected_target = fixture["sources"][target_name]["data_source"]
        relation = tables[source][property_name]
        require(relation["type"] == "relation"
                and relation["relation"]["data_source_id"] == expected_target,
                "source relation schema targets a different declared table")
    for address, operand_name in literal["formula_operands"].items():
        table_name, formula_name = address.split(".")
        source = fixture["sources"][table_name]["data_source"]
        properties = tables[source]
        formula, operand = properties[formula_name], properties[operand_name]
        require(formula["type"] == "formula" and operand["type"] == "number"
                and formula["formula"]["expression"] == literal["formula_expression"]
                and literal["formula_expression"] == f'prop("{operand_name}") * 2',
                "source formula expression or numeric operand differs from literal scope")
    distinguish = literal["distinguishing_property"]
    values = []
    for label in literal["duplicate_names"]:
        record = fixture["pages"][label]
        value = fields[record["id"]][distinguish]
        require(value["type"] == "rich_text", "distinguishing source scalar has a different kind")
        values.append("".join(part["plain_text"] for part in value["rich_text"]))
    require(all(values) and len(values) == len(set(values)),
            "duplicate names lack distinct nonempty auxiliary scalar values")


def validate_formula_trace(trace, object_value, record, formula, operand, inputs, outputs):
    steps = trace["steps"]
    require(len(steps) == 2 * len(inputs) and len(inputs) == len(outputs),
            "source formula trace differs from the literal sequence length")
    for index, (value, answer) in enumerate(zip(inputs, outputs, strict=True)):
        require(steps[2 * index] == {"type": "edit", "edit": {"type": "set_field",
                    "record": record, "property": operand, "value": value}}
                and type(steps[2 * index]["edit"]["value"]) is int
                and steps[2 * index + 1] == {"type": "query", "query": {"type": "field",
                    "record": record, "property": formula}},
                "source formula trace inputs or query identities differ from literals")
        receipts = [r for r in trace["observations"] if r["kind"]["step"] == 2 * index + 1]
        require(len(receipts) == 1, "source formula query has extra or missing receipts")
        body = object_value(receipts[0]["response"]["body"])
        observed = body.get("formula", {}).get("number")
        require(body.get("object") == "property_item" and body.get("id") == formula
                and body.get("type") == "formula" and body["formula"].get("type") == "number"
                and type(observed) in {int, float} and observed == answer,
                "actual native source formula output differs from literal expectation")


def read_reference(directory, name, kind=None):
    value = json.loads(bounded_bytes(Path(directory) / (name + ".ref"), 16384))
    require(value.get("format_version") == 1 and value.get("kind") == (kind or name),
            "v1 artifact reference kind differs")
    return value["digest"]


def put_object(directory, value):
    raw = encoded(value)
    return _put_raw_object(directory, raw)


def put_capture_manifest(directory, value):
    """Store a CaptureManifest using Rust's typed struct and nested map order."""
    raw = encode_capture_manifest(value)
    return _put_raw_object(directory, raw)


def put_candidate_manifest(directory, value):
    """Store a CandidateManifest using Rust's typed struct and nested field order."""
    raw = encode_candidate_manifest(value)
    return _put_raw_object(directory, raw)


def encode_capture_manifest(value):
    """Match compact serde_json output after CaptureManifest deserialization."""
    manifest = _ordered_typed(value, (
        "format_version", "origin", "api_version", "scope", "interval",
        "observations", "limits", "assumptions", "parent",
    ), defaults={"limits": [], "assumptions": [], "parent": None}, transforms={
        "scope": lambda item: _ordered_typed(item, ("instance", "data_sources")),
        "interval": lambda item: _ordered_typed(item, ("started_ms", "finished_ms")),
        "observations": lambda items: [
            _capture_observation(item) for item in _typed_list(items, "observations")
        ],
        "limits": lambda items: [
            _ordered_typed(item, ("code", "detail", "observations"),
                           defaults={"observations": []})
            for item in _typed_list(items, "limits")
        ],
    })
    require(manifest["origin"] in {"native", "synthetic", "imported"},
            "capture manifest origin is not a declared EvidenceOrigin")
    return json.dumps(manifest, ensure_ascii=False, allow_nan=False,
                      sort_keys=False, separators=(",", ":")).encode()


def encode_candidate_manifest(value):
    """Match compact serde_json output for CandidateManifest fingerprints."""
    manifest = _candidate_struct(value, (
        "format_version", "capture", "contract", "plan", "run_id",
        "destination", "tables", "created_ms",
    ), transforms={
        "destination": lambda item: _candidate_struct(item, ("base_url", "document_id")),
        "tables": _candidate_tables,
    })
    return json.dumps(manifest, ensure_ascii=False, allow_nan=False,
                      sort_keys=False, separators=(",", ":")).encode()


def _candidate_tables(value):
    require(isinstance(value, list), "candidate manifest tables are not an array")
    return [_candidate_table(item) for item in value]


def _candidate_table(value):
    return _candidate_struct(value, (
        "source_data_source", "destination_table", "properties", "rows",
    ), transforms={
        "properties": _candidate_properties,
        "rows": _candidate_rows,
    })


def _candidate_properties(value):
    require(isinstance(value, list), "candidate manifest properties are not an array")
    return [_candidate_struct(item, (
        "source_property", "destination_column", "disposition",
    ), transforms={"disposition": _candidate_disposition}) for item in value]


def _candidate_disposition(value):
    require(isinstance(value, dict), "candidate manifest disposition is not an object")
    fields = {
        "native": ("type",),
        "materialized": ("type", "reason"),
        "archived": ("type", "blob"),
        "omitted": ("type", "reason"),
    }.get(value.get("type"))
    require(fields is not None, "candidate manifest disposition type is unsupported")
    return _candidate_struct(value, fields)


def _candidate_rows(value):
    require(isinstance(value, list), "candidate manifest rows are not an array")
    return [_candidate_struct(item, ("source_record", "destination_row")) for item in value]


def _candidate_struct(value, fields, *, transforms=None):
    return _ordered_typed(value, fields, transforms=transforms, subject="candidate manifest")


def _capture_observation(value):
    return _ordered_typed(value, (
        "id", "kind", "observed_ms", "request", "response", "enumeration", "transformations",
    ), defaults={"enumeration": None, "transformations": []}, transforms={
        "kind": _capture_kind,
        "request": _capture_request,
        "response": _capture_response,
        "enumeration": _capture_enumeration,
    })


def _capture_kind(value):
    fields = {
        "schema": ("type", "data_source", "phase"),
        "rows": ("type", "data_source"),
        "property": ("type", "data_source", "page", "property"),
        "access": ("type", "data_source"),
        "source_trace": ("type", "trace", "step"),
    }
    require(isinstance(value, dict), "capture observation kind is not an object")
    kind = value.get("type")
    require(kind in fields, "capture observation kind is unsupported")
    return _ordered_typed(value, fields[kind])


def _capture_request(value):
    return _ordered_typed(value, ("method", "path", "headers", "query", "body"),
        defaults={"headers": {}, "query": {}, "body": None}, transforms={
            "headers": _sorted_json_object,
            "query": _sorted_json_object,
            "body": _sorted_json_value,
        })


def _capture_response(value):
    return _ordered_typed(value, ("status", "headers", "body"),
        defaults={"headers": {}}, transforms={"headers": _sorted_json_object})


def _capture_enumeration(value):
    if value is None:
        return None
    return _ordered_typed(value, ("series", "ordinal", "has_more", "next_receipt"),
                          defaults={"next_receipt": None})


def _typed_list(value, name, subject="capture manifest"):
    require(isinstance(value, list), f"{subject} {name} is not an array")
    return value


def _ordered_typed(value, fields, *, defaults=None, transforms=None, subject="capture manifest"):
    require(isinstance(value, dict), f"{subject} typed value is not an object")
    defaults = defaults or {}
    transforms = transforms or {}
    allowed = set(fields)
    require(not (set(value) - allowed), f"{subject} has an unknown typed field")
    require(not (allowed - set(value) - set(defaults)),
            f"{subject} is missing a required typed field")
    result = {}
    for field in fields:
        item = value[field] if field in value else defaults[field]
        transform = transforms.get(field)
        result[field] = transform(item) if transform else item
    return result


def _sorted_json_object(value):
    require(isinstance(value, dict), "capture manifest map is not an object")
    return {key: _sorted_json_value(value[key]) for key in sorted(value)}


def _sorted_json_value(value):
    if isinstance(value, dict):
        return {key: _sorted_json_value(value[key]) for key in sorted(value)}
    if isinstance(value, list):
        return [_sorted_json_value(item) for item in value]
    return value


def _put_raw_object(directory, raw):
    key = sha(raw)
    path = Path(directory) / "objects" / key
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    if path.exists():
        require(bounded_bytes(path) == raw, "v1 CAS object conflicts")
    else:
        with path.open("xb") as stream:
            stream.write(raw)
        path.chmod(0o600)
    return key


class SourceInputs:
    """Load a current-campaign collector descriptor. Qualification stays pending."""

    def __init__(self, directory, suite, campaign, freeze_digest):
        self.source = Path(directory)
        self.descriptor = load_json(self.source / "source.json")
        d = self.descriptor
        require(d.get("campaign") == campaign and d.get("freeze_sha256") == freeze_digest
                and d.get("schema") in suite["schemas"], "source belongs to another campaign/freeze")
        self.schema = d["schema"]
        self.capture, self.contract_key = d["capture"], d["contract"]
        self.roots = [self.capture, self.contract_key, d["fixture"],
                      *d["traces"].values(), *d["attempts"], *d["provision_attempts"]]
        self.cas = BoundedCas(self.source)
        self.graph = self.cas.closure(self.roots)
        self.contract = self.object(self.contract_key)
        self.captured = self.object(self.capture)
        self.fixture = self.object(d["fixture"])
        require(self.fixture.get("schema") == self.schema
                and self.fixture.get("origin") == "native"
                and self.fixture.get("behavior_profile") == PROFILE
                and self.captured.get("origin") == "native"
                and self.captured["scope"] == self.fixture["scope"]
                and self.contract.get("capture") == self.capture
                and self.contract.get("behavior_profile") == PROFILE,
                "source identities, profile or fixture scope differ")
        self.origin = "native"
        self.traces = {o: (key, self.object(key)) for o, key in d["traces"].items()}
        obligations = {o["id"]: o for o in self.contract["obligations"]}
        require(len(obligations) == len(self.contract["obligations"]), "duplicate source obligations")
        required = {key for key, o in obligations.items() if o["evidence"] == "native_trace"}
        require(required == set(self.traces), "source traces differ from declared edit inventory")
        for key, (_, trace) in self.traces.items():
            require(trace.get("origin") == "native" and trace.get("capture") == self.capture
                    and trace.get("contract") == self.contract_key and trace.get("obligation") == key
                    and obligations[key]["scenario"] == {"type": "edit_trace", "steps": trace["steps"]},
                    "source trace differs from its contract")
            observations, steps = trace["observations"], trace["steps"]
            require(0 < len(steps) <= 128 and 0 < len(observations) <= 640,
                    "source trace steps or observations exceed declared bounds")
            seen_steps = set()
            for observation in observations:
                kind = observation["kind"]
                require(kind["type"] == "source_trace" and kind["trace"] == key
                        and type(kind["step"]) is int and 0 <= kind["step"] < len(steps)
                        and observation["response"]["status"] == 200,
                        "source trace lacks successful step-bound receipts")
                seen_steps.add(kind["step"])
            require(seen_steps == set(range(len(steps))), "source trace has an unobserved declared step")
        attempts = [self.object(key) for key in d["attempts"]]
        require(required <= {a.get("obligation") for a in attempts
                            if a.get("execution_complete") is True
                            and a.get("restoration_verified") is True
                            and a.get("capture") == self.capture
                            and a.get("contract") == self.contract_key},
                "source attempt restoration proof is incomplete")
        require(all(a.get("restoration_verified") is True for a in attempts),
                "source has an unrestored attempt; retain but do not execute candidates")
        require(all(a.get("kind") == "notion_source_attempt" and a.get("origin") == "native"
                    and a.get("observations") for a in attempts),
                "source restoration attempts lack actual retained request observations")
        self.assess_args = ["--behavior-profile", PROFILE]
        self.capture_graph = self.cas.closure([self.capture, self.contract_key])
        self.tables, self.fields, self.relations = self._read_source(suite["schemas"][self.schema])
        literal = suite["schemas"][self.schema]
        for address, operand_name in literal["formula_operands"].items():
            table_name, formula_name = address.split(".")
            source = self.fixture["sources"][table_name]["data_source"]
            formula, operand = self.tables[source][formula_name], self.tables[source][operand_name]
            for record in self.fixture["pages"].values():
                if record["data_source"] == source:
                    trace = self.traces[f"edits:{source}:{record['id']}:{formula['id']}"][1]
                    validate_formula_trace(trace, self.object, {"data_source": source, "id": record["id"]},
                        formula["id"], operand["id"], suite["formula_inputs"], suite["formula_outputs"])
        expected = self.healthy_expectations()
        require(set(expected) == set(obligations),
                "independent literal inventory differs from frozen source contract")

    def object(self, key):
        return json.loads(self.cas.read(key))

    def _read_source(self, literal):
        tables, fields, relations, chains, row_pages = {}, {}, {}, {}, {}
        for receipt in self.captured["observations"]:
            require(receipt["response"]["status"] == 200, "healthy source has unsuccessful observations")
            body, kind = self.object(receipt["response"]["body"]), receipt["kind"]
            if kind["type"] == "schema":
                source = kind["data_source"]
                require(body.get("object") == "data_source" and body["id"] == source,
                        "source schema identity differs")
                props = body["properties"]
                if source in tables:
                    require(tables[source] == props, "source schema changed during capture")
                tables[source] = props
            elif kind["type"] == "rows":
                row_pages.setdefault(kind["data_source"], []).append((receipt, body))
            elif kind["type"] == "property":
                chains.setdefault((kind["page"], kind["property"]), []).append((receipt, body))
        require(set(tables) == set(self.fixture["scope"]["data_sources"]), "source schema scope differs")
        require(set(row_pages) == set(tables), "source row series scope differs")
        for source, pages in row_pages.items():
            for row in complete_rows(source, pages, [p["id"] for p in tables[source].values()],
                                     self.captured.get("api_version")):
                require(row["id"] not in fields, "source row identity appears in more than one table")
                fields[row["id"]] = row["properties"]
        require(set(fields) == {r["id"] for r in self.fixture["pages"].values()}, "source row scope differs")
        for name, count in literal["tables"].items():
            source = self.fixture["sources"][name]["data_source"]
            require(len([r for r in self.fixture["pages"].values() if r["data_source"] == source]) == count,
                    "authored table cardinality differs from literal manifest")
            require({n: p["type"] for n, p in tables[source].items()} == literal["properties"][name],
                    "authored source property inventory differs")
        validate_literal_schema(self.fixture, tables, fields, literal)
        for address, members in literal["relation_memberships"].items():
            page, prop = self.address(address, tables)
            value = fields[page["id"]][prop["name"]]
            inline = [v["id"] for v in value["relation"]]
            pages = sorted(chains.get((page["id"], prop["id"]), []),
                           key=lambda pair: pair[0].get("enumeration", {}).get("ordinal", -1))
            observed = []
            if pages:
                complete_property_pages(page["data_source"], page["id"], prop["id"], pages,
                                        self.captured.get("api_version"))
                for receipt, body in pages:
                    require(all(item.get("id") == prop["id"] and item.get("type") == "relation"
                                for item in body["results"]), "source property item identity or kind differs")
                    observed.extend(item["relation"]["id"] for item in body["results"])
            else:
                require(value.get("has_more") is False, "source relation tail is unobserved")
                observed = inline
            wanted = [self.fixture["pages"][label]["id"] for label in members]
            require(len(observed) == len(set(observed)) and set(observed) == set(wanted),
                    "actual source membership differs from literal fixture")
            if len(members) > 25:
                require(value.get("has_more") is True and len(inline) == 25 and len(pages) >= 2,
                        "large relation did not exercise native inline truncation and property pagination")
            relations[(page["id"], prop["id"])] = observed
        duplicate = [fields[self.fixture["pages"][r]["id"]]["Name"] for r in literal["duplicate_names"]]
        require(duplicate[0]["title"] == duplicate[1]["title"], "duplicate display labels were not authored")
        if "null_scalar" in literal:
            page, prop = self.address(literal["null_scalar"], tables)
            require(fields[page["id"]][prop["name"]]["number"] is None, "ordinary null scalar is absent")
        return tables, fields, relations

    def address(self, address, tables=None):
        label, name = address.split(".")
        record = self.fixture["pages"][label]
        properties = (tables if tables is not None else self.tables)[record["data_source"]]
        return record, properties[name]

    def healthy_expectations(self):
        result = {"destination:owner_only": "matched", "destination:consistent_state": "matched",
                  "capture:scope": "matched", "source:sharing": "unresolved"}
        if any(r.get("transformations") for r in self.captured["observations"]):
            result["source:native_channel_byte_equality"] = "unresolved"
        for source, properties in self.tables.items():
            result["identity:" + source] = "matched"
            for prop in properties.values():
                if prop["type"] not in SUPPORTED:
                    result[f"feature:{source}:{prop['id']}"] = "unresolved"
            for record in self.fixture["pages"].values():
                if record["data_source"] != source:
                    continue
                result[f"record:{source}:{record['id']}"] = "matched"
                for prop in properties.values():
                    suffix = f"{source}:{record['id']}:{prop['id']}"
                    result["snapshot:" + suffix] = "matched" if prop["type"] in SUPPORTED else "unresolved"
                    if prop["type"] == "formula":
                        result["formula:" + suffix] = result["edits:" + suffix] = "matched"
                    if prop["type"] == "relation":
                        result["membership:" + suffix] = "matched"
                        if self.relations[(record["id"], prop["id"])]:
                            result["rename:" + suffix] = "matched"
        return result

    def expected(self, case):
        if case["expectation"] == "healthy_inventory":
            return self.healthy_expectations()
        record, prop = self.address(case["cell"])
        suffix = f"{record['data_source']}:{record['id']}:{prop['id']}"
        return {prefix + ":" + suffix: status for prefix, status in case["expectation"].items()}

    def family_bindings(self, case):
        expected = self.expected(case)
        contextual = {"backup_restore": {"recovery", "offline", "isolation"},
                      "stale": {"isolation"}}.get(case["operation"], set())
        result = {}
        for key in expected:
            prefix, _, suffix = key.partition(":")
            if prefix in {"identity", "record"}:
                family = "identity"
            elif prefix in {"rename", "membership"}:
                family = "ref_edits"
            elif prefix in {"edits", "formula"}:
                family = "formula_edits"
            elif prefix == "snapshot":
                source, record, prop = suffix.split(":", 2)
                property = next(p for p in self.tables[source].values() if p["id"] == prop)
                if property["type"] == "formula":
                    family = "formula_snapshot"
                elif property["type"] == "relation":
                    family = "single_ref" if len(self.relations[(record, prop)]) == 1 else "ref_list"
                else:
                    family = "scalar"
            else:
                family = "isolation"
            result[key] = [declared for declared in case["families"]
                           if declared == family or declared in contextual]
            require(result[key], "literal obligation has no declared semantic or contextual family")
        return result

    def copy_objects(self, directory, keys):
        objects = Path(directory) / "objects"
        objects.mkdir(parents=True, exist_ok=True, mode=0o700)
        require(not objects.is_symlink(), "indirect v1 object store")
        for key in keys:
            path, raw = objects / key, self.cas.read(key)
            if path.exists():
                require(bounded_bytes(path) == raw, "v1 object conflict")
            else:
                with path.open("xb") as stream:
                    stream.write(raw)
                path.chmod(0o600)

    def copy_capture(self, directory):
        require(not Path(directory).exists(), "v1 capture input must be fresh")
        self.copy_objects(directory, self.capture_graph)
        write_once(Path(directory) / "capture.ref", {"format_version": 1, "kind": "capture", "digest": self.capture})

    def copy_traces(self, directory):
        self.copy_objects(directory, self.graph)

    def trace_arguments(self):
        return [arg for key, _ in self.traces.values() for arg in ("--source-trace", key)]

    def retain(self, evidence, relative):
        return retain_closure(evidence, self.source, relative, self.roots, purpose="current_campaign_source")

    def without_trace(self, obligation):
        result = copy.copy(self)
        result.traces = {key: value for key, value in self.traces.items() if key != obligation}
        require(len(result.traces) + 1 == len(self.traces), "missing-trace control target is absent")
        return result
