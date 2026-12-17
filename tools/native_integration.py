#!/usr/bin/env python3
"""Exercise the real Uncede CLI against a disposable native Grist workspace.

The source is an explicitly synthetic retained Notion fixture. Destination reads,
edits, downloads, imports, and injected failures use the actual Grist HTTP API.
Only Python's standard library is required. Runtime credentials are never saved.
"""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid


ROOT = Path(__file__).resolve().parents[1]
CUSTOMERS = "10000000-0000-4000-8000-000000000001"
TASKS = "10000000-0000-4000-8000-000000000002"
C1 = "30000000-0000-4000-8000-000000000001"
C2 = "30000000-0000-4000-8000-000000000002"
TASK = "40000000-0000-4000-8000-000000000001"
MAX_RESPONSE = 64 * 1024 * 1024


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def sqlite_read_only(path: Path):
    return contextlib.closing(sqlite3.connect(path.resolve().as_uri()+"?mode=ro",uri=True))


class Recorder:
    def __init__(self, output: Path, secret: str):
        self.output = output
        self.secret = secret
        self.lock = threading.RLock()
        self.sequence = 0
        self.assertions: list[dict] = []
        self.documents: dict[str, dict] = {}
        (output / "receipts").mkdir(parents=True, mode=0o700)

    def sanitize(self, value):
        if isinstance(value, str):
            return value.replace(self.secret, "[REDACTED]")
        if isinstance(value, list):
            return [self.sanitize(item) for item in value]
        if isinstance(value, dict):
            return {self.sanitize(str(key)): self.sanitize(item) for key, item in value.items()}
        return value

    def write(self, relative: str, value) -> Path:
        path = self.output / relative
        path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        encoded = json.dumps(self.sanitize(value), indent=2, sort_keys=True).encode() + b"\n"
        require(self.secret.encode() not in encoded, "credential appeared in a retained artifact")
        with self.lock:
            temporary = path.with_name(path.name + ".partial")
            with temporary.open("wb") as stream:
                stream.write(encoded)
                stream.flush()
                os.fsync(stream.fileno())
            temporary.replace(path)
        return path

    def receipt(self, kind: str, value) -> str:
        with self.lock:
            self.sequence += 1
            relative = f"receipts/{self.sequence:04d}-{kind}.json"
            self.write(relative, value)
            return relative

    def expect(self, name: str, actual, expected, evidence=None) -> None:
        passed = type(actual) is type(expected) and actual == expected
        with self.lock:
            self.assertions.append({"name": name, "actual": actual, "expected": expected,
                                    "passed": passed, "evidence": evidence})
            self.write("assertions.json", self.assertions)
        require(passed, f"assertion failed: {name}")

    def numeric(self, name: str, actual, expected: int, evidence=None) -> None:
        valid = isinstance(actual, (int, float)) and not isinstance(actual, bool)
        self.expect(name, {"numeric": valid, "value": actual},
                    {"numeric": True, "value": expected}, evidence)

    def own(self, document: str, case: str, workspace: int) -> None:
        require(bool(document) and "/" not in document, "invalid created document identity")
        with self.lock:
            previous = self.documents.get(document)
            require(previous is None or previous["case"] == case, "document ownership collision")
            self.documents[document] = {"case": case, "workspace": workspace}
            self.write("documents.json", self.documents)


