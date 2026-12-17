#!/usr/bin/env python3
"""Run paired native-source controls on fresh restored Grist documents.

Source evidence is read locally. This harness never contacts or edits Notion.
Each healthy or deliberately broken case receives two new restores.
The independent checker consumes original source traces in every case.
"""

from __future__ import annotations

import argparse
import copy
import hashlib
import json
import math
import os
from pathlib import Path
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

from evaluation_storage import expand_finding_dictionary


ROOT = Path(__file__).resolve().parents[1]
MAX_BYTES = 64 * 1024 * 1024
MAX_TOTAL = 256 * 1024 * 1024
MAX_TRACES = 32
MAX_STEPS = 128
MAX_ROWS = 1000
MAX_TABLES = 8
CASES = ("healthy", "wrong-reference", "frozen-formula", "plus-three-formula", "display-text-reference")


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def encoded(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def valid_digest(value):
    return isinstance(value, str) and len(value) == 64 and all(c in "0123456789abcdef" for c in value)


def read_bytes(path, limit=MAX_BYTES):
    metadata = path.lstat()
    require(stat.S_ISREG(metadata.st_mode) and metadata.st_size <= limit, "input must be a bounded regular file")
    with path.open("rb") as stream:
        raw = stream.read(limit + 1)
    require(len(raw) <= limit, "input exceeded its byte bound")
    return raw


def reference(directory, name, kind):
    value = json.loads(read_bytes(directory / name, 16384))
    require(value.get("format_version") == 1 and value.get("kind") == kind and valid_digest(value.get("digest")), "invalid artifact reference")
    return value["digest"]


def object_bytes(directory, key):
    require(valid_digest(key), "invalid object digest")
    raw = read_bytes(directory / "objects" / key)
    require(digest(raw) == key, "CAS object integrity failed")
    return raw


def object_json(directory, key):
    return json.loads(object_bytes(directory, key))


def same_value(a, b):
    if isinstance(a, bool) or isinstance(b, bool):
        return type(a) is type(b) and a == b
    if isinstance(a, (int, float)) and isinstance(b, (int, float)):
        return a == b
    if type(a) is not type(b):
        return False
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(same_value(a[key], b[key]) for key in a)
    if isinstance(a, list):
        return len(a) == len(b) and all(same_value(x, y) for x, y in zip(a, b))
    return a == b


class Inputs:
    def __init__(self, source, backup, selected=()):
        self.source, self.backup = Path(source).resolve(), Path(backup).resolve()
        self.capture = reference(self.source, "capture.ref", "capture")
        self.contract_key = reference(self.source, "contract.ref", "contract")
        self.candidate_key = reference(self.source, "candidate.ref", "candidate")
        self.candidate = object_json(self.source, self.candidate_key)
        self.contract = object_json(self.source, self.contract_key)
        require(self.contract["capture"] == self.capture and self.candidate["capture"] == self.capture and self.candidate["contract"] == self.contract_key, "source dependencies disagree")
        self.backup_key = reference(self.backup, "backup.ref", "backup")
        backup_manifest = object_json(self.backup, self.backup_key)
        require(backup_manifest["candidate"] == self.candidate_key, "backup is not bound to the supplied source run candidate")
        require(reference(self.backup, "capture.ref", "capture") == self.capture and reference(self.backup, "contract.ref", "contract") == self.contract_key, "backup evidence dependencies differ")
        require(object_bytes(self.backup, self.candidate_key) == object_bytes(self.source, self.candidate_key), "backup candidate bytes differ")
        document = read_bytes(self.backup / "document.grist")
        require(document.startswith(b"SQLite format 3\0") and digest(document) == backup_manifest["document_blob"], "portable document integrity failed")
        require(object_bytes(self.backup, backup_manifest["document_blob"]) == document, "portable document and CAS blob differ")
        self.traces, self.graph, self.capture_graph = {}, {}, {}
        key, ancestors = self.capture, set()
        while key is not None:
            require(key not in ancestors and len(ancestors) < 32, "capture ancestry is cyclic or exceeds the control bound")
            ancestors.add(key)
            raw = object_bytes(self.source, key)
            manifest = json.loads(raw)
            require(manifest["format_version"] == 1 and manifest["origin"] == "native", "controls require native source captures")
            self.capture_graph[key] = raw
            for receipt in manifest["observations"]:
                body = receipt["response"]["body"]
                self.capture_graph[body] = object_bytes(self.source, body)
            key = manifest.get("parent")
        candidates = list(selected) if selected else [str(path) for path in sorted(self.source.glob("*.ref"))]
        for item in candidates:
            if valid_digest(item):
                trace_key = item
            else:
                path = Path(item)
                value = json.loads(read_bytes(path, 16384))
                if not selected and value.get("kind") != "source_trace":
                    continue
                require(value.get("kind") == "source_trace" and value.get("format_version") == 1 and valid_digest(value.get("digest")), "invalid source trace reference")
                trace_key = value["digest"]
            raw = object_bytes(self.source, trace_key)
            trace = json.loads(raw)
            require(trace["format_version"] == 1 and trace["origin"] == "native" and trace["capture"] == self.capture, "trace is not bound to this native capture")
            require(0 < len(trace["steps"]) <= MAX_STEPS and len(trace["observations"]) == len(trace["steps"]), "trace exceeds bounds or lacks step receipts")
            obligation = next((o for o in self.contract["obligations"] if o["id"] == trace["obligation"]), None)
            require(obligation and obligation["evidence"] == "native_trace" and obligation["scenario"] == {"type": "edit_trace", "steps": trace["steps"]}, "trace differs from its frozen declared sequence")
            require(trace["obligation"] not in self.traces, "duplicate source trace obligation")
            self.traces[trace["obligation"]] = (trace_key, trace)
            self.graph[trace_key] = raw
            for receipt in trace["observations"]:
                body = receipt["response"]["body"]
                self.graph[body] = object_bytes(self.source, body)
        needed = {o["id"] for o in self.contract["obligations"] if o["required"] and o["evidence"] == "native_trace"}
        require(0 < len(self.traces) <= MAX_TRACES and needed <= self.traces.keys(), "supply native traces for every required edit obligation")
        require(len(self.graph) + len(self.capture_graph) <= 2048 and sum(map(len, self.graph.values())) + sum(map(len, self.capture_graph.values())) <= MAX_TOTAL, "source evidence exceeds control bounds")
        require(0 < len(self.candidate["tables"]) <= MAX_TABLES and sum(len(t["rows"]) for t in self.candidate["tables"]) <= MAX_ROWS, "candidate exceeds control row/table bounds")
        self.selection = self.select_controls()
        self.input_bindings = {"capture": self.capture, "contract": self.contract_key, "candidate": self.candidate_key,
            "backup": self.backup_key, "document_blob": backup_manifest["document_blob"],
            "traces": {obligation: key for obligation, (key, _) in self.traces.items()},
            "trace_closure": {key: len(raw) for key, raw in self.graph.items()}, "capture_closure": {key: len(raw) for key, raw in self.capture_graph.items()}}

    def select_controls(self):
        formula = [t for _, t in self.traces.values() if t["obligation"].startswith("edits:")]
        rename = [t for _, t in self.traces.values() if t["obligation"].startswith("rename:")]
        require(len(formula) == len(rename) == 1, "control requires one formula sequence and one reference rename sequence")
        formula, rename = formula[0], rename[0]
        query = next(s["query"] for s in formula["steps"] if s["type"] == "query")
        require(query["type"] == "field" and all(s["query"] == query for s in formula["steps"] if s["type"] == "query"), "formula queries are outside the bounded control")
        edits = [s["edit"] for s in formula["steps"] if s["type"] == "edit"]
        require(edits and all(e["type"] == "set_field" and e["record"] == query["record"] and e["property"] == edits[0]["property"] for e in edits), "formula edit inputs are not a single declared operand")
        require(len(rename["steps"]) == 2 and rename["steps"][0]["type"] == "edit" and rename["steps"][1]["type"] == "query", "rename sequence is outside the bounded control")
        renamed, reference_query = rename["steps"][0]["edit"], rename["steps"][1]["query"]
        require(renamed["type"] == "set_field" and reference_query["type"] == "reference", "rename control lacks an identity query")
        reassign = [t for _, t in self.traces.values() if t["obligation"].startswith("reassign:") and len(t["steps"]) == 2 and t["steps"][1].get("query") == reference_query]
        require(len(reassign) == 1, "matching reassignment trace is missing")
        reassigned = reassign[0]["steps"][0]["edit"]
        require(reassigned["type"] == "set_reference" and reassigned["record"] == reference_query["record"] and reassigned["property"] == reference_query["property"] and reassigned["target"] is not None, "reassignment control binding differs")
        require(reassigned["target"]["data_source"] == renamed["record"]["data_source"] and reassigned["target"] != renamed["record"], "control needs distinct customer identities")
        snapshot = next((o["id"] for o in self.contract["obligations"] if o["scenario"] == {"type": "snapshot", "query": reference_query}), None)
        formula_cap = "formula:" + formula["obligation"].removeprefix("edits:")
        require(snapshot and any(o["id"] == formula_cap for o in self.contract["obligations"]), "control obligations are missing")
        return {"formula_query": query, "formula_edit_obligation": formula["obligation"], "formula_capability": formula_cap,
                "reference_query": reference_query, "reference_snapshot": snapshot,
                "reference_rename_obligation": rename["obligation"],
                "original_customer": renamed["record"], "alternate_customer": reassigned["target"], "customer_title": renamed["property"]}

    def copy_trace_closure(self, destination):
        objects = destination / "objects"
        require(objects.is_dir() and not objects.is_symlink(), "restored object store is not a directory")
        for key, raw in self.graph.items():
            path = objects / key
            if path.exists() or path.is_symlink():
                require(object_bytes(destination, key) == raw, "restored trace object conflicts")
            else:
                with path.open("xb") as stream:
                    stream.write(raw)
                    stream.flush()
                    os.fsync(stream.fileno())
            require(object_bytes(destination, key) == raw, "copied trace evidence differs")
        return {"objects": len(self.graph), "bytes": sum(map(len, self.graph.values())), "digests": sorted(self.graph)}


class Recorder:
    def __init__(self, root, secret):
        self.root, self.secret, self.sequence = root, secret, 0
        self.documents, self.assertions, self.unresolved_restores = {}, [], []

    def clean(self, value):
        if isinstance(value, str):
            return value.replace(self.secret, "[REDACTED_RUNTIME_CREDENTIAL]") if self.secret else value
        if isinstance(value, dict):
            return {self.clean(str(k)): self.clean(v) for k, v in value.items()}
        if isinstance(value, (tuple, list)):
            return [self.clean(item) for item in value]
        return value

    def write(self, name, value):
        require(not Path(name).is_absolute() and ".." not in Path(name).parts, "receipt path escaped")
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        raw = encoded(self.clean(value)) + b"\n"
        require(not self.secret or self.secret.encode() not in raw, "credential cannot be retained")
        temporary = path.with_name(path.name + ".partial")
        with temporary.open("wb") as stream:
            stream.write(raw)
            stream.flush()
            os.fsync(stream.fileno())
        temporary.replace(path)
        return {"path": name, "sha256": digest(raw)}

    def receipt(self, kind, value):
        self.sequence += 1
        return self.write(f"receipts/{self.sequence:04d}-{kind}.json", value)

    def expect(self, label, condition, evidence=None):
        self.assertions.append({"assertion": label, "passed": bool(condition), "evidence": evidence})
        self.write("assertions.json", self.assertions)
        require(condition, label)


def private_access(access, owner):
    roles = {None: 0, "owners": 3, "editors": 2, "viewers": 1, "guests": 1, "members": 1}
    require(access.get("personal") is not True and access.get("public") is not True, "destination access is restricted or public")
    require(access.get("maxInheritedRole") in roles and isinstance(access.get("users"), list), "effective access inventory is absent")
    maximum, seen, found = roles[access.get("maxInheritedRole")], set(), False
    for user in access["users"]:
        uid = user.get("id")
        require(isinstance(uid, int) and not isinstance(uid, bool) and uid not in seen and user.get("access") in roles and user.get("parentAccess") in roles, "invalid effective access entry")
        seen.add(uid)
        effective = max(roles[user.get("access")], min(roles[user.get("parentAccess")], maximum))
        require(not effective or user.get("anonymous") is not True, "anonymous destination access")
        if uid == owner:
            found = effective == 3
        else:
            require(effective == 0, "destination grants another principal access")
    require(found, "current principal is not the effective owner")


class Native:
    def __init__(self, base, secret, recorder, original, workspace):
        require(type(workspace) is int and workspace > 0, "workspace must be an explicit positive integer")
        self.workspace = workspace
        parsed = urllib.parse.urlsplit(base)
        require(parsed.hostname and not parsed.username and not parsed.password and not parsed.query and not parsed.fragment, "destination URL contains invalid authority or credential fields")
        local = parsed.hostname in ("127.0.0.1", "::1", "localhost") or parsed.hostname.endswith(".localhost")
        require(parsed.scheme == "https" or parsed.scheme == "http" and local, "HTTPS or loopback HTTP required")
        self.base, self.secret, self.recorder, self.original = base.rstrip("/"), secret, recorder, original
        self.owner = None
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *_args):
                return None
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect)

    @staticmethod
    def path(document, *parts):
        return "/api/docs/" + "/".join(urllib.parse.quote(str(value), safe="") for value in (document, *parts))

    def json(self, method, path, body=None):
        plain = urllib.parse.urlsplit(path).path
        require(path.startswith("/api/") and not urllib.parse.urlsplit(path).netloc, "request escaped the API")
        admitted = method == "GET" and plain in ("/api/profile/user", f"/api/workspaces/{self.workspace}/access")
        admitted |= method == "GET" and any(plain == self.path(doc) or plain.startswith(self.path(doc) + "/") for doc in self.recorder.documents)
        admitted |= method == "POST" and any(plain in (self.path(doc, "apply"), self.path(doc, "force-reload")) for doc in self.recorder.documents)
        require(admitted, "request references an unowned document or workspace")
        raw = None if body is None else encoded(body)
        require(raw is None or len(raw) <= MAX_BYTES, "request exceeded control bound")
        request = urllib.request.Request(self.base + path, data=raw, method=method,
            headers={"Authorization": "Bearer " + self.secret, "Content-Type": "application/json"})
        began = time.monotonic_ns()
        try:
            response = self.opener.open(request, timeout=90)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            data = response.read(MAX_BYTES + 1)
            status = response.status
            try:
                value, parsed = (json.loads(data) if data else None), True
            except (ValueError, UnicodeError):
                value, parsed = data.decode(errors="replace"), False
        receipt = self.recorder.receipt("native-http", {"request": {"method": method, "path": path, "body": body, "body_sha256": digest(raw) if raw else None},
            "response": {"status": status, "body": value if len(data) <= MAX_BYTES else None, "raw_body_sha256": digest(data),
                         "bytes": len(data), "truncated": len(data) > MAX_BYTES, "json": parsed}, "elapsed_ns": time.monotonic_ns() - began})
        require(len(data) <= MAX_BYTES, f"response exceeded control bound; retained hash covers only the observed prefix; see {receipt['path']}")
        require(200 <= status < 300, f"native HTTP {status}; see {receipt['path']}")
        require(parsed, f"native response was not JSON; see {receipt['path']}")
        return value

    def register(self, document, case, run):
        require(isinstance(document, str) and 0 < len(document) <= 128
                and all(c.isascii() and (c.isalnum() or c in "_-") for c in document)
                and document != self.original, "restoration returned an invalid or original document identity")
        previous = self.recorder.documents.get(document)
        require(previous is None or previous["run"] == str(run), "restoration reused another control document")
        if previous is None:
            self.recorder.documents[document] = {"case": case, "run": str(run), "workspace": self.workspace, "validated": False, "closed": False}
            self.recorder.write("documents.json", self.recorder.documents)

    def admit(self, document):
        metadata = self.json("GET", self.path(document))
        require(metadata.get("id") == document and metadata.get("workspace", {}).get("id") == self.workspace, "restored document belongs to another identity or workspace")
        private_access(self.json("GET", self.path(document, "access")), self.owner)
        self.recorder.documents[document]["validated"] = True
        self.recorder.write("documents.json", self.recorder.documents)

    def head(self, document):
        value = self.json("GET", self.path(document, "states"))
        head = (value.get("states") or [None])[0]
        require(isinstance(head, dict) and isinstance(head.get("n"), int) and not isinstance(head["n"], bool) and valid_digest(head.get("h")), "native state head is absent")
        return head

    def observe(self, candidate):
        document = candidate["destination"]["document_id"]
        self.admit(document)
        before = self.head(document)
        access = self.json("GET", self.path(document, "access"))
        private_access(access, self.owner)
        tables = {}
        inventory = self.json("GET", self.path(document, "tables"))
        existing = {item["id"] for item in inventory["tables"]}
        total = 0
        for mapping in candidate["tables"]:
            table = mapping["destination_table"]
            require(table in existing and table not in tables, "mapped table is missing or duplicate")
            columns = self.json("GET", self.path(document, "tables", table, "columns") + "?hidden=true")["columns"]
            rows = self.json("GET", self.path(document, "tables", table, "records") + "?hidden=true")["records"]
            total += len(rows)
            require(total <= MAX_ROWS and len({row["id"] for row in rows}) == len(rows), "native row inventory exceeds bound or repeats an identity")
            require({row["destination_row"] for row in mapping["rows"]} == {row["id"] for row in rows}, "native row inventory differs from its candidate correspondence")
            require(len({column["id"] for column in columns}) == len(columns), "native columns repeat an identity")
            tables[table] = {"columns": {column["id"]: column["fields"] for column in columns}, "rows": {str(row["id"]): row["fields"] for row in rows}}
        after_access = self.json("GET", self.path(document, "access"))
        private_access(after_access, self.owner)
        after = self.head(document)
        require(before == after and access == after_access, "native state or access changed during control observation")
        return {"head": after, "tables": tables}

    def mutate(self, candidate, before, actions):
        document = candidate["destination"]["document_id"]
        self.admit(document)
        require(self.head(document) == before["head"], "native candidate changed before control mutation")
        receipt = self.json("POST", self.path(document, "apply"), actions)
        after = self.observe(candidate)
        require(after["head"]["n"] == before["head"]["n"] + 1 and receipt.get("actionNum") == after["head"]["n"] and receipt.get("actionHash") == after["head"]["h"], "mutation receipt does not bind exactly one native action")
        return after

    def close(self):
        for document, record in list(self.recorder.documents.items()):
            try:
                self.admit(document)
                self.json("POST", self.path(document, "force-reload"))
                record["closed"] = True
            except Exception as error:
                record["close_error"] = str(error)
        self.recorder.write("documents.json", self.recorder.documents)


