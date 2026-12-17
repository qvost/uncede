#!/usr/bin/env python3
"""Measure complete native routes on equal synthetic Notion observations.

One repetition is an excluded profiling diagnostic. Five or more repetitions
alternate the two routes. A reviewed limiter record is required before the
offline summary publishes medians and ranges. No ranking claim is generated.
"""

from __future__ import annotations

import argparse
from collections import Counter
import contextlib
import copy
import cProfile
import hashlib
import http.server
import io
import json
import os
from pathlib import Path
import platform
import pstats
import resource
import shutil
import statistics
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

from perf_validation import validate_report, validate_trial_evidence


ROOT = Path(__file__).resolve().parents[1]
CUSTOMERS = "10000000-0000-4000-8000-000000000001"
TASKS = "10000000-0000-4000-8000-000000000002"
STAMP = "2026-12-06T10:00:00.000Z"
SYSTEMS = ("uncede", "native-mapped-recipe")
RULE = "perf-route-v2:plain-scalars:single-reference:numeric-estimate-times-two:source-pages100:destination-full-table:max-json64mib"
MAX_BODY = 64 * 1024 * 1024


def encoded(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read_json(path):
    return json.loads(Path(path).read_bytes())


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def row_id(source, index):
    return f"{source}0000000-0000-4000-8000-{index + 1:012x}"


def plain_text(content):
    return {"type": "text", "text": {"content": content, "link": None}, "plain_text": content,
            "annotations": {"bold": False, "italic": False, "strikethrough": False,
                            "underline": False, "code": False, "color": "default"}, "href": None}


class Files:
    def __init__(self, root, secret):
        self.root, self.secret = Path(root), secret
        self.lock = threading.RLock()

    def safe(self, value):
        if isinstance(value, str):
            return value.replace(self.secret, "[REDACTED_RUNTIME_CREDENTIAL]") if self.secret else value
        if isinstance(value, dict):
            return {self.safe(str(key)): self.safe(item) for key, item in value.items()}
        if isinstance(value, (list, tuple)):
            return [self.safe(item) for item in value]
        return value

    def put(self, relative, value):
        target = self.root / relative
        check(not Path(relative).is_absolute() and ".." not in Path(relative).parts, "artifact path escapes its run")
        data = encoded(self.safe(value)) + b"\n"
        check(not self.secret or self.secret.encode() not in data, "runtime credential cannot be retained")
        with self.lock:
            target.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
            temporary = target.with_name(target.name + ".partial")
            temporary.write_bytes(data)
            temporary.replace(target)
        return {"path": str(relative), "sha256": sha(data)}


def make_fixture(directory, tasks):
    """Generate raw v0 fixture bodies in complete receipt chains of 100 rows."""
    template = ROOT / "crates/capture/tests/fixtures/customers-tasks"
    original = read_json(template / "capture.json")
    schemas = {}
    for item in original["observations"]:
        if item["request"]["path"].count("/") == 3:
            body = read_json(template / item["response"]["body_path"])
            schemas[body["id"]] = body
    customers = tasks // 5
    rows = {CUSTOMERS: [], TASKS: []}
    for index in range(customers):
        rows[CUSTOMERS].append({"object": "page", "id": row_id("3", index),
            "parent": {"type": "data_source_id", "data_source_id": CUSTOMERS},
            "properties": {"Name": {"id": "title", "type": "title", "title": [plain_text(f"Customer {index // 2}")]},
                           "Notes": {"id": "note", "type": "rich_text", "rich_text": [plain_text(f"Stable code C{index:06d}")]},
                           "Active": {"id": "actv", "type": "checkbox", "checkbox": index % 2 == 0}}})
    for index in range(tasks):
        estimate = (index * 37) % 2001 - 1000
        rows[TASKS].append({"object": "page", "id": row_id("4", index),
            "parent": {"type": "data_source_id", "data_source_id": TASKS},
            "properties": {"Name": {"id": "title", "type": "title", "title": [plain_text(f"Task {index:06d}")]},
                           "Estimate": {"id": "estM", "type": "number", "number": estimate},
                           "Double": {"id": "calc", "type": "formula", "formula": {"type": "number", "number": estimate * 2}},
                           "Customer": {"id": "cust", "type": "relation", "has_more": False,
                                        "relation": [{"id": row_id("3", (index * 7) % customers)}]}}})
    directory.mkdir(parents=True, mode=0o700)
    (directory / "objects").mkdir(mode=0o700)
    observations = []

    def add(identifier, source, body, phase=None, page=None, pages=None):
        raw = encoded(body) + b"\n"
        digest = sha(raw)
        (directory / "objects" / (digest + ".json")).write_bytes(raw)
        request = {"method": "GET" if phase else "POST", "path": f"/v1/data_sources/{source}" + ("" if phase else "/query"),
                   "headers": {"Notion-Version": original["channel"]["api_version"]}, "query": [], "body": None}
        item = {"id": identifier, "synthetic": True, "finished_at": STAMP, "request": request,
                "response": {"status": 200, "headers": {"content-type": "application/json"},
                             "body_path": f"objects/{digest}.json", "body_sha256": digest}}
        if phase is None:
            request["query"] = [["filter_properties", value["id"]] for value in schemas[source]["properties"].values()]
            request["body"] = {"page_size": 100, "archive_status": "active", "result_type": "page"}
            if page:
                request["body"]["start_cursor"] = "[REDACTED]"
            item["pagination"] = {"enumeration": source, "ordinal": page,
                                  "next_observation": f"{source}-rows-{page + 1}" if page + 1 < pages else None}
        observations.append(item)

    for source in (CUSTOMERS, TASKS):
        add(f"{source}-schema-before", source, schemas[source], phase="before")
    for source in (CUSTOMERS, TASKS):
        pages = (len(rows[source]) + 99) // 100
        for page in range(pages):
            add(f"{source}-rows-{page}", source, {"object": "list", "has_more": page + 1 < pages,
                "next_cursor": "[REDACTED]" if page + 1 < pages else None,
                "request_status": {"type": "complete"}, "results": rows[source][page * 100:(page + 1) * 100]},
                page=page, pages=pages)
    for source in (CUSTOMERS, TASKS):
        add(f"{source}-schema-after", source, schemas[source], phase="after")
    manifest = {"format_version": 0, "evidence_kind": "synthetic_api_fixture", "fixture_name": f"perf-{tasks}",
        "channel": {"api_version": original["channel"]["api_version"], "mode": "synthetic", "source_instance": f"synthetic:uncede-perf-{tasks}"},
        "scope": {"data_source_ids": [CUSTOMERS, TASKS]}, "interval": {"start": STAMP, "end": STAMP},
        "limitations": ["Synthetic observations do not establish native source behavior or native Notion API compatibility."],
        "observations": observations}
    data = encoded(manifest) + b"\n"
    (directory / "capture.json").write_bytes(data)
    (directory / "capture.sha256").write_text(sha(data) + "\n")
    return directory / "capture.json"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args):
        return None