class Native:
    def __init__(self, base: str, token: str, workspace: int, recorder: Recorder):
        parsed = urllib.parse.urlsplit(base)
        require(not parsed.username and not parsed.password and not parsed.query and not parsed.fragment,
                "GRIST_URL must not contain credentials, query parameters, or a fragment")
        require(parsed.scheme in ("http", "https") and bool(parsed.netloc), "invalid GRIST_URL")
        if parsed.scheme == "http":
            require(parsed.hostname in ("localhost", "127.0.0.1", "::1") or
                    bool(parsed.hostname and parsed.hostname.endswith(".localhost")),
                    "HTTP is allowed only for a loopback Grist fixture")
        self.base = base.rstrip("/")
        self.token = token
        self.workspace = workspace
        self.recorder = recorder
        # Credentials never follow redirects to a different endpoint.
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *args, **kwargs):
                return None
        self.opener = urllib.request.build_opener(NoRedirect)

    def request(self, method: str, path: str, body=None, *, raw: bytes | None = None,
                content_type: str = "application/json") -> tuple[int, bytes, str]:
        require(path.startswith("/api/"), "native request escaped the API")
        if method != "GET":
            parts = urllib.parse.urlsplit(path).path.split("/")
            if len(parts) >= 4 and parts[2] == "docs":
                require(parts[3] in self.recorder.documents, "refuse to write an unowned document")
            elif parts[:4] == ["", "api", "workspaces", str(self.workspace)]:
                require(parts[4:] in (["docs"], ["import"]), "unadmitted workspace write")
            else:
                raise AssertionError("native write escaped the dedicated workspace")
        data = raw if raw is not None else None if body is None else json.dumps(body).encode()
        request = urllib.request.Request(self.base + path, data=data, method=method,
                                         headers={"Authorization": f"Bearer {self.token}",
                                                  "Content-Type": content_type})
        started = time.monotonic()
        try:
            response = self.opener.open(request, timeout=90)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            payload = response.read(MAX_RESPONSE + 1)
            require(len(payload) <= MAX_RESPONSE, "native response exceeded the receipt bound")
            status = response.status
            headers = {key.lower(): value for key, value in response.headers.items()
                       if key.lower() in ("content-type", "date", "x-request-id")}
        try:
            retained_body = json.loads(payload)
        except (ValueError, UnicodeDecodeError):
            retained_body = payload.decode("utf-8", errors="replace")
        receipt = self.recorder.receipt("native-http", {
            "request": {"method": method, "path": path, "body": body,
                        "raw_request_sha256": digest(data) if data is not None else None},
            "response": {"status": status, "headers": headers, "body": retained_body,
                         "raw_body_sha256": digest(payload), "bytes": len(payload)},
            "duration_ms": round((time.monotonic() - started) * 1000, 3),
        })
        return status, payload, receipt

    def json(self, method: str, path: str, body=None):
        status, payload, receipt = self.request(method, path, body)
        require(200 <= status < 300, f"native Grist returned HTTP {status}; see {receipt}")
        return json.loads(payload), receipt

    def apply(self, document: str, action: list):
        return self.json("POST", f"/api/docs/{document}/apply", [action])

    def records(self, document: str, table: str):
        value, receipt = self.json("GET", f"/api/docs/{document}/tables/{table}/records?hidden=true")
        return {row["id"]: row["fields"] for row in value["records"]}, receipt