def cell(candidate, record, prop):
    tables = [table for table in candidate["tables"] if table["source_data_source"] == record["data_source"]]
    require(len(tables) == 1, "source table correspondence is missing or ambiguous")
    table = tables[0]
    rows = [row["destination_row"] for row in table["rows"] if row["source_record"] == record["id"]]
    columns = [p["destination_column"] for p in table["properties"] if p["source_property"] == prop and p["disposition"] == {"type": "native"}]
    require(len(rows) == len(columns) == 1, "native cell correspondence is missing or ambiguous")
    return table["destination_table"], rows[0], columns[0]


def finding_map(result, inputs, candidate):
    require(result.get("capture") == inputs.capture and result.get("contract") == inputs.contract_key and result.get("source_origin") == "native" and result.get("destination") == candidate["destination"], "checker report dependencies differ")
    findings = result["findings"]
    require(len({f["obligation"] for f in findings}) == len(findings) and {f["obligation"] for f in findings} == {o["id"] for o in inputs.contract["obligations"]}, "checker finding inventory differs")
    return {f["obligation"]: f["status"] for f in findings}


def probe_copy_arguments(probe, grant):
    return ["--probe-copy", probe] if grant else []


def admitted_probe(run, finding, trace_key, steps, changed):
    require(trace_key in finding["evidence"], "finding does not bind the original native trace object")
    probes = []
    for key in finding["evidence"]:
        value = object_json(run, key)
        if isinstance(value, dict) and value.get("kind") == "destination_probe_trace":
            probes.append((key, value))
    require(len(probes) == 1, "finding lacks one executed destination probe receipt")
    key, receipt = probes[0]
    require(receipt.get("comparison") == "admitted_native_source_trace" and receipt.get("steps") == steps
            and len(receipt.get("queries", [])) == sum(step["type"] == "query" for step in steps)
            and receipt.get("run_error") is None and receipt.get("restoration_error") is None
            and receipt.get("validation_error") is None, "native probe did not execute and restore the admitted sequence")
    require(bool(receipt.get("counterexample")) == changed, "probe counterexample does not match the finding")
    return key