class API:
    def __init__(self, base, token):
        parsed = urllib.parse.urlsplit(base)
        check(parsed.hostname and not parsed.username and not parsed.password and not parsed.query and not parsed.fragment,
              "destination URL must not contain credentials, query, or fragment")
        check(parsed.scheme == "https" or parsed.scheme == "http" and parsed.hostname in ("localhost", "127.0.0.1", "::1"),
              "HTTPS or loopback HTTP is required")
        self.base, self.token = base.rstrip("/"), token
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect)

    def raw(self, method, path, data=None):
        check(path.startswith("/api/"), "API path escaped")
        check(data is None or len(data) <= MAX_BODY, "API request body exceeds measurement bound")
        request = urllib.request.Request(self.base + path, method=method, data=data,
            headers={"Authorization": "Bearer " + self.token, "Content-Type": "application/json"})
        try:
            response = self.opener.open(request, timeout=120)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            raw = response.read(MAX_BODY + 1)
            check(len(raw) <= MAX_BODY, "API body exceeds measurement bound")
            return response.status, raw

    def json(self, method, path, body=None):
        status, raw = self.raw(method, path, None if body is None else encoded(body))
        check(200 <= status < 300, f"native HTTP {status}")
        return json.loads(raw) if raw else None


def private(access, owner):
    roles = {None: 0, "owners": 3, "editors": 2, "viewers": 1}
    check(not access.get("personal") and not access.get("public"), "effective access inventory is restricted or public")
    seen, owner_seen = set(), False
    inherited = roles[access.get("maxInheritedRole")]
    for user in access["users"]:
        check(user["id"] not in seen, "duplicate access principal")
        seen.add(user["id"])
        effective = max(roles[user.get("access")], min(roles[user.get("parentAccess")], inherited))
        if user["id"] == owner:
            owner_seen = effective == 3 and not user.get("anonymous")
        else:
            check(not effective, "another principal has access")
    check(owner_seen, "effective owner is unobserved")


