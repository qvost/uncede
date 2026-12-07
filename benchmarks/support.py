"""Independent bounded observations and baseline construction for public cases."""

from __future__ import annotations

import copy
import csv
import hashlib
import io
import json
import os
import platform
import re
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "crates/capture/tests/fixtures"
SOURCE_CUSTOMERS = "10000000-0000-4000-8000-000000000001"
SOURCE_TASKS = "10000000-0000-4000-8000-000000000002"
SOURCE_TASK = "40000000-0000-4000-8000-000000000001"
SOURCE_NORTH = "30000000-0000-4000-8000-000000000001"
SOURCE_SOUTH = "30000000-0000-4000-8000-000000000002"
MAX_BODY = 32 * 1024 * 1024


def encoded(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False,
                      sort_keys=True, separators=(",", ":")).encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def file_sha(path):
    return sha(Path(path).read_bytes())


def read_json(path):
    return json.loads(Path(path).read_text())


def read_object(directory, digest):
    if not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise ValueError("invalid content identity")
    data = (Path(directory) / "objects" / digest).read_bytes()
    if sha(data) != digest:
        raise ValueError("content identity mismatch")
    return json.loads(data)


def read_ref(directory, kind):
    reference = read_json(Path(directory) / f"{kind}.ref")
    if reference.get("kind") != kind or reference.get("format_version") != 1:
        raise ValueError("invalid object reference")
    return read_object(directory, reference["digest"])