def structural_reference_evidence(run, finding, inputs, candidate):
    artifacts = [(key, object_json(run, key)) for key in finding["evidence"]]
    artifacts = [(key, value) for key, value in artifacts if isinstance(value, dict)
                 and value.get("kind") == "reference_representation_counterexample"]
    require(len(artifacts) == 1, "structural finding lacks its distinct counterexample artifact")
    key, value = artifacts[0]
    selection = inputs.selection
    query = selection["reference_query"]
    trace = inputs.traces[selection["reference_rename_obligation"]][1]
    mapped = cell(candidate, query["record"], query["property"])
    observed = value.get("destination_cell", {})
    require(value.get("execution") == "no_edit_sequence_executed"
            and value.get("capture") == inputs.capture and value.get("source_origin") == "native"
            and value.get("obligation") == trace["obligation"]
            and value.get("declared_scenario") == {"type": "edit_trace", "steps": trace["steps"]}
            and value.get("candidate") == candidate["destination"]
            and value.get("source_reference") == {"record": query["record"], "property": query["property"], "target": selection["original_customer"]}
            and tuple(observed.get(field) for field in ("table", "row", "column")) == mapped
            and observed.get("column_type") == "Text" and observed.get("is_formula") is False
            and isinstance(observed.get("value"), str)
            and observed.get("required_column_type", "").startswith("Ref:")
            and value.get("state_before") is not None and value["state_before"] == value.get("state_after")
            and bool(value.get("receipts")), "structural reference artifact is incomplete or misbound")
    require(not any(isinstance(item, dict) and item.get("kind") == "destination_probe_trace"
                    for _, item in [(key, object_json(run, key)) for key in finding["evidence"]]),
            "structural disproof must not be described as an executed edit probe")
    return key