class CountProxy:
    """Apply identical process-owned accounting to both routes, outside credentials."""
    def __init__(self, upstream, workspace, files, case):
        self.upstream, self.workspace, self.files, self.case = upstream, workspace, files, case
        self.documents, self.entries = [], []
        self.aliases = {}
        self.lock = threading.RLock()
        owner = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass
            def do_GET(self):
                self.forward()
            def do_POST(self):
                self.forward()
            def forward(self):
                began = time.perf_counter_ns()
                try:
                    path = urllib.parse.urlsplit(self.path).path
                    workspace_prefix = f"/api/workspaces/{workspace}"
                    allowed = self.command == "GET" and path in ("/api/profile/user", workspace_prefix, workspace_prefix + "/access")
                    allowed |= self.command == "POST" and path == workspace_prefix + "/docs"
                    allowed |= any(path == f"/api/docs/{doc}" or path.startswith(f"/api/docs/{doc}/") for doc in owner.documents)
                    allowed |= self.command == "GET" and self.path in owner.aliases
                    check(allowed, "counter proxy rejected an unrelated resource")
                    length = int(self.headers.get("Content-Length", "0"))
                    check(0 <= length <= MAX_BODY, "request exceeded measurement bound")
                    data = self.rfile.read(length) if length else None
                    body = json.loads(data) if data else None
                    status, raw = upstream.raw(self.command, self.path, data)
                    if self.command == "POST" and path == workspace_prefix + "/docs" and 200 <= status < 300:
                        doc = json.loads(raw)
                        check(isinstance(doc, str) and doc not in owner.documents, "invalid new document identity")
                        owner.documents.append(doc)
                        alias = body.get("urlId") if isinstance(body, dict) else None
                        if alias is not None:
                            check(isinstance(alias, str) and 0 < len(alias) <= 128
                                  and all(char.isascii() and (char.isalnum() or char == "-") for char in alias),
                                  "invalid posted document alias")
                            alias_path = f"/api/docs/{alias}"
                            check(alias_path not in owner.aliases, "document alias was reused")
                            owner.aliases[alias_path] = doc
                    if self.command == "GET" and self.path in owner.aliases and 200 <= status < 300:
                        check(json.loads(raw).get("id") == owner.aliases[self.path],
                              "native alias no longer identifies this trial's created document")
                    actions = []
                    if self.command == "POST" and path.endswith("/apply") and isinstance(body, list):
                        actions = [{"action": action[0], "table": action[1],
                                    "rows": len(action[2]) if action[0] == "BulkAddRecord" else 0} for action in body]
                    entry = {"method": self.command, "path": self.path, "status": status,
                             "request_bytes": len(data or b""), "response_bytes": len(raw),
                             "request_sha256": sha(data) if data else None, "response_sha256": sha(raw),
                             "native_elapsed_ns": time.perf_counter_ns() - began, "actions": actions}
                    if len(raw) <= 4096:
                        with contextlib.suppress(ValueError, UnicodeError):
                            entry["response"] = json.loads(raw)
                    with owner.lock:
                        owner.entries.append(entry)
                    self.send_response(status)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(raw)))
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.wfile.write(raw)
                except Exception as error:
                    with owner.lock:
                        owner.entries.append({"method": self.command, "path": self.path,
                                              "status": "transport_error", "error_type": type(error).__name__})
                    self.close_connection = True
                    with contextlib.suppress(OSError):
                        self.connection.shutdown(2)
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.url = f"http://127.0.0.1:{self.server.server_port}"

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)
        check(not self.thread.is_alive(), "measurement proxy did not close")
        self.receipt = self.files.put(f"{self.case}/http.json", self.entries)

    def stats(self, offset=0):
        entries = self.entries[offset:]
        return {"requests": len(entries), "errors": sum(not isinstance(e["status"], int) or not 200 <= e["status"] < 300 for e in entries),
                "request_bytes": sum(e.get("request_bytes", 0) for e in entries),
                "response_bytes": sum(e.get("response_bytes", 0) for e in entries),
                "native_elapsed_ns": sum(e.get("native_elapsed_ns", 0) for e in entries),
                "inserted_rows": sum(a["rows"] for e in entries for a in e.get("actions", [])),
                "actions": dict(Counter(a["action"] for e in entries for a in e.get("actions", [])))}