class Evidence:
    def __init__(self, root, secret=None):
        self.root = Path(root)
        self.secret = secret
        self.counter = 0
        self.bytes = 0
        self.entries = []

    def safe(self, value):
        if isinstance(value, str):
            return value.replace(self.secret, "[REDACTED_RUNTIME_CREDENTIAL]") if self.secret else value
        if isinstance(value, dict):
            return {self.safe(key): self.safe(item) for key, item in value.items()}
        if isinstance(value, (list, tuple)):
            return [self.safe(item) for item in value]
        return value

    def put(self, name, value, kind):
        self.counter += 1
        path = Path("evidence") / f"{self.counter:05d}-{name}.json"
        return self.write(path, encoded(self.safe(value)) + b"\n", kind)

    def write(self, relative, data, kind):
        relative = Path(relative)
        target = self.root / relative
        if relative.is_absolute() or ".." in relative.parts:
            raise ValueError("evidence must remain inside the run directory")
        if self.secret and self.secret.encode() in data:
            raise ValueError("refusing to retain a runtime credential")
        self.bytes += len(data)
        if self.bytes > 256 * 1024 * 1024:
            raise RuntimeError("benchmark retained-evidence budget exhausted")
        target.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        with target.open("xb") as stream:
            stream.write(data)
        target.chmod(0o600)
        item = {"path": str(relative), "sha256": sha(data), "kind": kind}
        self.entries.append(item)
        return item


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class Grist:
    """Restrict writes to this invocation's created documents and explicit workspace."""

    def __init__(self, base, token, workspace, evidence):
        parsed = urllib.parse.urlsplit(base)
        loopback = parsed.hostname in {"localhost", "127.0.0.1", "::1"}
        if (parsed.username or parsed.password or parsed.query or parsed.fragment
                or not parsed.hostname or not (parsed.scheme == "https"
                or parsed.scheme == "http" and loopback)):
            raise ValueError("GRIST_URL requires HTTPS or loopback HTTP, without credentials")
        if not token or "\n" in token or "\r" in token:
            raise ValueError("runtime Grist credential is absent or invalid")
        self.base = base.rstrip("/")
        self._token = token
        self.workspace = workspace
        self.evidence = evidence
        self.owned = set()
        self.requests = 0
        self.errors = 0
        self.applied_rows = 0
        self.opener = urllib.request.build_opener(
            urllib.request.ProxyHandler({}), NoRedirect())
        self.initial_documents = set()
        self.owner = None

    def request(self, method, *segments, payload=None, query=None):
        if self.requests >= 2000:
            raise RuntimeError("benchmark request budget exhausted")
        if method != "GET":
            permitted = (len(segments) == 4 and tuple(segments[:2]) == ("api", "workspaces")
                         and str(segments[2]) == str(self.workspace) and segments[3] == "docs")
            permitted |= (len(segments) >= 3 and tuple(segments[:2]) == ("api", "docs")
                          and segments[2] in self.owned)
            if not permitted:
                raise ValueError("write is outside this invocation's synthetic documents")
        path = "/" + "/".join(urllib.parse.quote(str(s), safe="") for s in segments)
        if query:
            path += "?" + urllib.parse.urlencode(query)
        data = None if payload is None else encoded(payload)
        request = urllib.request.Request(self.base + path, data=data, method=method,
                                        headers={"Authorization": "Bearer " + self._token,
                                                 "Content-Type": "application/json"})
        self.requests += 1
        began = time.perf_counter_ns()
        try:
            with self.opener.open(request, timeout=60) as response:
                status = response.status
                raw = response.read(MAX_BODY + 1)
        except urllib.error.HTTPError as error:
            status = error.code
            raw = error.read(MAX_BODY + 1)
        except (urllib.error.URLError, TimeoutError, OSError):
            self.errors += 1
            self.evidence.put("http-transport-error", {
                "method": method, "path": path, "status": "transport_error",
                "elapsed_ns": time.perf_counter_ns() - began}, "destination_request_log")
            raise RuntimeError("Grist request failed before an HTTP response") from None
        if len(raw) > MAX_BODY:
            self.errors += 1
            raise RuntimeError("Grist response exceeds benchmark byte bound")
        try:
            body = json.loads(raw) if raw else None
        except (ValueError, UnicodeError):
            body = {"unparsed_body": raw.decode("utf-8", errors="replace")}
        self.evidence.put("http", {"method": method, "path": path, "request": payload,
                                  "status": status, "body": body,
                                  "elapsed_ns": time.perf_counter_ns() - began},
                          "destination_request_log")
        if not 200 <= status < 300:
            self.errors += 1
            raise RuntimeError(f"Grist returned HTTP {status}")
        return body

    def inventory(self):
        workspace = self.request("GET", "api", "workspaces", self.workspace)
        docs = workspace.get("docs")
        if not isinstance(docs, list):
            raise ValueError("destination document inventory is unobserved")
        return {item["id"] for item in docs}

    def assert_private(self, access):
        roles = {None: 0, "viewers": 1, "editors": 2, "owners": 3}
        if access.get("personal") is True or access.get("public") is True:
            raise ValueError("effective private access is unestablished")
        inherited = roles[access.get("maxInheritedRole")]
        users = access.get("users")
        if not isinstance(users, list) or not users:
            raise ValueError("complete effective access inventory is missing")
        owner_seen = False
        seen = set()
        for user in users:
            uid = user["id"]
            if uid in seen:
                raise ValueError("duplicate effective principal")
            seen.add(uid)
            effective = max(roles[user.get("access")],
                            min(roles[user.get("parentAccess")], inherited))
            if uid == self.owner:
                owner_seen = effective == 3
            elif effective:
                raise ValueError("another principal has effective access")
            if user.get("anonymous") is True and effective:
                raise ValueError("anonymous access is present")
        if not owner_seen:
            raise ValueError("current principal is not the effective owner")

    def preflight(self):
        profile = self.request("GET", "api", "profile", "user")
        if profile.get("anonymous") is True or not isinstance(profile.get("id"), int):
            raise ValueError("authenticated destination owner is unobserved")
        self.owner = profile["id"]
        access = self.request("GET", "api", "workspaces", self.workspace, "access")
        self.assert_private(access)
        self.initial_documents = self.inventory()

    def register(self, document):
        if not isinstance(document, str) or not document or document in self.initial_documents:
            raise ValueError("candidate is not a newly created benchmark document")
        metadata = self.request("GET", "api", "docs", document)
        if metadata.get("workspace", {}).get("id") != self.workspace:
            raise ValueError("candidate belongs to another workspace")
        self.assert_private(self.request("GET", "api", "docs", document, "access"))
        self.owned.add(document)

    def create(self, name):
        document = self.request("POST", "api", "workspaces", self.workspace, "docs",
                                payload={"name": name})
        self.register(document)
        return document

    def snapshot(self, document):
        if document not in self.owned:
            raise ValueError("observation requires this invocation's document")
        self.assert_private(self.request("GET", "api", "docs", document, "access"))
        before = self.request("GET", "api", "docs", document, "states")
        inventory = self.request("GET", "api", "docs", document, "tables")
        tables = {}
        for table in inventory["tables"]:
            tid = table["id"]
            columns = self.request("GET", "api", "docs", document, "tables", tid, "columns",
                                   query={"hidden": "true"})
            rows = self.request("GET", "api", "docs", document, "tables", tid, "records",
                                query={"hidden": "true"})
            tables[tid] = {"columns": columns["columns"], "rows": rows["records"]}
        after = self.request("GET", "api", "docs", document, "states")
        self.assert_private(self.request("GET", "api", "docs", document, "access"))
        if before.get("states", [])[:1] != after.get("states", [])[:1]:
            raise RuntimeError("destination changed during benchmark observation")
        result = {"document": document, "state": after.get("states", [])[:1], "tables": tables}
        self.evidence.put("snapshot", result, "native_destination_snapshot")
        return result

    def cell(self, document, table, row, column, value):
        self.request("PATCH", "api", "docs", document, "tables", table, "records",
                     payload={"records": [{"id": row, "fields": {column: value}}]})

    def column(self, document, table, column, fields):
        self.request("PATCH", "api", "docs", document, "tables", table, "columns",
                     payload={"columns": [{"id": column, "fields": fields}]})

    def apply(self, document, actions):
        return self.request("POST", "api", "docs", document, "apply", payload=actions)