class Harness:
    def __init__(self, cli: Path, output: Path, native: Native, recorder: Recorder):
        self.cli, self.output, self.native, self.recorder = cli, output, native, recorder
        self.fixture = ROOT / "crates/capture/tests/fixtures/customers-tasks/capture.json"

    def command(self, arguments: list[str], allowed=(0, 2)):
        environment = os.environ.copy()
        for name in ("NOTION_TOKEN", "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GOOGLE_API_KEY"):
            environment.pop(name, None)
        started = time.monotonic()
        result = subprocess.run([str(self.cli), *map(str, arguments)], cwd=ROOT, env=environment,
                                capture_output=True, text=True, timeout=240, check=False)
        receipt = self.recorder.receipt("cli", {
            "argv": [str(self.cli), *map(str, arguments)], "exit_code": result.returncode,
            "stdout": result.stdout, "stderr": result.stderr,
            "duration_ms": round((time.monotonic() - started) * 1000, 3),
            "credential_handling": "inherited runtime environment, never arguments or retained environment",
        })
        if arguments and arguments[0] in ("migrate", "restore"):
            flag="--run" if arguments[0]=="migrate" else "--out"
            journal=Path(arguments[arguments.index(flag)+1]) / "run.sqlite"
            if journal.is_file():
                with sqlite_read_only(journal) as database:
                    row=database.execute("SELECT value FROM metadata WHERE key='document_id'").fetchone()
                if row:
                    document=json.loads(row[0])
                    case="native-restoration" if arguments[0]=="restore" else journal.parent.parent.name
                    if document not in self.recorder.documents:
                        self.recorder.own(document,case,self.native.workspace)
        require(result.returncode in allowed,
                f"CLI returned {result.returncode}, expected {list(allowed)}; see {receipt}")
        value = json.loads(result.stdout) if result.stdout.strip() else None
        return result.returncode, value, receipt

    def prepare(self, case: str) -> Path:
        directory = self.output / case
        directory.mkdir(mode=0o700)
        capture, run = directory / "capture", directory / "run"
        self.command(["capture", "import", str(self.fixture), "--out", str(capture)], (0,))
        _, assessment, _ = self.command(["assess", "--capture", str(capture), "--out", str(run)], (0,))
        self.recorder.expect(f"{case}: assessment ready", assessment["assessment"]["ready"], True)
        return run

    def migrate(self, run: Path, url: str | None = None, allowed=(2,)):
        return self.command(["migrate", "--run", str(run), "--grist-url", url or self.native.base,
                             "--workspace", str(self.native.workspace)], allowed)

    def candidate(self, run: Path, case: str):
        reference = json.loads((run / "candidate.ref").read_bytes())
        raw = (run / "objects" / reference["digest"]).read_bytes()
        self.recorder.expect(f"{case}: candidate integrity", digest(raw), reference["digest"])
        candidate = json.loads(raw)
        document = candidate["destination"]["document_id"]
        self.recorder.own(document, case, self.native.workspace)
        metadata, receipt = self.native.json("GET", f"/api/docs/{document}")
        self.recorder.expect(f"{case}: dedicated workspace", metadata["workspace"]["id"], self.native.workspace, receipt)
        return candidate

    @staticmethod
    def layout(candidate):
        tables = {item["source_data_source"]: item for item in candidate["tables"]}
        def table(source):
            item = tables[source]
            return {"table": item["destination_table"],
                    "columns": {p["source_property"]: p["destination_column"] for p in item["properties"]},
                    "rows": {r["source_record"]: r["destination_row"] for r in item["rows"]}}
        return table(CUSTOMERS), table(TASKS)

    def observations(self, document: str, customers: dict, tasks: dict):
        crows, creceipt = self.native.records(document, customers["table"])
        trows, treceipt = self.native.records(document, tasks["table"])
        columns, schema_receipt = self.native.json("GET", f"/api/docs/{document}/tables/{tasks['table']}/columns?hidden=true")
        return {"customers": crows, "tasks": trows, "columns": columns}, [creceipt, treceipt, schema_receipt]

    def formula(self, document: str, tasks: dict, value: int, label: str):
        row = tasks["rows"][TASK]
        self.native.apply(document, ["UpdateRecord", tasks["table"], row, {tasks["columns"]["estM"]: value}])
        rows, receipt = self.native.records(document, tasks["table"])
        self.recorder.numeric(label, rows[row][tasks["columns"]["calc"]], value * 2, receipt)

    def primary_and_restore(self):
        case = "native-roundtrip"
        run = self.prepare(case)
        code, result, receipt = self.migrate(run)
        self.recorder.expect("synthetic source remains partial", code, 2, receipt)
        self.recorder.expect("checker reports partial", result["result"]["verdict"], "partial", receipt)
        candidate = self.candidate(run, case)
        document = candidate["destination"]["document_id"]
        customers, tasks = self.layout(candidate)
        c1, c2, task = customers["rows"][C1], customers["rows"][C2], tasks["rows"][TASK]
        name, reference = customers["columns"]["title"], tasks["columns"]["cust"]
        initial, evidence = self.observations(document, customers, tasks)
        self.recorder.expect("duplicate names retain two identities", [initial["customers"][c1][name], initial["customers"][c2][name]], ["Acme", "Acme"], evidence)
        self.recorder.expect("task references the second Acme", initial["tasks"][task][reference], c2, evidence)
        self.recorder.numeric("initial formula result", initial["tasks"][task][tasks["columns"]["calc"]], 6, evidence)
        definition = next(c["fields"] for c in initial["columns"]["columns"] if c["id"] == tasks["columns"]["calc"])
        self.recorder.expect("formula output type is Numeric", definition["type"], "Numeric", evidence)
        self.recorder.expect("formula is live", definition["isFormula"], True, evidence)
        self.native.apply(document, ["UpdateRecord", customers["table"], c2, {name: "Renamed native customer"}])
        rows, receipt = self.native.records(document, tasks["table"])
        self.recorder.expect("rename keeps target identity", rows[task][reference], c2, receipt)
        self.native.apply(document, ["UpdateRecord", tasks["table"], task, {reference: c1}])
        rows, receipt = self.native.records(document, tasks["table"])
        self.recorder.expect("native reassignment changes identity", rows[task][reference], c1, receipt)
        for value in (7, -(2**31), -1, 0, 2**31 - 1):
            self.formula(document, tasks, value, f"native estimate {value} doubles exactly")
        # Return to the captured state before backing up. These edits are native
        # destination probes and are never supplied as source-native evidence.
        self.formula(document, tasks, 3, "native formula returns to captured value")
        self.native.apply(document, ["UpdateRecord", customers["table"], c2, {name: "Acme"}])
        self.native.apply(document, ["UpdateRecord", tasks["table"], task, {reference: c2}])
        before, evidence = self.observations(document, customers, tasks)
        self.recorder.expect("native probe restored captured values", before, initial, evidence)
        bundle = run.parent / "portable-backup"
        self.command(["backup", "--run", str(run), "--out", str(bundle)], (0,))
        native_file = bundle / "document.grist"
        require(native_file.read_bytes().startswith(b"SQLite format 3\0"), "backup is not native SQLite")
        with sqlite_read_only(native_file) as database:
            self.recorder.expect("native backup SQLite integrity", database.execute("PRAGMA quick_check").fetchone()[0], "ok")
        copied = run.parent / "copied-portable-backup"
        shutil.copytree(bundle, copied)
        files = {str(path.relative_to(copied)): digest(path.read_bytes()) for path in copied.rglob("*") if path.is_file()}
        self.recorder.expect("portable backup excludes recovery journal", any("run.sqlite" in name or "run.lock" in name for name in files), False)
        self.recorder.write("portable-files.json", files)
        # The restore subprocess receives only the copied portable directory.
        # Original input paths disappear, and no original journal is copied.
        run.rename(run.with_name("original-run-unavailable"))
        (run.parent / "capture").rename(run.parent / "original-capture-unavailable")
        bundle.rename(bundle.with_name("original-backup-unavailable"))
        restored = run.parent / "fresh-restoration"
        self.recorder.expect("restore has no preexisting journal", (restored / "run.sqlite").exists(), False)
        self.command(["restore", "--backup", str(copied), "--out", str(restored),
                      "--grist-url", self.native.base, "--workspace", str(self.native.workspace)], (0,))
        restored_candidate = self.candidate(restored, "native-restoration")
        restored_document = restored_candidate["destination"]["document_id"]
        self.recorder.expect("restore creates a distinct native document", restored_document != document, True)
        self.recorder.expect("restore creates a distinct journal identity", restored_candidate["run_id"] != candidate["run_id"], True)
        actual, evidence = self.observations(restored_document, customers, tasks)
        self.recorder.expect("clean native restore preserves rows and schema", actual, before, evidence)
        self.formula(restored_document, tasks, 11, "fresh restored engine recalculates 11 to 22")

    def recovery(self, owner_edit: bool = False):
        case = "native-lost-response-owner-edit" if owner_edit else "native-lost-response"
        run = self.prepare(case)
        with FaultProxy(self.native, self.recorder, case, "lost-row-response") as proxy:
            self.migrate(run, proxy.url, (1,))
            require(proxy.injected, "native write never reached the response-loss trigger")
            document = proxy.document
            require(document is not None, "created native identity was not observed")
            tables = self.plan_layout(run)
            customers = tables[CUSTOMERS]
            if owner_edit:
                row, column = customers["rows"][C1], customers["columns"]["title"]
                self.native.apply(document, ["UpdateRecord", customers["table"], row, {column: "Preserve this owner edit"}])
                self.migrate(run, proxy.url, (1,))
                rows, receipt = self.native.records(document, customers["table"])
                self.recorder.expect("owner edit after lost response survives restart", rows[row][column], "Preserve this owner edit", receipt)
            else:
                self.migrate(run, proxy.url)
                first = self.candidate(run, case)
                self.migrate(run, proxy.url)
                repeated = self.candidate(run, case)
                self.recorder.expect("restart keeps the same candidate", first, repeated)
                rows, receipt = self.native.records(document, customers["table"])
                self.recorder.expect("lost successful response creates no duplicate rows", sorted(rows), sorted(customers["rows"].values()), receipt)
            self.recorder.expect(f"{case}: one native row insertion", proxy.row_writes, 1)
            self.recorder.expect(f"{case}: one created document", proxy.creations, 1)

    def plan_layout(self, run: Path):
        reference = json.loads((run / "plan.ref").read_bytes())
        plan = json.loads((run / "objects" / reference["digest"]).read_bytes())
        return {item["mapping"]["source_data_source"]: {
            "table": item["mapping"]["destination_table"],
            "columns": {p["source_property"]: p["destination_column"] for p in item["mapping"]["properties"]},
            "rows": {r["source_record"]: r["destination_row"] for r in item["mapping"]["rows"]},
        } for item in plan["tables"]}

    def concurrent_reference(self):
        case = "native-reference-race"
        run = self.prepare(case)
        layout = self.plan_layout(run)
        with FaultProxy(self.native, self.recorder, case, "reference-race", layout) as proxy:
            self.migrate(run, proxy.url, (1,))
            require(proxy.injected and proxy.document is not None, "conditional native race was not injected")
            self.migrate(run, proxy.url, (1,))
            tasks, customers = layout[TASKS], layout[CUSTOMERS]
            rows, receipt = self.native.records(proxy.document, tasks["table"])
            self.recorder.expect("racing reference edit survives conditional migration write", rows[tasks["rows"][TASK]][tasks["columns"]["cust"]], customers["rows"][C1], receipt)
            self.recorder.expect("stale restart sends no second conditional write", proxy.reference_writes, 1)

    def workspace_documents(self):
        value, receipt = self.native.json("GET", f"/api/workspaces/{self.native.workspace}")
        require(value.get("id") == self.native.workspace and isinstance(value.get("docs"), list),
                "workspace inventory is unobserved")
        documents = [document["id"] for document in value["docs"]]
        require(len(documents) == len(set(documents)), "workspace inventory has duplicate IDs")
        return set(documents), receipt

    def creation_state(self, document: str):
        metadata, metadata_receipt = self.native.json("GET", f"/api/docs/{document}")
        tables, tables_receipt = self.native.json("GET", f"/api/docs/{document}/tables")
        observed, receipts = {}, [metadata_receipt, tables_receipt]
        for table in tables["tables"]:
            table_id = urllib.parse.quote(table["id"], safe="")
            columns, column_receipt = self.native.json("GET", f"/api/docs/{document}/tables/{table_id}/columns?hidden=true")
            rows, row_receipt = self.native.json("GET", f"/api/docs/{document}/tables/{table_id}/records?hidden=true")
            observed[table["id"]] = {"columns": columns, "records": rows}
            receipts.extend([column_receipt, row_receipt])
        states, state_receipt = self.native.json("GET", f"/api/docs/{document}/states")
        receipts.append(state_receipt)
        return {"primary_id": metadata["id"], "active_alias": metadata.get("urlId"),
                "marker": metadata.get("options", {}).get("externalId"),
                "workspace": metadata["workspace"]["id"], "tables": observed,
                "states": states}, receipts

    def creation_recovery(self, variant: str = "positive"):
        case = f"native-create-{variant}"
        run = self.prepare(case)
        before_inventory, before_receipt = self.workspace_documents()
        mode = "lost-create-and-lookup-response" if variant == "lookup-unavailable" else "lost-create-response"
        with FaultProxy(self.native, self.recorder, case, mode, run=run) as proxy:
            self.migrate(run, proxy.url, (1,))
            require(proxy.injected and proxy.document and proxy.alias,
                    "successful native create response was not discarded")
            document = proxy.document
            self.recorder.expect(f"{case}: first attempt has no candidate", (run / "candidate.ref").exists(), False)
            pristine = None
            pristine_evidence = []
            if variant == "owner-history":
                pristine, pristine_evidence = self.creation_state(document)
                self.native.apply(document, ["AddTable", "OwnerWitness", [
                    {"id": "Name", "type": "Text", "isFormula": False}]])
                self.native.apply(document, ["RemoveTable", "OwnerWitness"])
            elif variant == "owner-edit":
                self.native.apply(document, ["AddTable", "OwnerWitness", [
                    {"id": "Name", "type": "Text", "isFormula": False}]])
                self.native.apply(document, ["AddRecord", "OwnerWitness", 1,
                    {"Name": "Preserve this owner edit"}])
            elif variant == "marker-change":
                self.native.json("PATCH", f"/api/docs/{document}",
                                 {"options": {"externalId": "uncede-native-owner-marker-change"}})
            elif variant == "alias-change":
                self.native.json("PATCH", f"/api/docs/{document}",
                                 {"urlId": "uncede-owner-" + uuid.uuid4().hex})
            else:
                require(variant in ("positive", "lookup-unavailable"), "unknown creation control")
            before_state, state_evidence = self.creation_state(document)
            if pristine is not None:
                self.recorder.expect(f"{case}: owner restored pristine table data and schema",
                                     before_state["tables"], pristine["tables"],
                                     pristine_evidence + state_evidence)
                self.recorder.expect(f"{case}: native history still differs",
                                     before_state["states"] != pristine["states"], True,
                                     pristine_evidence + state_evidence)
            if variant == "positive":
                self.migrate(run, proxy.url)
                first = self.candidate(run, case)
                self.recorder.expect(f"{case}: recovered original primary identity",
                                     first["destination"]["document_id"], document)
                customers, tasks = self.layout(first)
                observed, receipts = self.observations(document, customers, tasks)
                self.recorder.expect(f"{case}: exact customer row inventory", sorted(observed["customers"]),
                                     sorted(customers["rows"].values()), receipts)
                self.recorder.expect(f"{case}: exact task row inventory", sorted(observed["tasks"]),
                                     sorted(tasks["rows"].values()), receipts)
                self.recorder.expect(f"{case}: reference retains second equal-name customer",
                                     observed["tasks"][tasks["rows"][TASK]][tasks["columns"]["cust"]],
                                     customers["rows"][C2], receipts)
                # A completed migration must not create or replay effects again.
                apply_writes = proxy.apply_writes
                self.migrate(run, proxy.url)
                self.recorder.expect(f"{case}: completed restart retains candidate",
                                     self.candidate(run, case), first)
                self.recorder.expect(f"{case}: completed restart sends no apply", proxy.apply_writes, apply_writes)
                self.recorder.expect(f"{case}: native alias lookup succeeded", proxy.lookup_successes > 0, True)
                self.formula(document, tasks, 7, f"{case}: recovered live formula produces14")
                self.formula(document, tasks, 3, f"{case}: probe restores captured input")
            else:
                for _ in range(2):
                    self.migrate(run, proxy.url, (1,))
                after_state, after_evidence = self.creation_state(document)
                self.recorder.expect(f"{case}: unresolved restart preserves native state and history",
                                     after_state, before_state, state_evidence + after_evidence)
                self.recorder.expect(f"{case}: unresolved restart has no candidate", (run / "candidate.ref").exists(), False)
                self.recorder.expect(f"{case}: unresolved restart sends no apply", proxy.apply_writes, 0)
                if variant == "lookup-unavailable":
                    self.recorder.expect(f"{case}: actual successful lookup responses were discarded",
                                         proxy.lookup_drops > 0, True)
                    self.recorder.expect(f"{case}: every successful alias response was discarded",
                                         proxy.lookup_drops, proxy.lookup_successes)
            after_inventory, after_receipt = self.workspace_documents()
            self.recorder.expect(f"{case}: independent inventory has only original created document",
                                 sorted(after_inventory - before_inventory), [document],
                                 [before_receipt, after_receipt])
            self.recorder.expect(f"{case}: prior native documents remain", before_inventory <= after_inventory, True)
            self.recorder.expect(f"{case}: exactly one create attempt", proxy.create_attempts, 1)
            self.recorder.expect(f"{case}: exactly one successful native creation", proxy.creations, 1)