class Harness:
    def __init__(self, args, inputs, recorder, native):
        self.args, self.inputs, self.recorder, self.native = args, inputs, recorder, native
        self.hashes = {str(path): digest(read_bytes(path, 256 * 1024 * 1024)) for path in (args.cli, args.checker)}
        self.healthy_tables = None

    def command(self, executable, args, restore=None):
        require(digest(read_bytes(executable, 256 * 1024 * 1024)) == self.hashes[str(executable)], "executable changed before invocation")
        environment = os.environ.copy()
        for name in ("NOTION_TOKEN", "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GOOGLE_API_KEY"):
            environment.pop(name, None)
        began = time.monotonic_ns()
        try:
            try:
                result = subprocess.run([str(executable), *map(str, args)], cwd=ROOT, env=environment, capture_output=True, timeout=self.args.timeout)
            except subprocess.TimeoutExpired as error:
                self.recorder.receipt("cli-timeout", {"argv": [str(executable), *map(str, args)], "executable_sha256": self.hashes[str(executable)],
                    "timeout_seconds": self.args.timeout, "stdout": (error.stdout or b"").decode(errors="replace"), "stderr": (error.stderr or b"").decode(errors="replace")})
                raise
            receipt = self.recorder.receipt("cli", {"argv": [str(executable), *map(str, args)], "executable_sha256": self.hashes[str(executable)],
                "exit_code": result.returncode, "stdout": result.stdout.decode(errors="replace"), "stderr": result.stderr.decode(errors="replace"), "elapsed_ns": time.monotonic_ns() - began})
        finally:
            if restore:
                case, run = restore
                journal = run / "run.sqlite"
                if journal.is_file() and not journal.is_symlink():
                    connection = sqlite3.connect(journal.resolve().as_uri() + "?mode=ro", uri=True)
                    try:
                        row = connection.execute("SELECT value FROM metadata WHERE key='document_id'").fetchone()
                        intent = connection.execute("SELECT value FROM metadata WHERE key='restore_creation_intent'").fetchone()
                    finally:
                        connection.close()
                    if row:
                        self.native.register(json.loads(row[0]), case, run)
                    elif intent and json.loads(intent[0]) is True:
                        self.recorder.unresolved_restores.append({"case": case, "run": str(run), "outcome": "import outcome is ambiguous; no authoritative identity retained; no automatic retry"})
                        self.recorder.write("unresolved-restores.json", self.recorder.unresolved_restores)
        require(digest(read_bytes(executable, 256 * 1024 * 1024)) == self.hashes[str(executable)], "executable changed during invocation")
        require(result.returncode in (0, 2), f"CLI failed; see {receipt['path']}")
        require(len(result.stdout) <= MAX_BYTES and len(result.stderr) <= MAX_BYTES, "command output exceeds control bound")
        return result.returncode, json.loads(result.stdout), receipt

    def restore(self, case, side):
        run = self.recorder.root / case / side
        require(not run.exists(), "restoration run must be fresh")
        _, output, receipt = self.command(self.args.cli, ["restore", "--backup", self.inputs.backup, "--out", run, "--grist-url", self.native.base, "--workspace", self.native.workspace], (case, run))
        key = reference(run, "candidate.ref", "candidate")
        candidate = object_json(run, key)
        document = candidate["destination"]["document_id"]
        require(output["candidate"] == key and output["destination"] == candidate["destination"], "restore command and candidate disagree")
        self.native.register(document, case, run)
        self.native.admit(document)
        require(candidate["destination"]["base_url"].rstrip("/") == self.native.base, "restored candidate points at another native endpoint")
        require(candidate["capture"] == self.inputs.capture and candidate["contract"] == self.inputs.contract_key and candidate["tables"] == self.inputs.candidate["tables"], "restoration changed source dependencies or correspondence")
        require(all(self.native.secret.encode() not in raw for raw in self.inputs.graph.values()), "trace closure contains runtime credential bytes")
        closure = self.inputs.copy_trace_closure(run)
        self.recorder.write(f"{case}/{side}-trace-closure.json", closure)
        self.recorder.expect(f"{case}/{side}: fresh owned restoration admitted", True, receipt)
        return run, candidate

    def evaluate(self, run, candidate, probe, case):
        traces = [item for key, _ in self.inputs.traces.values() for item in ("--source-trace", key)]
        probe_args = probe_copy_arguments(probe, case != "display-text-reference")
        commands = [(self.args.cli, ["check", "--run", run, *traces, *probe_args]),
                    (self.args.checker, ["--store", run, "--capture", run / "capture.ref", "--contract", run / "contract.ref", "--candidate", run / "candidate.ref", *traces, *probe_args])]
        results = []
        for executable, args in commands:
            code, report, receipt = self.command(executable, args)
            actual = expand_finding_dictionary(object_json(run, report["evaluation"]))
            require(actual == report["result"], "checker report differs from its retained CAS result")
            statuses = finding_map(actual, self.inputs, candidate)
            findings = {item["obligation"]: item for item in actual["findings"]}
            probe_receipts = []
            snapshots = [o["id"] for o in self.inputs.contract["obligations"] if o["scenario"]["type"] == "snapshot"]
            if case == "healthy":
                required = [o["id"] for o in self.inputs.contract["obligations"] if o["required"]]
                self.recorder.expect(f"{case}/{executable.name}: every required obligation matched", code == 0 and actual["verdict"] == "checked" and all(statuses[o] == "matched" for o in required), receipt)
                for obligation, (key, trace) in self.inputs.traces.items():
                    probe_receipts.append(admitted_probe(run, findings[obligation], key, trace["steps"], False))
            elif case == "wrong-reference":
                target = self.inputs.selection["reference_snapshot"]
                self.recorder.expect(f"{case}/{executable.name}: exact reference snapshot changed", code == 2 and actual["verdict"] == "partial" and statuses[target] == "changed", receipt)
            elif case == "display-text-reference":
                selection = self.inputs.selection
                target = selection["reference_rename_obligation"]
                self.recorder.expect(f"{case}/{executable.name}: text substitution changes the reference snapshot", statuses[selection["reference_snapshot"]] == "changed", receipt)
                self.recorder.expect(f"{case}/{executable.name}: structural reference loss disproves the declared obligation", code == 2 and actual["verdict"] == "partial" and statuses[target] == "changed", receipt)
                structural = structural_reference_evidence(run, findings[target], self.inputs, candidate)
                self.recorder.expect(f"{case}/{executable.name}: finding explicitly discloses no executed edit sequence", "no edit sequence executed" in findings[target]["detail"], receipt)
                self.recorder.write(f"{case}/{executable.name}-structural-evidence.json", {
                    "artifact": structural, "execution": "no_edit_sequence_executed",
                    "native_source_traces_present": True, "source_edit_trace_consumed_by_structural_finding": False})
            else:
                selection = self.inputs.selection
                self.recorder.expect(f"{case}/{executable.name}: all snapshots still match", all(statuses[o] == "matched" for o in snapshots), receipt)
                self.recorder.expect(f"{case}/{executable.name}: Numeric formula metadata still passes", statuses[selection["formula_capability"]] == "matched", receipt)
                self.recorder.expect(f"{case}/{executable.name}: admitted source edit trace detects incorrect recalculation", code == 2 and actual["verdict"] == "partial" and statuses[selection["formula_edit_obligation"]] == "changed", receipt)
                key, trace = self.inputs.traces[selection["formula_edit_obligation"]]
                probe_receipts.append(admitted_probe(run, findings[selection["formula_edit_obligation"]], key, trace["steps"], True))
            results.append({"executable": str(executable), "receipt": receipt, "evaluation": report["evaluation"], "statuses": statuses, "admitted_probe_receipts": probe_receipts})
        self.recorder.expect(f"{case}: CLI and independent executable statuses agree", results[0]["statuses"] == results[1]["statuses"])
        self.recorder.write(f"{case}/evaluations.json", results)

    def case(self, name):
        run, candidate = self.restore(name, "candidate")
        _, probe_candidate = self.restore(name, "probe")
        before = self.native.observe(candidate)
        probe_before = self.native.observe(probe_candidate)
        self.recorder.expect(f"{name}: restored pair has identical native data/schema", same_value(before["tables"], probe_before["tables"]))
        if name == "healthy":
            self.healthy_tables = copy.deepcopy(before["tables"])
        else:
            self.recorder.expect(f"{name}: restores begin in the healthy native state", self.healthy_tables is not None and same_value(before["tables"], self.healthy_tables))
        initial_rows = {table: value["rows"] for table, value in before["tables"].items()}
        selection = self.inputs.selection
        for current, observed in ((candidate, before), (probe_candidate, probe_before)):
            if name == "wrong-reference":
                query = selection["reference_query"]
                table, row, column = cell(current, query["record"], query["property"])
                customer_table, original, title = cell(current, selection["original_customer"], selection["customer_title"])
                alternate_table, alternate, alternate_title = cell(current, selection["alternate_customer"], selection["customer_title"])
                fields = observed["tables"][table]["rows"][str(row)]
                names = observed["tables"][customer_table]["rows"]
                require(customer_table == alternate_table and title == alternate_title and original != alternate and fields[column] == original, "reference control is not initially bound to its declared source identity")
                require(isinstance(names[str(original)][title], str) and names[str(original)][title] == names[str(alternate)][title], "reference targets do not have identical names")
                require(observed["tables"][table]["columns"][column]["type"] == "Ref:" + customer_table, "reference output is not a native reference")
                precondition = {"id": [row], **{key: [value] for key, value in fields.items()}}
                after = self.native.mutate(current, observed, [["BulkAddOrUpdateRecord", table, precondition, {column: [alternate]}, {"add": False, "update": True, "on_many": "none"}]])
                expected = copy.deepcopy(observed["tables"])
                expected[table]["rows"][str(row)][column] = alternate
                self.recorder.expect(f"{name}/{current['destination']['document_id']}: only the declared identity changed", same_value(after["tables"], expected))
            elif name in ("frozen-formula", "plus-three-formula"):
                query = selection["formula_query"]
                table, row, column = cell(current, query["record"], query["property"])
                value = observed["tables"][table]["rows"][str(row)][column]
                definition = observed["tables"][table]["columns"][column]
                require(isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value), "initial formula output is not finite numeric data")
                require(definition["type"] == "Numeric" and definition["isFormula"] is True and definition["formula"].strip(), "control requires a live Numeric destination formula")
                require(all(same_value(fields[column], value) for fields in observed["tables"][table]["rows"].values()), "constant control would alter another initial row snapshot")
                if name == "frozen-formula":
                    literal = json.dumps(value, allow_nan=False)
                else:
                    trace = self.inputs.traces[selection["formula_edit_obligation"]][1]
                    operand = next(step["edit"] for step in trace["steps"] if step["type"] == "edit")
                    operand_table, operand_row, operand_column = cell(current, operand["record"], operand["property"])
                    require((operand_table, operand_row) == (table, row), "plus-three control operand is not on the formula row")
                    literal = "$" + operand_column + " + 3"
                require(literal != definition["formula"].strip(), "formula is already the initial numeric constant")
                after = self.native.mutate(current, observed, [["ModifyColumn", table, column, {"type": "Numeric", "isFormula": True, "formula": literal}]])
                expected = copy.deepcopy(observed["tables"])
                expected[table]["columns"][column].update(type="Numeric", isFormula=True, formula=literal)
                self.recorder.expect(f"{name}/{current['destination']['document_id']}: only the Numeric formula expression changed", same_value(after["tables"], expected))
                self.recorder.expect(f"{name}/{current['destination']['document_id']}: every native snapshot value is equal", same_value(initial_rows, {tid: data["rows"] for tid, data in after["tables"].items()}))
            elif name == "display-text-reference":
                query = selection["reference_query"]
                table, row, column = cell(current, query["record"], query["property"])
                customer_table, customer_row, title = cell(current, selection["original_customer"], selection["customer_title"])
                display = observed["tables"][customer_table]["rows"][str(customer_row)][title]
                require(isinstance(display, str) and observed["tables"][table]["columns"][column]["type"] == "Ref:" + customer_table, "display-text control needs an actual reference and text title")
                after = self.native.mutate(current, observed, [
                    ["ModifyColumn", table, column, {"type": "Text", "isFormula": False, "formula": ""}],
                    ["UpdateRecord", table, row, {column: display}]])
                expected = copy.deepcopy(observed["tables"])
                expected[table]["columns"][column].update(type="Text", isFormula=False, formula="")
                expected[table]["rows"][str(row)][column] = display
                self.recorder.expect(f"{name}/{current['destination']['document_id']}: only the reference representation changed", same_value(after["tables"], expected))
        admitted = self.native.observe(candidate)
        admitted_probe = self.native.observe(probe_candidate)
        self.recorder.expect(f"{name}: pair remains equal after deliberate mutations", same_value(admitted["tables"], admitted_probe["tables"]))
        self.recorder.write(f"{name}/before-checking.json", {"candidate": admitted, "probe": admitted_probe})
        self.evaluate(run, candidate, probe_candidate["destination"]["document_id"], name)
        final = self.native.observe(candidate)
        final_probe = self.native.observe(probe_candidate)
        self.recorder.expect(f"{name}: checking preserved candidate state and history", same_value(final, admitted))
        self.recorder.expect(f"{name}: checker restored probe data and schema", same_value(final_probe["tables"], admitted_probe["tables"]))
        if name == "display-text-reference":
            self.recorder.expect(f"{name}: structural checking made no probe writes", same_value(final_probe, admitted_probe))
        self.recorder.write(f"{name}/after-checking.json", {"candidate": final, "probe": final_probe})