def prepare_fixture(destination, seed, source_name="customers-tasks"):
    """Author a synthetic seed matching the frozen public contract, without native tags."""
    original = FIXTURES / source_name
    manifest = read_json(original / "capture.json")
    blobs = {}
    for observation in manifest["observations"]:
        old = original / observation["response"]["body_path"]
        data = old.read_bytes()
        if sha(data) != observation["response"]["body_sha256"]:
            raise ValueError("source fixture body failed integrity verification")
        body = json.loads(data)
        source = observation["request"]["path"].split("/")[3]
        if source_name == "customers-tasks":
            if body.get("object") == "data_source" and body["id"] == SOURCE_CUSTOMERS:
                body["properties"]["Code"] = {
                    "id": "bcod", "name": "Code", "type": "rich_text", "rich_text": {}}
            for row in body.get("results", []):
                if row.get("parent", {}).get("data_source_id") == SOURCE_CUSTOMERS:
                    recipe = seed["customers"][0 if row["id"] == SOURCE_NORTH else 1]
                    row["properties"]["Active"]["checkbox"] = recipe["active"]
                    row["properties"]["Code"] = {
                        "id": "bcod", "type": "rich_text", "rich_text": [
                            {"type": "text", "plain_text": recipe["code"],
                             "text": {"content": recipe["code"], "link": None}}]}
            if observation["request"]["path"] == f"/v1/data_sources/{SOURCE_CUSTOMERS}/query":
                observation["request"]["query"].append(["filter_properties", "bcod"])
        retained = json.dumps(body, ensure_ascii=False, allow_nan=False, sort_keys=True, indent=2).encode() + b"\n"
        digest = sha(retained)
        relative = f"objects/{digest}.json"
        blobs[relative] = retained
        observation["response"]["body_path"] = relative
        observation["response"]["body_sha256"] = digest
    manifest["fixture_name"] = "benchmark-" + source_name
    manifest["channel"]["source_instance"] = "synthetic:uncede-benchmark-" + source_name
    manifest["limitations"].append("Authored public benchmark input, never a native source observation")
    manifest["transformations"].append("Benchmark seed assigns explicit Code and Active values before all candidates")
    destination.mkdir(parents=True, mode=0o700)
    for relative, data in blobs.items():
        path = destination / relative
        path.parent.mkdir(exist_ok=True, mode=0o700)
        path.write_bytes(data)
    data = json.dumps(manifest, ensure_ascii=False, allow_nan=False, sort_keys=True, indent=2).encode() + b"\n"
    (destination / "capture.json").write_bytes(data)
    (destination / "capture.sha256").write_text(sha(data) + "\n")
    return destination / "capture.json"