class FaultProxy:
    """A process-owned loopback fault injector forwarding the actual native API."""
    def __init__(self, native: Native, recorder: Recorder, case: str, mode: str, layout=None,
                 run: Path | None = None):
        self.native, self.recorder, self.case, self.mode, self.layout = native, recorder, case, mode, layout
        self.injected = False
        self.document: str | None = None
        self.alias: str | None = None
        self.run = run
        self.row_writes = self.reference_writes = self.creations = 0
        self.create_attempts = self.apply_writes = self.lookup_successes = self.lookup_drops = 0
        self.lock = threading.RLock()
        owner = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *_args):
                pass
            def do_GET(self):
                self.forward()
            def do_POST(self):
                self.forward()
            def forward(self):
                try:
                    length = int(self.headers.get("Content-Length", "0"))
                    require(0 <= length <= MAX_RESPONSE, "proxy request exceeds bounds")
                    raw = self.rfile.read(length) if length else None
                    body = json.loads(raw) if raw else None
                    create_path = f"/api/workspaces/{native.workspace}/docs"
                    is_create = self.command == "POST" and self.path == create_path
                    allowed = is_create or (self.command == "GET" and self.path in (
                        "/api/profile/user", f"/api/workspaces/{native.workspace}",
                        f"/api/workspaces/{native.workspace}/access"))
                    document_path=urllib.parse.urlsplit(self.path).path
                    prefix=f"/api/docs/{owner.document}"
                    allowed = allowed or bool(owner.document and (document_path==prefix or document_path.startswith(prefix+"/")))
                    is_alias = bool(owner.alias and self.command == "GET" and self.path == f"/api/docs/{owner.alias}")
                    allowed = allowed or is_alias
                    require(allowed, "fault proxy rejected a path outside its fixture")
                    if is_create:
                        with owner.lock:
                            owner.create_attempts += 1
                            alias = body.get("urlId") if isinstance(body, dict) else None
                            if alias is not None:
                                require(isinstance(alias, str) and 0 < len(alias) <= 128
                                        and all(char.isalnum() or char == "-" for char in alias),
                                        "posted native alias is not a bounded identity")
                                require(owner.alias in (None, alias), "create attempt changed its alias")
                                owner.alias = alias
                            if owner.mode.startswith("lost-create"):
                                owner.creation_intent(body, "before-native-create")
                    if is_alias and owner.run is not None:
                        owner.creation_intent(None, "before-native-alias-lookup")
                    actions = body if self.path.endswith("/apply") and isinstance(body, list) else []
                    is_rows = any(action[0] == "BulkAddRecord" and action[1] == "Customers" for action in actions)
                    is_references = any(action[0] == "BulkAddOrUpdateRecord" for action in actions)
                    with owner.lock:
                        if actions:
                            owner.apply_writes += 1
                        if is_rows:
                            owner.row_writes += 1
                        if is_references:
                            owner.reference_writes += 1
                        if is_references and owner.mode == "reference-race" and not owner.injected:
                            require(owner.document is not None and owner.layout is not None, "race has no owned document")
                            tasks, customers = owner.layout[TASKS], owner.layout[CUSTOMERS]
                            native.apply(owner.document, ["UpdateRecord", tasks["table"], tasks["rows"][TASK],
                                {tasks["columns"]["cust"]: customers["rows"][C1]}])
                            owner.injected = True
                            recorder.receipt("fault", {"case": owner.case, "kind": "native-owner-edit-before-conditional-write", "document": owner.document})
                    status, payload, receipt = native.request(self.command, self.path, body)
                    if is_create and 200 <= status < 300:
                        document = json.loads(payload)
                        require(isinstance(document, str), "native creation did not return a document identity")
                        recorder.own(document, owner.case, native.workspace)
                        owner.document = document
                        owner.creations += 1
                    with owner.lock:
                        successful = 200 <= status < 300
                        if is_alias and successful:
                            owner.lookup_successes += 1
                        drop_rows = is_rows and owner.mode == "lost-row-response" and not owner.injected and successful
                        drop_create = is_create and owner.mode.startswith("lost-create") and not owner.injected and successful
                        drop_alias = is_alias and owner.mode == "lost-create-and-lookup-response" and successful
                        drop = drop_rows or drop_create or drop_alias
                        if drop:
                            owner.injected = True
                            if drop_alias:
                                owner.lookup_drops += 1
                            recorder.receipt("fault", {"case": owner.case,
                                "kind": "discard-native-alias-success-response" if drop_alias else
                                        "discard-native-create-success-response" if drop_create else
                                        "discard-native-success-response",
                                "document": owner.document, "alias": owner.alias,
                                "native_success_receipt": receipt})
                    if drop:
                        self.close_connection = True
                        with contextlib.suppress(OSError):
                            self.connection.shutdown(socket.SHUT_RDWR)
                        self.connection.close()
                        return
                    self.send_response(status)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(payload)))
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.wfile.write(payload)
                    self.close_connection = True
                except Exception as error:
                    recorder.receipt("proxy-error", {"case": owner.case, "type": type(error).__name__, "message": str(error)})
                    self.close_connection = True
                    with contextlib.suppress(OSError):
                        self.connection.shutdown(socket.SHUT_RDWR)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, name=f"uncede-{case}", daemon=True)
        self.url = f"http://127.0.0.1:{self.server.server_port}"

    def creation_intent(self, body, phase: str):
        require(self.run is not None, "creation fault requires its exact journal")
        journal = self.run / "run.sqlite"
        require(journal.is_file(), "create reached native server before a journal existed")
        with sqlite_read_only(journal) as database:
            metadata = {key: json.loads(value) for key, value in database.execute(
                "SELECT key,value FROM metadata") if key.startswith("document_creation_") or key == "document_id"}
        self.recorder.receipt("creation-journal", {"case": self.case, "phase": phase,
            "journal": str(journal), "metadata": metadata})
        require(metadata.get("document_creation_intent") is True, "native request preceded durable create intent")
        claim = metadata.get("document_creation_claim_v1")
        require(isinstance(claim, dict) and claim.get("alias") == self.alias,
                "native request has no matching durable creation claim")
        if body is not None:
            require(body.get("options", {}).get("externalId") == claim.get("external_marker"),
                    "native create marker differs from the durable claim")
            require("document_id" not in metadata and "document_creation_admission_v1" not in metadata,
                    "native create repeated after document admission")

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)
        require(not self.thread.is_alive(), "fault proxy did not stop")
        self.recorder.receipt("proxy-closed", {"case": self.case, "url": self.url, "thread_stopped": True})


