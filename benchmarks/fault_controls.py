"""Bounded after-commit response suppression for fresh R01, R02 and R03."""

from __future__ import annotations

import contextlib
import http.server
import json
import re
import socket
import sqlite3
import threading
import urllib.parse

from support import MAX_BODY, encoded, sha


def journal_snapshot(directory):
    path = directory / "run.sqlite"
    if not path.is_file():
        return {"exists": False}
    with contextlib.closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)) as database:
        database.execute("PRAGMA query_only=ON")
        tables = [row[0] for row in database.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
        result = {}
        for table in tables:
            if table not in {"metadata", "effects"}:
                continue
            cursor = database.execute('SELECT * FROM "' + table + '"')
            columns = [item[0] for item in cursor.description]
            rows = cursor.fetchmany(4097)
            if len(rows) > 4096:
                raise ValueError("recovery journal exceeds bounded fixture inventory")
            result[table] = [dict(zip(columns, row)) for row in rows]
    snapshot = {"exists": True, "tables": result}
    request_digest = journal_metadata(snapshot).get("document_creation_request_v1")
    if request_digest is not None:
        artifact = {"digest": request_digest}
        try:
            if not isinstance(request_digest, str) or not re.fullmatch(r"[0-9a-f]{64}", request_digest):
                raise ValueError("invalid durable creation request identity")
            request_path = directory / "objects" / request_digest
            if request_path.is_symlink() or request_path.parent.is_symlink():
                raise ValueError("durable creation request is a symlink")
            with request_path.open("rb") as stream:
                raw = stream.read(MAX_BODY + 1)
            if len(raw) > MAX_BODY:
                raise ValueError("durable creation request exceeds bounded size")
            text = raw.decode("utf-8")
            json.loads(text)
            artifact.update(raw_json=text, sha256=sha(raw), bytes=len(raw))
        except (OSError, ValueError, UnicodeError) as error:
            artifact["unavailable"] = type(error).__name__
        snapshot["creation_request_artifact"] = artifact
    return snapshot


def journal_metadata(snapshot):
    return {item["key"]: json.loads(item["value"])
            for item in snapshot.get("tables", {}).get("metadata", [])}


def journal_contains_literal(snapshot, expected):
    def contains(value):
        if type(value) is type(expected) and value == expected:
            return True
        if isinstance(value, dict):
            return any(contains(item) for item in value.values())
        if isinstance(value, list):
            return any(contains(item) for item in value)
        return False
    return expected is not None and contains(journal_metadata(snapshot or {}))


def creation_claim_binding(snapshot, alias, marker, scope, plan, posted_request):
    metadata = journal_metadata(snapshot or {})
    claim = metadata.get("document_creation_claim_v1")
    claim = claim if isinstance(claim, dict) else {}
    artifact = (snapshot or {}).get("creation_request_artifact", {})
    request, valid_cas = None, False
    digest = metadata.get("document_creation_request_v1")
    if (isinstance(digest, str) and re.fullmatch(r"[0-9a-f]{64}", digest)
            and isinstance(artifact.get("raw_json"), str)):
        try:
            raw = artifact["raw_json"].encode("utf-8")
            request = json.loads(raw)
            valid_cas = (artifact.get("digest") == artifact.get("sha256") == digest == sha(raw)
                         and artifact.get("bytes") == len(raw))
        except (ValueError, UnicodeError):
            pass
    expected_request = {"name": "Uncede " + str(claim.get("run_id")), "urlId": alias,
                        "options": {"externalId": marker}}
    return {"intent_committed": metadata.get("document_creation_intent") is True,
            "claim_version": type(claim.get("version")) is int and claim["version"] == 1,
            "run_id": isinstance(claim.get("run_id"), str) and bool(claim["run_id"]),
            "assessed_plan": claim.get("plan") == plan,
            "scope": claim.get("scope") == scope and all(value is not None for value in scope.values()),
            "posted_alias": claim.get("alias") == alias and alias is not None,
            "posted_marker": claim.get("external_marker") == marker and marker is not None,
            "request_cas_integrity": valid_cas,
            "request_matches_posted_json": request is not None and request == posted_request,
            "request_matches_claim": request is not None and request == expected_request}


class FaultProxy:
    """Forward actual native requests before dropping one successful response.

    Construction opens no socket. Only __enter__ starts a process-owned fixture
    proxy. All writes remain behind Grist's explicit workspace/document guard.
    """

    def __init__(self, client, evidence, mode, journal_directory=None):
        if mode not in {"row-response", "creation-response", "creation-and-alias-response"}:
            raise ValueError("unknown frozen recovery mechanism")
        self.client, self.evidence, self.mode = client, evidence, mode
        self.document = None
        self.alias = self.marker = None
        self.journal_directory = journal_directory
        self.creation_journal = None
        self.creation_body = None
        self.alias_journals = []
        self.workspace_metadata = None
        self.injected = False
        self.creation_response_suppressed = False
        self.alias_lookup_attempts = self.alias_lookup_successes = self.alias_lookup_matches = 0
        self.alias_lookup_responses_suppressed = self.alias_lookup_responses_delivered = 0
        self.alias_responses = []
        self.creations = self.creation_attempts = self.customer_row_attempts = 0
        self.receipts = []
        self.lock = threading.RLock()
        self.server = self.thread = None

    def admit(self, method, target):
        parsed = urllib.parse.urlsplit(target)
        if (not target.startswith("/") or target.startswith("//") or "%" in target
                or parsed.scheme or parsed.netloc or parsed.fragment):
            raise ValueError("fault proxy requires a literal origin-form fixture path")
        workspace = f"/api/workspaces/{self.client.workspace}"
        if method == "GET" and parsed.path in {"/api/profile/user", workspace, workspace + "/access"} and not parsed.query:
            return
        if method == "POST" and parsed.path == workspace + "/docs" and not parsed.query:
            return
        if method == "GET" and self.alias and parsed.path == f"/api/docs/{self.alias}" and not parsed.query:
            return
        prefix = f"/api/docs/{self.document}"
        if not self.document or not (parsed.path == prefix or parsed.path.startswith(prefix + "/")):
            raise ValueError("fault proxy rejected an unowned document")
        suffix = parsed.path[len(prefix):]
        query = urllib.parse.parse_qsl(parsed.query, keep_blank_values=True)
        if method == "GET" and ((suffix in {"", "/access", "/states", "/tables"} and not query)
                or (re.fullmatch(r"/tables/[A-Za-z0-9_]+/(columns|records)", suffix)
                    and query in ([], [("hidden", "true")]))):
            return
        if method == "POST" and suffix == "/apply" and not query:
            return
        raise ValueError("fault proxy rejected an unadmitted fixture method or path")

    def matching_alias_response(self, response):
        if not isinstance(response, dict):
            return False
        options = response.get("options")
        if isinstance(options, str):
            try:
                options = json.loads(options)
            except ValueError:
                return False
        workspace = response.get("workspace")
        workspace_org = (self.workspace_metadata.get("org")
                         if isinstance(self.workspace_metadata, dict) else None)
        expected_org = workspace_org.get("id") if isinstance(workspace_org, dict) else None
        return (response.get("id") == self.document and response.get("urlId") == self.alias
                and isinstance(workspace, dict) and workspace.get("id") == self.client.workspace
                and isinstance(workspace.get("org"), dict) and expected_org is not None
                and workspace["org"].get("id") == expected_org
                and response.get("removedAt") is None and response.get("trunkId") is None
                and isinstance(options, dict) and options.get("externalId") == self.marker)

    def forward(self, method, target, body):
        with self.lock:
            self.admit(method, target)
            parsed = urllib.parse.urlsplit(target)
            creation = method == "POST" and parsed.path == f"/api/workspaces/{self.client.workspace}/docs"
            alias_lookup = bool(method == "GET" and self.alias and parsed.path == f"/api/docs/{self.alias}")
            actions = body if method == "POST" and parsed.path.endswith("/apply") and isinstance(body, list) else []
            customer_rows = any(isinstance(action, list) and len(action) >= 2
                                and action[:2] == ["BulkAddRecord", "Customers"] for action in actions)
            if creation:
                self.creation_attempts += 1
                if self.document is not None:
                    receipt = self.evidence.put("recovery-create-retry-blocked", {
                        "method": method, "path": target, "request": body,
                        "creation_attempt": self.creation_attempts,
                        "document": self.document,
                        "mechanism": "A second create attempt is counted as a blind retry and blocked by the observer before another remote document is created"}, "fault_injection_log")
                    self.receipts.append(receipt)
                    raise ValueError("second document creation attempted in a single recovery run")
                alias = body.get("urlId") if isinstance(body, dict) else None
                marker = body.get("options", {}).get("externalId") if isinstance(body, dict) and isinstance(body.get("options"), dict) else None
                if self.mode in {"creation-response", "creation-and-alias-response"}:
                    if (not isinstance(alias, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,255}", alias)
                            or not isinstance(marker, str) or not marker or len(marker) > 1024):
                        raise ValueError("create-response control requires the actual bounded urlId and externalId request fields")
                self.alias = alias if isinstance(alias, str) and re.fullmatch(r"[A-Za-z0-9_-]{1,255}", alias) else None
                self.marker = marker
                self.creation_body = json.loads(encoded(body))
                if self.journal_directory is not None:
                    self.creation_journal = journal_snapshot(self.journal_directory)
            if alias_lookup:
                self.alias_lookup_attempts += 1
            journal_before = (journal_snapshot(self.journal_directory)
                if self.journal_directory is not None and (creation or alias_lookup) else None)
            if alias_lookup:
                self.alias_journals.append(journal_before)
            if customer_rows:
                self.customer_row_attempts += 1
            before = len(self.evidence.entries)
            response = self.client.request(method, *parsed.path.strip("/").split("/"), payload=body,
                                           query=urllib.parse.parse_qsl(parsed.query, keep_blank_values=True) or None)
            successful_receipts = self.evidence.entries[before:].copy()
            if method == "GET" and parsed.path == f"/api/workspaces/{self.client.workspace}":
                self.workspace_metadata = response
            if creation:
                if not isinstance(response, str) or not re.fullmatch(r"[A-Za-z0-9_-]+", response):
                    raise ValueError("native document creation returned an unsafe identity")
                self.client.register(response)
                self.document = response
                self.creations += 1
            alias_matches = alias_lookup and self.matching_alias_response(response)
            if alias_lookup:
                self.alias_lookup_successes += 1
                self.alias_lookup_matches += int(alias_matches)
                self.alias_responses.append(response)
            drop_creation = creation and not self.creation_response_suppressed and self.mode in {"creation-response", "creation-and-alias-response"}
            drop_alias = bool(alias_matches and self.mode == "creation-and-alias-response")
            drop = ((not self.injected and self.mode == "row-response" and customer_rows)
                    or drop_creation or drop_alias)
            if drop_creation:
                self.creation_response_suppressed = True
            if alias_lookup:
                self.alias_lookup_responses_suppressed += int(drop_alias)
                self.alias_lookup_responses_delivered += int(not drop_alias)
            if drop:
                self.injected = True
            receipt = self.evidence.put("recovery-proxy-request", {
                "method": method, "path": target, "request": body, "native_response": response,
                "native_success_receipts": successful_receipts, "response_suppressed": drop,
                "document": self.document, "mechanism": self.mode,
                "posted_alias": self.alias, "posted_external_marker": self.marker,
                "alias_lookup": alias_lookup, "alias_response_matches_posted_identity": alias_matches,
                "journal_before_native_request": journal_before,
                "suppressed_response_class": ("document-create" if drop_creation else
                    "matching-native-alias-lookup" if drop_alias else "customer-row" if drop else None),
                "alias_boundary": "Exact posted alias is sent to the native API without rewriting it to the observed primary ID. Aliases are not assumed immutable.",
                "termination": "CLI observes a closed response stream and exits. No pre-send kill or fabricated server response is used.",
                "wire_boundary": "Native JSON response is decoded and re-encoded by this proxy; byte-identical HTTP forwarding is not claimed"}, "fault_injection_log")
            self.receipts.append(receipt)
            return response, drop

    def __enter__(self):
        owner = self
        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *_args):
                pass
            def do_GET(self):
                self.dispatch()
            def do_POST(self):
                self.dispatch()
            def dispatch(self):
                try:
                    if self.headers.get("Host") != f"127.0.0.1:{owner.server.server_port}":
                        raise ValueError("fault proxy rejects arbitrary hosts")
                    if self.headers.get("Transfer-Encoding"):
                        raise ValueError("chunked recovery traffic is not admitted")
                    length = int(self.headers.get("Content-Length", "0"))
                    if not 0 <= length <= MAX_BODY:
                        raise ValueError("recovery request exceeds bounded size")
                    raw = self.rfile.read(length)
                    if len(raw) != length:
                        raise ValueError("truncated recovery request")
                    response, drop = owner.forward(self.command, self.path, json.loads(raw) if raw else None)
                    if not drop:
                        payload = encoded(response)
                        self.send_response(200)
                        self.send_header("Content-Type", "application/json")
                        self.send_header("Content-Length", str(len(payload)))
                        self.send_header("Connection", "close")
                        self.end_headers()
                        self.wfile.write(payload)
                except Exception as error:
                    owner.evidence.put("recovery-proxy-error", {"type": type(error).__name__,
                        "error": str(error), "method": self.command, "path": self.path}, "fault_injection_log")
                finally:
                    self.close_connection = True
                    with contextlib.suppress(OSError):
                        self.connection.shutdown(socket.SHUT_RDWR)
                    self.connection.close()
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = False
        self.server.block_on_close = True
        self.thread = threading.Thread(target=self.server.serve_forever, name="uncede-benchmark-fault")
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)
        if self.thread.is_alive():
            raise RuntimeError("recovery proxy did not stop")
        self.receipts.append(self.evidence.put("recovery-proxy-closed", {"thread_stopped": True,
            "url": self.url, "document": self.document}, "fault_injection_log"))