def source_tables(manifest_path):
    """Read typed fixture observations independently of Uncede's source decoders."""
    root = Path(manifest_path).parent
    capture = read_json(manifest_path)
    if capture["evidence_kind"] != "synthetic_api_fixture":
        raise ValueError("benchmark source must remain explicitly synthetic")
    tables = {}
    for observation in capture["observations"]:
        body_path = root / observation["response"]["body_path"]
        if file_sha(body_path) != observation["response"]["body_sha256"]:
            raise ValueError("fixture object identity mismatch")
        value = read_json(body_path)
        if value.get("object") == "data_source":
            table = tables.setdefault(value["id"], {"rows": {}})
            table["name"] = "".join(x["plain_text"] for x in value["title"])
            table["properties"] = value["properties"]
        for row in value.get("results", []):
            if row.get("object") == "page":
                source = row["parent"]["data_source_id"]
                tables.setdefault(source, {"rows": {}})["rows"][row["id"]] = row
    return tables


def scalar(property):
    kind = property["type"]
    value = property[kind]
    if kind in {"title", "rich_text"}:
        return "".join(part["plain_text"] for part in value)
    if kind in {"checkbox", "number"}:
        return value
    if kind == "formula" and value["type"] == "number":
        return value["number"]
    if kind == "relation":
        return [item["id"] for item in value]
    raise ValueError("baseline fixture exceeds its disclosed first-route scope")


def make_baseline(client, name, fixture, evidence):
    """Build reviewed identity mappings from equal observations, never a compiler plan."""
    tables = source_tables(fixture)
    document = client.create("Uncede benchmark " + name + " " + str(time.time_ns()))
    ids = {source: table["name"] for source, table in tables.items()}
    row_ids = {source: {rid: 100 + i for i, rid in enumerate(sorted(table["rows"], reverse=True))}
               for source, table in tables.items()}
    source_for_record = {rid: source for source, table in tables.items() for rid in table["rows"]}
    actions = []
    rows = {}
    for source, table in sorted(tables.items()):
        columns = [{"id": "SourceID", "type": "Text", "isFormula": False}]
        for label, prop in table["properties"].items():
            kind = prop["type"]
            definition = {"id": label, "label": label, "isFormula": False,
                          "type": {"checkbox": "Bool", "number": "Numeric", "formula": "Numeric"}.get(kind, "Text")}
            if name == "manual-native" and kind == "relation":
                definition["type"] = "Ref:" + ids[prop["relation"]["data_source_id"]]
            if name == "manual-native" and kind == "formula":
                if prop["formula"]["expression"] != 'prop("Estimate") * 2':
                    raise ValueError("manual route supports only the reviewed times-two formula")
                definition.update(isFormula=True, formula="$Estimate * 2")
            columns.append(definition)
        actions.append(["AddTable", ids[source], columns])
        prepared = []
        for rid, row in sorted(table["rows"].items(), reverse=True):
            fields = {"SourceID": rid}
            for label, prop in row["properties"].items():
                value = scalar(prop)
                if prop["type"] == "relation":
                    value = (row_ids[source_for_record[value[0]]][value[0]] if value else 0) if name == "manual-native" else (value[0] if value else "")
                if not (name == "manual-native" and prop["type"] == "formula"):
                    fields[label] = value
            prepared.append({"id": row_ids[source][rid], "fields": fields})
        if name == "csv-frozen":
            headers = ["SourceID"] + sorted(table["properties"])
            stream = io.StringIO(newline="")
            writer = csv.DictWriter(stream, fieldnames=headers)
            writer.writeheader()
            for row in prepared:
                writer.writerow(row["fields"])
            evidence.write(Path("baselines") / (ids[source] + ".csv"), stream.getvalue().encode(), "csv_snapshot")
            imported = list(csv.DictReader(io.StringIO(stream.getvalue())))
            for old, imported_row in zip(prepared, imported):
                fields = dict(imported_row)
                for label, prop in table["properties"].items():
                    if prop["type"] == "checkbox":
                        fields[label] = fields[label] == "True"
                    elif prop["type"] in {"number", "formula"}:
                        fields[label] = json.loads(fields[label]) if fields[label] else None
                old["fields"] = fields
        rows[source] = prepared
    client.apply(document, actions)
    for source, prepared in sorted(rows.items()):
        fields = {key: [row["fields"][key] for row in prepared] for key in prepared[0]["fields"]}
        client.apply(document, [["BulkAddRecord", ids[source], [r["id"] for r in prepared], fields]])
        client.applied_rows += len(prepared)
    evidence.put("baseline-description", {
        "name": name, "document": document, "source_fixture_sha256": file_sha(fixture),
        "information_access": "identical complete synthetic raw capture supplied to Uncede",
        "mapping": {"tables": ids, "rows": row_ids},
        "repairs": "manual-native explicitly reconstructs native references and the reviewed native formula; csv-frozen preserves typed snapshot values and source-ID relation text without semantic repairs",
        "csv_import": "stdlib CSV roundtrip followed by typed Grist API population, not the ordinary Grist CSV importer",
        "report_metrics": "unavailable; baselines do not implement preservation reports",
        "human_time_comparison": "not measured; this executable records the reviewed mapping recipe"}, "baseline_manifest")
    return document