class ProcessSample:
    def __init__(self, pid):
        self.pid, self.stop = pid, threading.Event()
        self.ticks, self.cpu = {}, Counter()
        self.names, self.peak_rss = {}, 0
        self.thread = None

    def sample(self, first=False):
        pending, seen, rss = ([self.pid] if self.pid else []), set(), 0
        while pending:
            pid = pending.pop()
            if pid in seen:
                continue
            seen.add(pid)
            try:
                base = Path(f"/proc/{pid}")
                fields = (base / "stat").read_text().rsplit(")", 1)[1].split()
                ticks = int(fields[11]) + int(fields[12])
                rss += int(fields[21]) * os.sysconf("SC_PAGE_SIZE")
                self.names[pid] = (base / "comm").read_text().strip()
                if not first:
                    self.cpu[pid] += max(0, ticks - self.ticks.get(pid, 0))
                self.ticks[pid] = ticks
                pending.extend(map(int, (base / f"task/{pid}/children").read_text().split()))
            except (OSError, ValueError, IndexError):
                continue
        self.peak_rss = max(self.peak_rss, rss)

    def __enter__(self):
        self.sample(first=True)
        def monitor():
            while not self.stop.wait(0.1):
                self.sample()
        self.thread = threading.Thread(target=monitor, daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.finish()

    def finish(self):
        if self.stop.is_set():
            return
        self.stop.set()
        self.thread.join(timeout=2)
        self.sample()

    def result(self):
        rate = os.sysconf("SC_CLK_TCK")
        return {"root_pid": self.pid, "cpu_seconds_lower_bound": sum(self.cpu.values()) / rate,
                "peak_summed_rss_bytes": self.peak_rss,
                "processes": [{"pid": pid, "name": self.names.get(pid), "cpu_seconds_lower_bound": ticks / rate}
                              for pid, ticks in self.cpu.most_common()],
                "limits": "100ms /proc samples; shared RSS counted repeatedly; short-lived exit CPU can be missed"}


def ref_digest(directory, kind):
    reference = read_json(directory / f"{kind}.ref")
    digest = reference.get("digest")
    check(reference.get("format_version") == 1 and reference.get("kind") == kind
          and isinstance(digest, str) and len(digest) == 64
          and all(character in "0123456789abcdef" for character in digest), "invalid artifact reference")
    return digest


def object_ref(directory, kind):
    digest = ref_digest(directory, kind)
    raw = (directory / "objects" / digest).read_bytes()
    check(sha(raw) == digest, "object digest differs")
    return digest, json.loads(raw)


def store_json(directory, kind, value):
    raw = encoded(value)
    digest = sha(raw)
    (directory / "objects" / digest).write_bytes(raw)
    (directory / f"{kind}.ref").write_bytes(encoded({"format_version": 1, "kind": kind, "digest": digest}))
    return digest


def raw_tables(fixture):
    """Independent recipe decoder, adapted from inspected benchmarks/support.py."""
    result = {}
    for observation in read_json(fixture)["observations"]:
        raw = (fixture.parent / observation["response"]["body_path"]).read_bytes()
        check(sha(raw) == observation["response"]["body_sha256"], "raw recipe source integrity failed")
        body = json.loads(raw)
        if body.get("object") == "data_source":
            result.setdefault(body["id"], {"rows": {}}).update(name="".join(x["plain_text"] for x in body["title"]), properties=body["properties"])
        for row in body.get("results", []):
            result.setdefault(row["parent"]["data_source_id"], {"rows": {}})["rows"][row["id"]] = row
    return result


def scalar(prop):
    kind, value = prop["type"], prop[prop["type"]]
    if kind in ("title", "rich_text"):
        return "".join(part["plain_text"] for part in value)
    if kind in ("checkbox", "number"):
        return value
    if kind == "relation":
        return [item["id"] for item in value]
    if kind == "formula":
        return value["number"]
    raise ValueError("recipe input exceeds fixed benchmark scope")


def native_recipe(api, workspace, fixture, run, owner):
    tables = raw_tables(fixture)
    private(api.json("GET", f"/api/workspaces/{workspace}/access"), owner)
    document = api.json("POST", f"/api/workspaces/{workspace}/docs", {"name": "Uncede route measurement " + uuid.uuid4().hex})
    private(api.json("GET", f"/api/docs/{document}/access"), owner)
    ids = {source: table["name"] for source, table in tables.items()}
    row_ids = {source: {rid: index + 1 for index, rid in enumerate(sorted(table["rows"], reverse=True))} for source, table in tables.items()}
    mappings, actions = [], []
    for source, table in sorted(tables.items()):
        columns = [{"id": "SourceID", "type": "Text", "isFormula": False}]
        properties = []
        for label, prop in table["properties"].items():
            kind = prop["type"]
            definition = {"id": label, "label": label, "isFormula": False, "type": {"checkbox": "Bool", "number": "Numeric", "formula": "Numeric"}.get(kind, "Text")}
            if kind == "relation":
                definition["type"] = "Ref:" + ids[prop["relation"]["data_source_id"]]
            if kind == "formula":
                check(prop["formula"]["expression"] == 'prop("Estimate") * 2', "recipe formula exceeds reviewed grammar")
                definition.update(isFormula=True, formula="$Estimate * 2")
            columns.append(definition)
            properties.append({"source_property": prop["id"], "destination_column": label, "disposition": {"type": "native"}})
        actions.append(["AddTable", ids[source], columns])
        mappings.append({"source_data_source": source, "destination_table": ids[source], "properties": properties,
                         "rows": [{"source_record": rid, "destination_row": number} for rid, number in sorted(row_ids[source].items())]})
    api.json("POST", f"/api/docs/{document}/apply", actions)
    for source, table in sorted(tables.items()):
        prepared = []
        for rid, row in sorted(table["rows"].items(), reverse=True):
            fields = {"SourceID": rid}
            for label, prop in row["properties"].items():
                if prop["type"] == "formula":
                    continue
                value = scalar(prop)
                if prop["type"] == "relation":
                    target = table["properties"][label]["relation"]["data_source_id"]
                    value = row_ids[target][value[0]] if value else 0
                fields[label] = value
            prepared.append((row_ids[source][rid], fields))
        if prepared:
            values = {column: [fields[column] for _, fields in prepared] for column in prepared[0][1]}
            api.json("POST", f"/api/docs/{document}/apply", [["BulkAddRecord", ids[source], [number for number, _ in prepared], values]])
    capture = ref_digest(run, "capture")
    contract = ref_digest(run, "contract")
    plan = ref_digest(run, "plan")
    candidate = {"format_version": 1, "capture": capture, "contract": contract, "plan": plan,
        "run_id": str(uuid.uuid4()), "destination": {"base_url": api.base + "/", "document_id": document},
        "tables": mappings, "created_ms": time.time_ns() // 1000000}
    store_json(run, "candidate", candidate)
    return document


class Runner:
    def __init__(self, args, files, upstream, owner):
        self.args, self.files, self.upstream, self.owner = args, files, upstream, owner
        metadata = read_json(files.root / "run.json")
        self.executable_hashes = {str(args.cli.resolve()): metadata["cli_sha256"],
                                  str(args.checker.resolve()): metadata["checker_sha256"]}
        self.trial_order = 0

    def command(self, args, relative):
        executable = Path(args[0]).resolve()
        executable_digest = self.executable_hashes[str(executable)]
        check(sha(executable.read_bytes()) == executable_digest, "executable changed since the run was bound")
        environment = os.environ.copy()
        for name in ("NOTION_TOKEN", "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GOOGLE_API_KEY"):
            environment.pop(name, None)
        before = resource.getrusage(resource.RUSAGE_CHILDREN)
        began = time.perf_counter_ns()
        result = subprocess.run(list(map(str, args)), cwd=ROOT, env=environment, capture_output=True, timeout=self.args.timeout)
        elapsed = time.perf_counter_ns() - began
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
        body = {"argv": list(map(str, args)), "exit_code": result.returncode,
                "stdout": result.stdout.decode(errors="replace"), "stderr": result.stderr.decode(errors="replace"),
                "elapsed_ns": elapsed, "child_cpu_seconds": after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime,
                "executable_sha256": executable_digest}
        receipt = self.files.put(relative, body)
        check(sha(executable.read_bytes()) == executable_digest, "executable changed during the command")
        check(result.returncode in (0, 2), f"CLI failed; see {relative}")
        summary = {key: body[key] for key in ("exit_code", "elapsed_ns", "child_cpu_seconds")}
        summary.update(receipt=receipt, stdout_bytes=len(result.stdout), stdout_sha256=sha(result.stdout),
                       stderr_bytes=len(result.stderr), stderr_sha256=sha(result.stderr), executable_sha256=executable_digest)
        return json.loads(result.stdout), summary

    def trial(self, size, fixture, system, repeat, excluded):
        tag = f"{size}/{'profile' if excluded else 'measured'}/{repeat}-{system}"
        directory = self.files.root / tag
        directory.mkdir(parents=True, mode=0o700)
        check(shutil.disk_usage(self.files.root).free >= self.args.min_free_gib * 1024**3, "insufficient free disk for another retained trial")
        run, capture = directory / "run", directory / "capture"
        cli = self.args.cli
        phases = {}
        result = {"tasks": size, "customers": size // 5, "system": system, "repetition": repeat,
                  "profiled_excluded": excluded, "input_sha256": sha(fixture.read_bytes()), "status": "running", "phases": phases,
                  "trial_order": self.trial_order}
        self.trial_order += 1
        self.files.put(tag + "/result.json", result)
        profile = cProfile.Profile() if excluded else None
        document = None
        with CountProxy(self.upstream, self.args.workspace, self.files, tag) as proxy:
            api = API(proxy.url, self.upstream.token)
            with ProcessSample(self.args.server_pid) as sample:
                try:
                    if profile:
                        profile.enable()
                    initial_self = resource.getrusage(resource.RUSAGE_SELF)
                    child_before = resource.getrusage(resource.RUSAGE_CHILDREN)
                    began = time.perf_counter_ns()
                    _, phases["capture_import"] = self.command([cli, "capture", "import", fixture, "--out", capture], tag + "/capture-command.json")
                    assessed, phases["shared_assessment"] = self.command([cli, "assess", "--capture", capture, "--out", run], tag + "/assess-command.json")
                    check(assessed["assessment"]["ready"], "source assessment is blocked")
                    route_began = time.perf_counter_ns()
                    if system == "uncede":
                        evaluation, phases["reconstruct_and_check"] = self.command([cli, "migrate", "--run", run, "--grist-url", proxy.url,
                            "--workspace", self.args.workspace], tag + "/route-command.json")
                        _, candidate = object_ref(run, "candidate")
                        document = candidate["destination"]["document_id"]
                    else:
                        recipe_began = time.perf_counter_ns()
                        document = native_recipe(api, self.args.workspace, fixture, run, self.owner)
                        phases["recipe_reconstruction"] = {"elapsed_ns": time.perf_counter_ns() - recipe_began}
                        evaluation, phases["same_checker"] = self.command([cli, "check", "--run", run], tag + "/route-command.json")
                    elapsed = time.perf_counter_ns() - began
                    route_ns = time.perf_counter_ns() - route_began
                    self_cpu = resource.getrusage(resource.RUSAGE_SELF)
                    child_after = resource.getrusage(resource.RUSAGE_CHILDREN)
                    if profile:
                        profile.disable()
                    sample.finish()
                    result.update(elapsed_ns=elapsed, reconstruction_and_check_ns=route_ns,
                        parent_cpu_seconds=self_cpu.ru_utime + self_cpu.ru_stime - initial_self.ru_utime - initial_self.ru_stime,
                        child_cpu_seconds=child_after.ru_utime + child_after.ru_stime - child_before.ru_utime - child_before.ru_stime,
                        timed_http=proxy.stats(), destination=document)
                    result["embedded_check"] = validate_report(run, evaluation, self.executable_hashes[str(cli.resolve())])
                    findings = evaluation["result"]["findings"]
                    statuses = Counter(finding["status"] for finding in findings)
                    # Every captured read must match, while source-native traces
                    # remain unresolved for this explicitly synthetic input.
                    contract = object_ref(run, "contract")[1]
                    captured = {item["id"] for item in contract["obligations"] if item["required"] and item["evidence"] == "captured_reads"}
                    matching = {item["obligation"] for item in findings if item["status"] == "matched"}
                    missing = captured - matching
                    unmatched = [item for item in findings if item["obligation"] in missing]
                    result["checker"] = {"statuses": dict(statuses), "captured_reads": len(captured), "captured_reads_matched": len(captured & matching),
                                         "verdict": evaluation["result"]["verdict"], "checker_build": evaluation["result"]["checker_build"],
                                         "unmatched_required_reads": [{key: item[key] for key in ("obligation", "status", "detail")}
                                                                      for item in unmatched[:50]]}
                    check(statuses["changed"] == 0, "independent checker found changed behavior")
                    check(captured <= matching, "an actual captured-read obligation did not match; see checker.unmatched_required_reads")
                    check(result["timed_http"]["errors"] == 0, "non-success native response occurred inside timing")
                    check(result["timed_http"]["inserted_rows"] == size + size // 5, "native inserted row work differs from the workload")
                    audit = self.audit(api, run, fixture, size)
                    result["audit"] = self.files.put(tag + "/all-row-audit.json", audit)
                    physical, standalone = self.command([self.args.checker, "--store", run, "--capture", run / "capture.ref",
                        "--candidate", run / "candidate.ref", "--contract", run / "contract.ref"], tag + "/standalone-checker.json")
                    result["standalone_checker"] = standalone
                    result["standalone_check"] = validate_report(run, physical, self.executable_hashes[str(self.args.checker.resolve())])
                    check(result["embedded_check"]["finding_status_sha256"] == result["standalone_check"]["finding_status_sha256"],
                          "embedded and standalone findings differ")
                    result["standalone_checker_exit"] = standalone["exit_code"]
                    result["status"] = "passed"
                except Exception as error:
                    if profile:
                        profile.disable()
                    result.update(status="failed", error_type=type(error).__name__, error=str(error), timed_http=proxy.stats())
                finally:
                    sample.finish()
                    if profile:
                        profile.dump_stats(directory / "python.pstats")
                        stream = io.StringIO()
                        pstats.Stats(profile, stream=stream).strip_dirs().sort_stats("cumulative").print_stats(35)
                        self.files.put(tag + "/python-profile.json", {"scope": "excluded Python controller profile, not Rust or native-engine instruction attribution", "cumulative": stream.getvalue()})
                    for created_document in proxy.documents:
                        try:
                            private(api.json("GET", f"/api/docs/{created_document}/access"), self.owner)
                            api.json("POST", f"/api/docs/{created_document}/force-reload")
                            result["native_close"] = "native force-reload succeeded outside timed region; file retained"
                        except Exception as error:
                            result["native_close"] = type(error).__name__
                            result.update(status="failed", close_error=str(error))
                    result["created_documents"] = list(proxy.documents)
            result["server_process_sample"] = sample.result()
        result["http"] = proxy.receipt
        if (run / "run.sqlite").exists():
            result["journal_bytes"] = sum(p.stat().st_size for p in run.glob("run.sqlite*") if p.is_file())
        result["retained_bytes"] = sum(p.stat().st_size for p in directory.rglob("*") if p.is_file())
        self.files.put(tag + "/result.json", result)
        return result

    def audit(self, api, run, fixture, size):
        candidate = object_ref(run, "candidate")[1]
        sources = raw_tables(fixture)
        snapshots, mappings = {}, {table["source_data_source"]: table for table in candidate["tables"]}
        check(len(mappings) == len(candidate["tables"]) and set(mappings) == set(sources)
              and len({t["destination_table"] for t in mappings.values()}) == len(mappings),
              "audit table correspondence is incomplete or duplicate")
        reads = 0
        for source, table in mappings.items():
            mapped_rows = table["rows"]
            mapped_props = table["properties"]
            check(len(mapped_rows) == len(sources[source]["rows"])
                  and {r["source_record"] for r in mapped_rows} == set(sources[source]["rows"])
                  and len({r["destination_row"] for r in mapped_rows}) == len(mapped_rows)
                  and all(type(r["destination_row"]) is int and r["destination_row"] > 0 for r in mapped_rows),
                  "audit row correspondence is incomplete or duplicate")
            check(len(mapped_props) == len(sources[source]["properties"])
                  and {p["source_property"] for p in mapped_props} == {p["id"] for p in sources[source]["properties"].values()}
                  and len({p["destination_column"] for p in mapped_props}) == len(mapped_props),
                  "audit property correspondence is incomplete or duplicate")
            tid = table["destination_table"]
            rows = api.json("GET", f"/api/docs/{candidate['destination']['document_id']}/tables/{tid}/records?hidden=true")["records"]
            columns = api.json("GET", f"/api/docs/{candidate['destination']['document_id']}/tables/{tid}/columns?hidden=true")["columns"]
            snapshots[source] = {"rows": rows, "columns": columns}
            check(len(rows) == len(sources[source]["rows"])
                  and len({r["id"] for r in rows}) == len(rows)
                  and {r["id"] for r in rows} == {r["destination_row"] for r in table["rows"]}
                  and all(type(r["id"]) is int for r in rows), "audit row count or identities differ")
            check(len({c["id"] for c in columns}) == len(columns), "audit duplicate native columns")
        for source, table in mappings.items():
            actual = {row["id"]: row["fields"] for row in snapshots[source]["rows"]}
            props = {p["source_property"]: p["destination_column"] for p in table["properties"]}
            targets = {source: {r["source_record"]: r["destination_row"] for r in table["rows"]} for source, table in mappings.items()}
            types = {item["id"]: item["fields"] for item in snapshots[source]["columns"]}
            for row in table["rows"]:
                original = sources[source]["rows"][row["source_record"]]
                fields = actual[row["destination_row"]]
                for label, prop in original["properties"].items():
                    expected, column = scalar(prop), props[prop["id"]]
                    if prop["type"] == "relation":
                        target = sources[source]["properties"][label]["relation"]["data_source_id"]
                        expected = targets[target][expected[0]] if expected else 0
                        check(types[column]["type"] == "Ref:" + mappings[target]["destination_table"], "audit reference output type differs")
                    if prop["type"] == "checkbox":
                        check(type(fields[column]) is bool and types[column]["type"] == "Bool", "boolean output type differs")
                    if prop["type"] in {"title", "rich_text"}:
                        check(isinstance(fields[column], str), "text output type differs")
                    if prop["type"] == "relation":
                        check(type(fields[column]) is int, "reference output is not an integer row ID")
                    if prop["type"] in ("number", "formula"):
                        check(isinstance(fields[column], (int, float)) and not isinstance(fields[column], bool), "numeric output is text or another type")
                    if prop["type"] == "formula":
                        check(types[column]["type"] == "Numeric" and types[column]["isFormula"] is True, "formula output is frozen or non-Numeric")
                    check(fields[column] == expected, "all-row audit found a value or reference mismatch")
                    reads += 1
        expected_fields = sum(len(r["properties"]) for table in sources.values() for r in table["rows"].values())
        check(reads == expected_fields and reads > 0, "all-row audit skipped fields")
        return {"customers": size // 5, "tasks": size, "checked_fields": reads, "all_values_references_and_output_types_match": True,
                "native_snapshots": snapshots, "origin": "synthetic source literals compared with actual native destination reads"}


def summarize(directory, review_path=None):
    manifest = read_json(directory / "run.json")
    results = [read_json(path) for path in sorted(directory.glob("*/measured/*/result.json"))]
    review = read_json(review_path) if review_path else {}
    groups = {}
    gaps = []
    for size in manifest["sizes"]:
        profile_paths = list(directory.glob(f"{size}/profile/*/result.json"))
        profile_hashes = {str(path.relative_to(directory)): sha(path.read_bytes()) for path in profile_paths}
        profiles = [read_json(path) for path in profile_paths]
        record = review.get(str(size), {})
        if (len(profiles) != len(SYSTEMS) or {item["system"] for item in profiles} != set(SYSTEMS)
                or any(item["status"] != "passed" for item in profiles)
                or record.get("profiles") != profile_hashes or not record.get("limiter") or record.get("tuned") is not True):
            gaps.append(f"{size}: actual limiter and tuning have not been reviewed against the excluded profile hashes")
        ordered = sorted((item for item in results if item["tasks"] == size), key=lambda item: item.get("trial_order", -1))
        expected_order = [(repeat + 1, system) for repeat in range(manifest["repetitions"]) for system in SYSTEMS]
        if [(item["repetition"], item["system"]) for item in ordered] != expected_order:
            gaps.append(f"{size}: measured execution order differs from the declared alternating repetitions")
        for item in profiles + ordered:
            if item["status"] == "passed":
                try:
                    fixture = directory / f"inputs/{size}/capture.json"
                    check(sha(fixture.read_bytes()) == item["input_sha256"], "performance input differs")
                    validate_trial_evidence(directory, item, manifest, fixture)
                except (OSError, ValueError, KeyError, TypeError, RuntimeError) as error:
                    gaps.append(f"{size}/{item['system']}: incomplete retained evidence: {error}")
            for name, phase in item["phases"].items():
                if "executable_sha256" in phase and phase["executable_sha256"] != manifest["cli_sha256"]:
                    gaps.append(f"{size}/{item['system']}: {name} executable differs from the bound release")
        for system in SYSTEMS:
            rows = [item for item in results if item["tasks"] == size and item["system"] == system]
            if len(rows) < 5 or any(item["status"] != "passed" for item in rows):
                gaps.append(f"{size}/{system}: fewer than five successful alternating measured trials")
            if rows and all(item["status"] == "passed" for item in rows):
                values = [item["elapsed_ns"] / 1e6 for item in rows]
                groups[f"{size}/{system}"] = {"runs": len(values), "median_ms": statistics.median(values),
                                               "range_ms": [min(values), max(values)]}
    if gaps:
        groups = {}
    output = {"verdict": "inconclusive; no performance superiority claim", "gaps": gaps, "reportable_measurements": groups,
              "scope": "automated recipe elapsed route versus Uncede elapsed route on synthetic inputs and one native Grist instance",
              "human_time": "not measured", "held_out": False, "ranking": "not established", "limiter_review": review if not gaps else None}
    Files(directory, None).put("summary.json", output)
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--workspace", type=int, help="explicit dedicated disposable owner-only workspace")
    parser.add_argument("--sizes", default="100,1000,10000", help="comma-separated task counts among 100,1000,10000; customers are tasks/5")
    parser.add_argument("--repetitions", type=int, default=5, help="1 is excluded profiling only; >=5 runs profile plus alternating measured pairs")
    parser.add_argument("--cli", type=Path, default=ROOT / "target/release/uncede")
    parser.add_argument("--checker", type=Path, default=ROOT / "target/release/exitcheck")
    parser.add_argument("--server-pid", type=int, help="optional public stable native server ancestor PID for /proc CPU and RSS sampling")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--timeout", type=int, default=1800, help="per CLI command seconds")
    parser.add_argument("--min-free-gib", type=float, default=1.5)
    parser.add_argument("--summarize", type=Path, help="offline summary of an existing run; performs no destination writes")
    parser.add_argument("--limiter-review", type=Path, help="reviewed per-size profile hashes, actual limiter, and tuned=true")
    args = parser.parse_args()
    os.umask(0o077)
    if args.summarize:
        result = summarize(args.summarize, args.limiter_review)
        print(json.dumps({"summary": str(args.summarize / "summary.json"), "verdict": result["verdict"], "reportable": not result["gaps"]}))
        return 0
    sizes = list(map(int, args.sizes.split(",")))
    check(bool(sizes) and len(set(sizes)) == len(sizes) and all(s in (100, 1000, 10000) for s in sizes), "unsupported or duplicate workload size")
    check(args.repetitions == 1 or args.repetitions >= 5, "use one excluded diagnostic or at least five alternating repetitions")
    check(args.workspace is not None and args.workspace > 0, "select an explicit dedicated disposable workspace")
    args.cli, args.checker = args.cli.resolve(), args.checker.resolve()
    check(args.cli.is_file() and args.checker.is_file(), "build both release executables before running")
    base, token = os.environ.get("GRIST_URL", ""), os.environ.get("GRIST_API_KEY", "")
    check(base and token, "provide runtime GRIST_URL and GRIST_API_KEY")
    output = (args.out or ROOT / ".uncede-work/performance" / (time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()) + "-" + uuid.uuid4().hex[:8])).resolve()
    check(not output.exists(), "output already exists")
    output.mkdir(parents=True, mode=0o700)
    files, upstream = Files(output, token), API(base, token)
    profile = upstream.json("GET", "/api/profile/user")
    check(isinstance(profile.get("id"), int) and not profile.get("anonymous"), "native owner is unobserved")
    private(upstream.json("GET", f"/api/workspaces/{args.workspace}/access"), profile["id"])
    files.put("run.json", {"sizes": sizes, "repetitions": args.repetitions, "systems": SYSTEMS, "workspace": args.workspace,
        "cli": str(args.cli), "checker": str(args.checker),
        "cli_sha256": sha(args.cli.read_bytes()), "checker_sha256": sha(args.checker.read_bytes()),
        "harness_sha256": sha(Path(__file__).read_bytes()), "validator_sha256": sha(Path(validate_report.__code__.co_filename).read_bytes()),
        "baseline_reference_sha256": sha((ROOT / "benchmarks/support.py").read_bytes()),
        "rules": RULE, "rules_sha256": sha(RULE.encode()), "platform": platform.platform(), "python": platform.python_version(),
        "baseline_destination_batching": {"policy": "one BulkAddRecord per populated full table", "max_request_bytes": MAX_BODY,
                                           "max_tasks": 10000, "max_customers": 2000},
        "cores": os.cpu_count(), "load_average": os.getloadavg(), "server_pid": args.server_pid,
        "timer": "perf_counter_ns; complete capture import + shared assessment + reconstruction + same independent CLI checking",
        "cache_policy": "fresh documents and run directories; source files and server OS caches warm/uncontrolled; own documents closed after checks",
        "limitations": ["Synthetic source, native destination hybrid; not native source qualification.",
                        "Automated native mapping recipe, not human migration or repair time.",
                        "Baseline also pays shared assessment, including lowering it does not use.",
                        "The one-shot recipe uses full-table writes. Uncede performs extra durable recovery, conditional reference, and state verification work.",
                        "Counting proxy affects both routes and is included in route time; parent CPU exposes controller saturation.",
                        "No release-build proof beyond the explicitly supplied executable path and retained hash.",
                        "One local machine, no held-out performance evaluation or world ranking."]})
    files.put("harness-source.json", {"source": Path(__file__).read_text(), "validator": Path(validate_report.__code__.co_filename).read_text()})
    runner = Runner(args, files, upstream, profile["id"])
    failures = 0
    for size in sizes:
        fixture = make_fixture(output / f"inputs/{size}", size)
        for system in SYSTEMS:
            result = runner.trial(size, fixture, system, 0, True)
            failures += result["status"] != "passed"
        if failures:
            break
        if args.repetitions >= 5:
            for repeat in range(args.repetitions):
                for system in SYSTEMS:
                    result = runner.trial(size, fixture, system, repeat + 1, False)
                    failures += result["status"] != "passed"
                if failures:
                    break
        if failures:
            break
    summary = summarize(output, args.limiter_review)
    files.put("completion.json", {"status": "failed" if failures else "completed", "failed_trials": failures,
        "comparison": summary["verdict"], "proxies": "all process-owned proxies closed"})
    print(json.dumps({"status": "failed" if failures else "completed", "evidence": str(output), "failed_trials": failures,
                      "comparison": summary["verdict"], "timing_numbers": "retained privately; not printed without reviewed profiling and five alternating trials"}))
    return 1 if failures else 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as error:
        print(json.dumps({"status": "blocked", "error_type": type(error).__name__, "message": str(error)}), file=sys.stderr)
        raise SystemExit(1)