def self_check():
    with tempfile.TemporaryDirectory(prefix="uncede-source-controls-") as temporary:
        root = Path(temporary)
        source, target = root / "source", root / "target"
        (source / "objects").mkdir(parents=True)
        (target / "objects").mkdir(parents=True)
        raw = b'{"actual":"unchanged source bytes"}'
        key = digest(raw)
        (source / "objects" / key).write_bytes(raw)
        require(object_bytes(source, key) == raw, "self-check CAS integrity")
        dummy = Inputs.__new__(Inputs)
        dummy.graph = {key: raw}
        dummy.copy_trace_closure(target)
        require(object_bytes(target, key) == raw, "self-check closure copy")
        (target / "objects" / key).write_bytes(b"wrong")
        try:
            dummy.copy_trace_closure(target)
        except RuntimeError:
            pass
        else:
            raise RuntimeError("self-check accepted a conflicting object")
        require(same_value({"v": [6, False]}, {"v": [6.0, False]}) and not same_value(1, True), "self-check typed scalar comparison")
        stored_evaluation = {"evaluation_encoding": "finding_dictionary_v1",
                             "findings": [{"obligation": "snapshot", "result": 0}],
                             "finding_results": [{"status": "matched", "detail": "same", "evidence": []}],
                             "verdict": "checked"}
        expanded_evaluation = expand_finding_dictionary(stored_evaluation)
        require(expanded_evaluation == {"findings": [{"obligation": "snapshot", "status": "matched",
                                                       "detail": "same", "evidence": []}],
                                        "verdict": "checked"}, "self-check stored evaluation expansion")
        recorder = Recorder(root, "test-runtime-secret")
        receipt = recorder.receipt("redaction", {"value": "test-runtime-secret"})
        require(b"test-runtime-secret" not in read_bytes(root / receipt["path"]), "self-check credential retention")
        private_access({"users": [{"id": 7, "access": "owners", "parentAccess": None}]}, 7)
        try:
            private_access({"users": [{"id": 7, "access": "owners"}, {"id": 8, "access": "viewers"}]}, 7)
        except RuntimeError:
            pass
        else:
            raise RuntimeError("self-check accepted shared access")
        native = Native("http://127.0.0.1:1", "test-runtime-secret", recorder, "original", 5)
        for method, path in (("GET", "/api/docs/original"), ("POST", "/api/docs/unowned/apply"),
                             ("GET", "/api/workspaces/4/access"), ("POST", "/api/workspaces/4/import")):
            try:
                native.json(method, path)
            except RuntimeError as error:
                require("unowned" in str(error), "self-check original/foreign path guard")
            else:
                raise RuntimeError("self-check accepted an unowned document path")
        native.register("owned-test", "offline", root / "offline")
        try:
            native.json("DELETE", "/api/docs/owned-test")
        except RuntimeError:
            pass
        else:
            raise RuntimeError("self-check accepted document deletion")
        steps = [{"type": "query", "query": {"type": "field", "record": {"data_source": "table", "id": "row"}, "property": "property"}}]
        probe = {"kind": "destination_probe_trace", "comparison": "admitted_native_source_trace", "steps": steps,
                 "queries": [{"actual": 6}], "counterexample": "observed mismatch", "run_error": None,
                 "restoration_error": None, "validation_error": None}
        raw_probe = encoded(probe)
        probe_key = digest(raw_probe)
        (source / "objects" / probe_key).write_bytes(raw_probe)
        require(admitted_probe(source, {"evidence": [key, probe_key]}, key, steps, True) == probe_key, "self-check executed-probe binding")
        try:
            admitted_probe(source, {"evidence": [key, probe_key]}, key, steps, False)
        except RuntimeError:
            pass
        else:
            raise RuntimeError("self-check accepted a mismatched counterexample")
    print(json.dumps({"status": "passed", "scope": "offline CAS integrity, closure conflicts, typed snapshots, redaction, access and owned-path guards, executed-probe evidence binding; no network calls"}))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--source-run", type=Path)
    parser.add_argument("--backup", type=Path)
    parser.add_argument("--source-trace", action="append", default=[], help="source CAS digest or reference path; default discovers source_trace refs")
    parser.add_argument("--workspace", type=int, help="explicitly authorized owner-only disposable workspace ID")
    parser.add_argument("--cli", type=Path, default=ROOT / "target/release/uncede")
    parser.add_argument("--checker", type=Path, default=ROOT / "target/release/exitcheck")
    parser.add_argument("--out", type=Path, help="fresh private evidence directory")
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument("--inspect-inputs", action="store_true", help="local integrity and shape checks only; no credentials or network")
    parser.add_argument("--self-check", action="store_true", help="run focused offline helper checks; no credentials or network")
    args = parser.parse_args()
    os.umask(0o077)
    if args.self_check:
        self_check()
        return 0
    require(args.source_run and args.backup, "provide --source-run and --backup")
    inputs = Inputs(args.source_run, args.backup, args.source_trace)
    if args.inspect_inputs:
        print(json.dumps({"status": "passed", "scope": "local input integrity and sequence binding only; native trace admission remains the checker's responsibility", "bindings": inputs.input_bindings, "controls": inputs.selection}))
        return 0
    require(type(args.workspace) is int and args.workspace > 0, "explicit positive --workspace is required")
    require(args.out is not None and not args.out.exists() and not args.out.is_symlink(), "provide a fresh --out directory")
    output = args.out.resolve()
    require(all(output != source and source not in output.parents and output not in source.parents for source in (inputs.source, inputs.backup)), "output overlaps immutable inputs")
    args.cli, args.checker = args.cli.resolve(), args.checker.resolve()
    require(args.cli.is_file() and args.checker.is_file(), "build the exact CLI and independent checker first")
    base, secret = os.environ.get("GRIST_URL", ""), os.environ.get("GRIST_API_KEY", "")
    require(base and secret, "runtime GRIST_URL and GRIST_API_KEY are required")
    output.mkdir(parents=True, mode=0o700)
    recorder = Recorder(output, secret)
    native = Native(base, secret, recorder, inputs.candidate["destination"]["document_id"], args.workspace)
    harness = Harness(args, inputs, recorder, native)
    recorder.write("inputs.json", inputs.input_bindings)
    recorder.write("run.json", {"source": "retained native Notion observations and actual source edit traces", "destination": "fresh native Grist restorations", "workspace": args.workspace,
        "executables": harness.hashes, "harness_sha256": digest(read_bytes(Path(__file__))), "controls": inputs.selection,
        "limits": ["Scope is the exact retained source observations and executed declared sequences.", "Collectors and vendor-response provenance remain trusted; hashes do not authenticate vendors.", "No Notion or LLM request is made. Removing their child environment variables does not establish network denial.", "Constant and plus-three controls retain native Numeric formulas and equal initial snapshot values.", "Owned document pairs are retained and closed through native force-reload. No unrelated document is addressed.", "No performance, held-out, or ranking claim."]})
    status, error = "passed", None
    try:
        profile = native.json("GET", "/api/profile/user")
        native.owner = profile.get("id")
        require(isinstance(native.owner, int) and not isinstance(native.owner, bool) and native.owner > 0 and profile.get("anonymous") is not True, "native owner is unobserved")
        private_access(native.json("GET", f"/api/workspaces/{args.workspace}/access"), native.owner)
        for case in CASES:
            harness.case(case)
        require(len(recorder.documents) == 2 * len(CASES), "control run did not create distinct owned pairs")
        require(Inputs(inputs.source, inputs.backup, args.source_trace).input_bindings == inputs.input_bindings, "immutable input dependencies changed during controls")
    except Exception as failure:
        status, error = "failed", {"type": type(failure).__name__, "message": str(failure)}
    finally:
        native.close()
    if any(not item["closed"] for item in recorder.documents.values()):
        status = "failed"
    recorder.write("result.json", {"status": status, "error": error, "assertions": len(recorder.assertions), "documents": recorder.documents,
        "scope": "native source traces against fresh native destination controls", "expected_documents": 2 * len(CASES), "unresolved_restores": recorder.unresolved_restores,
        "checking": "original actual source traces; no compiler formula evaluator or proposed expected answers"})
    print(json.dumps({"status": status, "evidence": str(output), "assertions": len(recorder.assertions), "owned_documents": len(recorder.documents)}))
    return 0 if status == "passed" else 1


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as error:
        print(json.dumps({"status": "blocked", "error_type": type(error).__name__, "message": str(error)}), file=sys.stderr)
        raise SystemExit(1)