def arguments():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--workspace", required=True, type=int,
                        help="dedicated disposable, owner-only workspace ID; never a production workspace")
    parser.add_argument("--cli", type=Path, default=ROOT / "target/debug/uncede")
    parser.add_argument("--out", type=Path,
                        help="new empty evidence directory, default .uncede-work/native-proof/<unique run>")
    parser.add_argument("--case", choices=("all", "roundtrip", "recovery", "owner-edit", "reference-race",
        "creation-recovery", "creation-unresolved", "creation-owner-edit", "creation-owner-history",
        "creation-marker-change", "creation-alias-change"), default="all")
    return parser.parse_args()


def main() -> int:
    args = arguments()
    os.umask(0o077)
    require(args.workspace > 0, "workspace must be positive")
    base = os.environ.get("GRIST_URL", "")
    token = os.environ.get("GRIST_API_KEY", "")
    require(bool(base and token), "GRIST_URL and GRIST_API_KEY must be supplied at runtime")
    require(args.cli.is_file(), "build the actual Uncede CLI before this integration run")
    output = args.out or ROOT / ".uncede-work/native-proof" / (time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()) + "-" + uuid.uuid4().hex[:8])
    require(not output.exists(), "evidence output already exists; choose a new directory")
    output.mkdir(parents=True, mode=0o700)
    recorder = Recorder(output, token)
    native = Native(base, token, args.workspace, recorder)
    harness = Harness(args.cli.resolve(), output.resolve(), native, recorder)
    recorder.write("harness-source.json",{"source":Path(__file__).read_text(),"sha256":digest(Path(__file__).read_bytes())})
    recorder.write("run.json", {"source": "synthetic API-shaped retained Notion fixture", "destination": "actual native Grist HTTP API",
        "workspace": args.workspace, "grist_url": native.base, "cli_sha256": digest(args.cli.read_bytes()),
        "harness_sha256": digest(Path(__file__).read_bytes()), "case": args.case,
        "limits": ["No native Notion evidence or source edit trace is created.",
                   "This script is not a comparative benchmark and establishes no leadership claim.",
                   "Source and LLM environment variables are removed from child CLI processes; network denial is not claimed.",
                   "Fixture documents are retained for independent inspection; no existing document is modified."]})
    try:
        if args.case in ("all", "roundtrip"):
            harness.primary_and_restore()
        if args.case in ("all", "recovery"):
            harness.recovery()
        if args.case in ("all", "owner-edit"):
            harness.recovery(owner_edit=True)
        if args.case in ("all", "reference-race"):
            harness.concurrent_reference()
        for selected, variant in (("creation-recovery", "positive"), ("creation-unresolved", "lookup-unavailable"),
                                  ("creation-owner-edit", "owner-edit"), ("creation-owner-history", "owner-history"),
                                  ("creation-marker-change", "marker-change"),
                                  ("creation-alias-change", "alias-change")):
            if args.case in ("all", selected):
                harness.creation_recovery(variant)
        recorder.write("result.json", {"status": "passed", "assertions": len(recorder.assertions),
            "documents": recorder.documents, "scope": "synthetic source, native destination hybrid integration",
            "proxies": "all process-owned fault proxies closed"})
        print(json.dumps({"status": "passed", "evidence": str(output), "assertions": len(recorder.assertions), "documents": len(recorder.documents)}))
        return 0
    except Exception as error:
        recorder.write("result.json", {"status": "failed", "type": type(error).__name__, "message": str(error),
            "assertions": len(recorder.assertions), "documents": recorder.documents})
        print(json.dumps({"status": "failed", "evidence": str(output), "type": type(error).__name__}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