def independent_state(snapshot):
    """Resolve actual reference rows and typed values, ignoring candidate identity claims."""
    tables = snapshot["tables"]
    if "Customers" not in tables or "Tasks" not in tables:
        raise ValueError("first-route table names are unavailable")
    def labels(table):
        return {col["fields"].get("label", col["id"]): col for col in table["columns"]}
    customers, tasks = tables["Customers"], tables["Tasks"]
    cc, tc = labels(customers), labels(tasks)
    def get(row, columns, label):
        col = columns.get(label)
        return row["fields"].get(col["id"]) if col else None
    by_code = {get(row, cc, "Code"): row for row in customers["rows"]}
    task = next((row for row in tasks["rows"] if get(row, tc, "Name") == "Prepare estimate"), None)
    if task is None and len(tasks["rows"]) == 1:
        task = tasks["rows"][0]
    if task is None:
        raise ValueError("task identity is not independently observable")
    reference = tc.get("Customer", {}).get("fields", {}).get("type", "")
    target_id = get(task, tc, "Customer")
    target = next((row for row in customers["rows"] if row["id"] == target_id), None) if reference == "Ref:Customers" else None
    state = {"customers": {"count": len(customers["rows"])}, "tasks": {"count": len(tasks["rows"])},
             "task": {"customer_code": get(target, cc, "Code") if target else None,
                      "customer_name": get(target, cc, "Name") if target else None,
                      "estimate": get(task, tc, "Estimate"), "double": get(task, tc, "Double")},
             "customer_active_by_code": {code: get(row, cc, "Active") for code, row in by_code.items() if code is not None},
             "reference_type": reference}
    bindings = {"customer_columns": cc, "task_columns": tc,
                "customers_by_code": by_code, "task": task}
    return state, bindings


def host_metadata(cli):
    return {"platform": platform.platform(), "python": platform.python_version(),
            "cpu_count": os.cpu_count(), "load_average": os.getloadavg(),
            "binary_sha256": file_sha(cli), "timing_claim": "diagnostic elapsed time only; no performance superiority claim",
            "cache_policy": "fresh destination documents; source fixture reused; server caches uncontrolled",
            "isolation": "shared local user; no adversarial process isolation or egress denial established"}
