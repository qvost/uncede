#!/usr/bin/env python3
"""Prove a bounded Uncede restore/edit workflow under real IP network denial.

The CLI and its loopback bridge run in a new bwrap network namespace. A host
AF_UNIX bridge admits only the selected workspace and this run's new docs.
The native Grist server remains outside that network namespace.
"""

from __future__ import annotations

import argparse
import hashlib
import http.client
import http.server
import json
import math
import os
from pathlib import Path
import re
import shutil
import socket
import socketserver
import subprocess
import sys
import threading
import time
import urllib.parse


ROOT = Path(__file__).resolve().parents[1]
MAX_BODY = 64 * 1024 * 1024
DEFAULT_LAYOUT = {
    "customers_data_source": "10000000-0000-4000-8000-000000000001",
    "tasks_data_source": "10000000-0000-4000-8000-000000000002",
    "customer_id": "30000000-0000-4000-8000-000000000002",
    "task_id": "40000000-0000-4000-8000-000000000001",
    "customer_title_property": "title",
    "task_estimate_property": "estM",
    "task_customer_property": "cust",
    "task_formula_property": "calc",
}


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def validate_workspace(value):
    require(type(value) is int and value > 0, "workspace must be an explicit positive integer")
    return value


def sha(data):
    return hashlib.sha256(data).hexdigest()


def validate_layout(value):
    require(isinstance(value, dict) and set(value) == set(DEFAULT_LAYOUT),
            "layout must contain exactly the eight declared identity keys")
    require(all(isinstance(item, str) and item.strip() and len(item) <= 256
                for item in value.values()), "layout identities must be nonempty strings of at most 256 characters")
    require(value["customers_data_source"] != value["tasks_data_source"],
            "layout must name two distinct data sources")
    return dict(value)


def read_layout(path):
    require(path.is_file() and not path.is_symlink(), "layout must be a regular JSON file")
    with path.open("rb") as source:
        raw = source.read(16 * 1024 + 1)
    require(len(raw) <= 16 * 1024, "layout JSON exceeds the bounded input size")
    def unique_keys(pairs):
        value = {}
        for key, item in pairs:
            require(key not in value, "layout JSON contains duplicate keys")
            value[key] = item
        return value
    return validate_layout(json.loads(raw, object_pairs_hook=unique_keys)), sha(raw)


class Evidence:
    def __init__(self, output, token):
        self.output, self.token = Path(output), token
        self.lock = threading.RLock()
        self.sequence = 0
        self.assertions = []

    def safe(self, value):
        if isinstance(value, str):
            return value.replace(self.token, "[REDACTED]")
        if isinstance(value, dict):
            return {self.safe(str(k)): self.safe(v) for k, v in value.items()}
        if isinstance(value, list):
            return [self.safe(item) for item in value]
        return value

    def write(self, name, value):
        with self.lock:
            path = self.output / name
            path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
            encoded = json.dumps(self.safe(value), indent=2, sort_keys=True).encode() + b"\n"
            require(self.token.encode() not in encoded, "credential escaped redaction")
            temporary = path.with_name(path.name + ".partial")
            temporary.write_bytes(encoded)
            temporary.replace(path)
        return name

    def receipt(self, kind, value):
        with self.lock:
            self.sequence += 1
            return self.write(f"receipts/{self.sequence:04d}-{kind}.json", value)

    def expect(self, name, condition, actual=None):
        self.assertions.append({"name": name, "passed": bool(condition), "actual": actual})
        self.write("assertions.json", self.assertions)
        require(condition, f"assertion failed: {name}")


def body_record(payload):
    try:
        body = json.loads(payload)
    except (ValueError, UnicodeError):
        body = None
    return {"sha256": sha(payload), "bytes": len(payload), "json": body}


def read_body(handler):
    require(not handler.headers.get("Transfer-Encoding"), "chunked requests are not admitted")
    length = int(handler.headers.get("Content-Length", "0"))
    require(0 <= length <= MAX_BODY, "request exceeds the bounded body size")
    payload = handler.rfile.read(length)
    require(len(payload) == length, "truncated request")
    return payload


def respond(handler, status, payload, content_type="application/json"):
    handler.send_response(status)
    handler.send_header("Content-Type", content_type)
    handler.send_header("Content-Length", str(len(payload)))
    handler.send_header("Connection", "close")
    handler.end_headers()
    handler.wfile.write(payload)
    handler.close_connection = True


class QuietHandler(http.server.BaseHTTPRequestHandler):
    def setup(self):
        super().setup()
        self.connection.settimeout(180)

    def log_message(self, *_args):
        pass

    def do_CONNECT(self):
        self.dispatch()

    def do_GET(self):
        self.dispatch()

    def do_POST(self):
        self.dispatch()

    def do_PATCH(self):
        self.dispatch()

    def do_PUT(self):
        self.dispatch()

    def do_DELETE(self):
        self.dispatch()


class HostBridge:
    """Fixed-origin allowlist. A request can never select its forwarding origin."""

    def __init__(self, base, token, output, workspace=4):
        self.workspace = validate_workspace(workspace)
        parsed = urllib.parse.urlsplit(base)
        require(parsed.scheme in ("http", "https") and parsed.hostname, "invalid GRIST_URL")
        require(not parsed.username and not parsed.password and not parsed.query and
                not parsed.fragment and parsed.path in ("", "/"),
                "GRIST_URL must be an origin without credentials, path, query, or fragment")
        if parsed.scheme == "http":
            require(parsed.hostname in ("localhost", "127.0.0.1", "::1") or
                    parsed.hostname.endswith(".localhost"), "HTTP requires a loopback Grist fixture")
        self.origin, self.token = parsed, token
        self.evidence = Evidence(output / "host", token)
        self.documents = set()
        self.lock = threading.RLock()
        self.evidence.write("policy.json", {"fixed_grist_origin": urllib.parse.urlunsplit(parsed),
            "workspace": self.workspace, "initial_document_allowlist": [],
            "document_admission": "Only IDs in successful imports into the selected native workspace",
            "document_post_routes": ["/apply", "/force-reload"],
            "redirects_followed": False, "external_origins_from_request": False})
        self.path = output / "grist-bridge.sock"
        require(len(os.fsencode(self.path)) < 104, "choose a shorter --out for the private Unix socket")
        owner = self

        class Handler(QuietHandler):
            def dispatch(self):
                try:
                    require(self.headers.get("Host") == "uncede-bridge.invalid", "unadmitted bridge host")
                    owner.admit(self.command, self.path)
                    payload = read_body(self)
                    status, response, kind = owner.forward(self.command, self.path, payload,
                                                          self.headers.get("Content-Type", "application/json"))
                    respond(self, status, response, kind)
                except Exception as error:
                    owner.evidence.receipt("bridge-denial", {"method": self.command, "target": self.path,
                                           "type": type(error).__name__, "message": str(error)})
                    respond(self, 403, b'{"error":"restricted offline bridge denied request"}')

        class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
            daemon_threads = False
            block_on_close = True

        self.server = Server(str(self.path), Handler)
        os.chmod(self.path, 0o600)
        self.thread = threading.Thread(target=self.server.serve_forever, name="uncede-offline-host-bridge")

    def admit(self, method, target):
        require(target.startswith("/") and not target.startswith("//") and "%" not in target,
                "only literal origin-form API paths are admitted")
        parsed = urllib.parse.urlsplit(target)
        require(not parsed.scheme and not parsed.netloc and not parsed.fragment, "external request target denied")
        path, query = parsed.path, urllib.parse.parse_qsl(parsed.query, keep_blank_values=True)
        if method == "GET" and path in ("/api/profile/user", f"/api/workspaces/{self.workspace}/access") and not query:
            return
        if method == "POST" and path == f"/api/workspaces/{self.workspace}/import" and not query:
            return
        match = re.fullmatch(r"/api/docs/([A-Za-z0-9_-]+)(.*)", path)
        require(match is not None, "path is outside the explicit fixture routes")
        document, suffix = match.groups()
        with self.lock:
            require(document in self.documents, "document was not imported by this proof run")
        simple_reads = ("", "/access", "/states", "/tables")
        table_read = re.fullmatch(r"/tables/[A-Za-z0-9_]+/(columns|records)", suffix)
        if method == "GET" and ((suffix in simple_reads and not query) or
                                 (table_read and query in ([], [("hidden", "true")]))):
            return
        if method == "PATCH" and re.fullmatch(r"/tables/[A-Za-z0-9_]+/records", suffix) and not query:
            return
        require(method == "POST" and suffix in ("/apply", "/force-reload") and not query,
                "fixture document route denied")

    def forward(self, method, path, payload, content_type):
        connection_class = http.client.HTTPSConnection if self.origin.scheme == "https" else http.client.HTTPConnection
        connection = connection_class(self.origin.hostname, self.origin.port, timeout=120)
        started = time.monotonic()
        try:
            connection.request(method, path, body=payload or None,
                               headers={"Authorization": f"Bearer {self.token}", "Content-Type": content_type})
            response = connection.getresponse()
            body = response.read(MAX_BODY + 1)
            require(len(body) <= MAX_BODY, "native response exceeds bounded receipt size")
            status, kind = response.status, response.getheader("Content-Type", "application/json")
        finally:
            connection.close()
        receipt = self.evidence.receipt("native-http", {"request": {"method": method, "path": path,
             "content_type": content_type, "body": body_record(payload)}, "response": {"status": status,
             "content_type": kind, "body": body_record(body)}, "duration_ms": round((time.monotonic()-started)*1000, 3)})
        if method == "POST" and path == f"/api/workspaces/{self.workspace}/import" and 200 <= status < 300:
            imported = json.loads(body)
            document = imported.get("id") if isinstance(imported, dict) else None
            require(isinstance(document, str) and re.fullmatch(r"[A-Za-z0-9_-]+", document),
                    "native import response did not identify a safe new document")
            with self.lock:
                require(document not in self.documents, "import returned an existing run document")
                self.documents.add(document)
                self.evidence.write("documents.json", {"workspace": self.workspace, "imported_documents": sorted(self.documents),
                                                        "registration_receipt": receipt})
        return status, body, kind

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)
        self.path.unlink(missing_ok=True)
        require(not self.thread.is_alive(), "host bridge thread did not stop")
        self.evidence.write("bridge-closed.json", {"thread_stopped": True, "socket_removed": not self.path.exists()})


class UnixConnection(http.client.HTTPConnection):
    def __init__(self, path):
        super().__init__("uncede-bridge.invalid", timeout=180)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.path)


class NamespaceBridge:
    def __init__(self, socket_path, evidence):
        owner = self
        self.socket_path, self.evidence = socket_path, evidence

        class Handler(QuietHandler):
            def dispatch(self):
                try:
                    require(self.headers.get("Host") == f"127.0.0.1:{owner.server.server_port}",
                            "arbitrary HTTP host denied")
                    require(self.command in ("GET", "POST", "PATCH"), "HTTP method denied")
                    require(self.path.startswith("/") and not self.path.startswith("//"), "external request target denied")
                    payload = read_body(self)
                    connection = UnixConnection(owner.socket_path)
                    try:
                        connection.request(self.command, self.path, body=payload or None,
                                           headers={"Host": "uncede-bridge.invalid", "Content-Type":
                                                    self.headers.get("Content-Type", "application/json")})
                        response = connection.getresponse()
                        body = response.read(MAX_BODY+1)
                        require(len(body) <= MAX_BODY, "bridge response exceeds bounded size")
                        respond(self, response.status, body, response.getheader("Content-Type", "application/json"))
                    finally:
                        connection.close()
                except Exception as error:
                    owner.evidence.receipt("loopback-denial", {"method": self.command, "target": self.path,
                        "type": type(error).__name__, "message": str(error)})
                    respond(self, 403, b'{"error":"restricted loopback bridge denied request"}')

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = False
        self.server.block_on_close = True
        self.thread = threading.Thread(target=self.server.serve_forever, name="uncede-offline-loopback-bridge")
        self.url = f"http://127.0.0.1:{self.server.server_port}"

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)
        require(not self.thread.is_alive(), "namespace bridge thread did not stop")
        self.evidence.write("bridge-closed.json", {"thread_stopped": True, "loopback_socket_closed": True})


def object_ref(store, kind):
    reference = json.loads((store / f"{kind}.ref").read_bytes())
    require(reference.get("kind") == kind, f"invalid {kind} reference")
    value = reference["digest"]
    require(re.fullmatch(r"[0-9a-f]{64}", value), "invalid artifact digest")
    return value, object_json(store, value)


def object_json(store, digest):
    require(re.fullmatch(r"[0-9a-f]{64}", digest), "invalid object identity")
    raw = (store / "objects" / digest).read_bytes()
    require(sha(raw) == digest, "artifact failed content-address verification")
    return json.loads(raw)


def files(path):
    result = {}
    for item in sorted(path.rglob("*")):
        require(not item.is_symlink(), "portable backup cannot contain symlinks")
        if item.is_file():
            result[str(item.relative_to(path))] = sha(item.read_bytes())
    return result


def namespace_worker(config):
    workspace = validate_workspace(config["workspace"])
    token = os.environ.get("GRIST_API_KEY", "")
    require(token, "runtime Grist credential missing")
    output = Path(config["out"])
    evidence = Evidence(output / "namespace", token)
    layout_path = output / "layout.json"
    identities, layout_digest = read_layout(layout_path)
    evidence.expect("private layout matches the parent-recorded SHA-256", layout_digest == config["layout_sha256"])
    require(set(os.environ) <= {"PATH", "LANG", "GRIST_API_KEY", "PWD"}, "unexpected inherited environment names")
    require(os.environ.get("PWD") == str(output), "Bubblewrap working directory is not the private output")
    def facts(arguments):
        result = subprocess.run(["/usr/bin/ip", "-j", *arguments], capture_output=True, text=True, check=True)
        return json.loads(result.stdout)
    links = facts(["link", "show"])
    addresses = facts(["address", "show"])
    routes = facts(["route", "show", "table", "all"])
    routes6 = facts(["-6", "route", "show", "table", "all"])
    network_namespace = os.readlink("/proc/self/ns/net")
    failed_connect = None
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as connection:
        connection.settimeout(2)
        try:
            connection.connect(("1.1.1.1", 443))
        except OSError as error:
            failed_connect = {"type": type(error).__name__, "errno": error.errno, "message": str(error)}
    evidence.write("network.json", {"namespace": network_namespace, "host_namespace": config["host_netns"],
        "interfaces": links, "addresses": addresses, "ipv4_routes": routes, "ipv6_routes": routes6,
        "external_tcp_probe": {"target": "1.1.1.1:443", "failed": failed_connect is not None, "error": failed_connect},
        "environment_names": sorted(os.environ), "credential_values_retained": False})
    evidence.expect("worker occupies a different network namespace", network_namespace != config["host_netns"])
    evidence.expect("only loopback interface exists", {item["ifname"] for item in links} == {"lo"})
    evidence.expect("Bubblewrap initialized loopback", all("UP" in item.get("flags", []) for item in links))
    evidence.expect("external TCP connection is actually denied", failed_connect is not None, failed_connect)
    evidence.expect("no nonloopback IPv4 or IPv6 routes", all(route.get("dev", "lo") == "lo" for route in routes+routes6))

    def command(arguments, allowed):
        started = time.monotonic()
        result = subprocess.run([config["cli"], *map(str, arguments)], cwd=output, env=dict(os.environ),
                                capture_output=True, text=True, timeout=300, check=False)
        receipt = evidence.receipt("cli", {"argv": [config["cli"], *map(str, arguments)],
            "exit_code": result.returncode, "stdout": result.stdout, "stderr": result.stderr,
            "network_namespace": network_namespace, "duration_ms": round((time.monotonic()-started)*1000, 3)})
        evidence.expect("CLI completed in admitted exit set", result.returncode in allowed,
                        {"exit": result.returncode, "allowed": list(allowed), "receipt": receipt})
        return json.loads(result.stdout)

    with NamespaceBridge(config["socket"], evidence) as bridge:
        parsed = urllib.parse.urlsplit(bridge.url)
        def request(method, path, body=None, headers=None, successful=True):
            connection = http.client.HTTPConnection(parsed.hostname, parsed.port, timeout=180)
            raw = None if body is None else json.dumps(body).encode()
            try:
                connection.request(method, path, body=raw, headers=headers or {"Content-Type": "application/json"})
                response = connection.getresponse()
                payload = response.read(MAX_BODY+1)
                require(len(payload) <= MAX_BODY, "namespace response too large")
                value = json.loads(payload)
                receipt = evidence.receipt("loopback-http", {"request": {"method": method, "path": path, "body": body},
                         "response": {"status": response.status, "body": body_record(payload)}})
                if successful:
                    evidence.expect("admitted native request succeeded", 200 <= response.status < 300, receipt)
                return response.status, value, receipt
            finally:
                connection.close()
        for method, path, headers in [
            ("GET", "/api/docs/unregistered-offline-proof/access", None),
            ("POST", "/api/docs/unregistered-offline-proof/force-reload", None),
            ("GET", f"/api/workspaces/{workspace + 1}/access", None),
            ("POST", f"/api/workspaces/{workspace + 1}/import", None),
            ("GET", "https://example.invalid/api/profile/user", None),
            ("CONNECT", "example.invalid:443", None),
            ("GET", "/api/profile/user", {"Host": "example.invalid"}),
        ]:
            status, _, receipt = request(method, path, headers=headers, successful=False)
            evidence.expect("bridge rejects unadmitted route, origin, host, or method", status == 403, receipt)
        backup, restored = Path(config["backup"]), output / "restored-run"
        _, capture_manifest = object_ref(backup, "capture")
        source_origin = capture_manifest.get("origin")
        require(source_origin in ("native", "synthetic"), "backup capture has an unsupported source origin")
        command(["inspect", "--capture", backup], (0,))
        result = command(["restore", "--backup", backup, "--out", restored,
                          "--grist-url", bridge.url, "--workspace", workspace], (0,))
        _, candidate = object_ref(restored, "candidate")
        document = candidate["destination"]["document_id"]
        require(re.fullmatch(r"[A-Za-z0-9_-]+", document), "unsafe restored identity")
        evidence.expect("restore reports the same new destination", result["destination"]["document_id"] == document)
        _, metadata, _ = request("GET", f"/api/docs/{document}")
        evidence.expect("restored document belongs to the selected workspace", metadata["workspace"]["id"] == workspace)
        check = command(["check", "--run", restored], (2,))
        evaluation = check["result"]
        evidence.expect("embedded source retains captured provenance", evaluation["source_origin"] == source_origin,
                        {"captured": source_origin, "checked": evaluation["source_origin"]})
        snapshots = [item for item in evaluation["findings"] if item["obligation"].startswith("snapshot:")]
        evidence.expect("embedded source data has matched checks", bool(snapshots) and all(item["status"] == "matched" for item in snapshots))
        evidence.expect("native source edit equivalence stays unverified", evaluation["verdict"] == "partial")
        mappings = {table["source_data_source"]: table for table in candidate["tables"]}
        customers, tasks = mappings[identities["customers_data_source"]], mappings[identities["tasks_data_source"]]
        def mapping(table):
            return ({item["source_property"]: item["destination_column"] for item in table["properties"]},
                    {item["source_record"]: item["destination_row"] for item in table["rows"]})
        customer_columns, customer_rows = mapping(customers)
        task_columns, task_rows = mapping(tasks)
        row, target = task_rows[identities["task_id"]], customer_rows[identities["customer_id"]]
        def records(table):
            _, value, receipt = request("GET", f"/api/docs/{document}/tables/{table}/records?hidden=true")
            return {item["id"]: item["fields"] for item in value["records"]}, receipt
        def edit(table, row, fields):
            return request("PATCH", f"/api/docs/{document}/tables/{table}/records",
                           {"records": [{"id": row, "fields": fields}]})
        _, _, reload_receipt = request("POST", f"/api/docs/{document}/force-reload")
        task_values, task_reload_receipt = records(tasks["destination_table"])
        customer_values, customer_reload_receipt = records(customers["destination_table"])
        evidence.expect("fresh native reads after document reload contain the selected rows",
                        row in task_values and target in customer_values,
                        {"task_receipt": task_reload_receipt, "customer_receipt": customer_reload_receipt})
        evidence.write("reload.json", {"document": document, "request_receipt": reload_receipt,
            "fresh_native_read_receipts": [task_reload_receipt, customer_reload_receipt],
            "boundary": "The native force-reload route closes this run's imported document. Fresh native record reads reopen it on demand before edits. The worker does not observe the Grist server process lifecycle."})
        edit(tasks["destination_table"], row, {task_columns[identities["task_estimate_property"]]: 7})
        task_values, receipt = records(tasks["destination_table"])
        actual = task_values[row][task_columns[identities["task_formula_property"]]]
        evidence.expect("restored native destination recalculates Estimate 7 to 14",
                        isinstance(actual, (int, float)) and not isinstance(actual, bool) and math.isfinite(actual) and actual == 14,
                        {"value": actual, "receipt": receipt})
        evidence.expect("restored task references the second duplicate-name customer",
                        task_values[row][task_columns[identities["task_customer_property"]]] == target, receipt)
        renamed = "Offline restored customer"
        edit(customers["destination_table"], target, {customer_columns[identities["customer_title_property"]]: renamed})
        customer_values, customer_receipt = records(customers["destination_table"])
        task_values, task_receipt = records(tasks["destination_table"])
        evidence.expect("native reference survives target rename", task_values[row][task_columns[identities["task_customer_property"]]] == target,
                        task_receipt)
        evidence.expect("referenced native row has the new title", customer_values[target][customer_columns[identities["customer_title_property"]]] == renamed,
                        customer_receipt)
        evidence.write("result.json", {"status": "passed", "document": document, "workspace": workspace,
            "assertions": len(evidence.assertions), "source_origin": source_origin, "source_equivalence": "unverified",
            "layout_sha256": layout_digest, "document_reload": "native force-reload followed by fresh native reads; process lifecycle requires separate host evidence",
            "boundary": "CLI, Python worker, and loopback bridge only. Native Grist remains outside the network namespace."})
    return 0


def arguments():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--backup", type=Path, help="portable native Customers/Tasks backup directory")
    parser.add_argument("--workspace", type=int, help="explicit authorized disposable fixture workspace ID")
    parser.add_argument("--cli", type=Path, default=ROOT / "target/debug/uncede", help="compiled Uncede executable")
    parser.add_argument("--layout", type=Path, help="exact eight-key source identity JSON; defaults to the historical synthetic fixture")
    parser.add_argument("--out", type=Path, help="fresh private evidence directory, required")
    parser.add_argument("--_worker-config", type=Path, help=argparse.SUPPRESS)
    return parser.parse_args()


def main():
    args = arguments()
    os.umask(0o077)
    if args._worker_config:
        return namespace_worker(json.loads(args._worker_config.read_bytes()))
    require(args.backup is not None and args.out is not None, "--backup and --out are required")
    workspace = validate_workspace(args.workspace)
    identities, layout_input_digest = read_layout(args.layout) if args.layout else (dict(DEFAULT_LAYOUT), None)
    backup, output, cli = args.backup.resolve(), args.out.resolve(), args.cli.resolve()
    require(backup.is_dir() and cli.is_file(), "backup directory and built CLI must exist")
    require(not output.exists(), "--out must be a fresh directory")
    require(not output.is_relative_to(backup) and not backup.is_relative_to(output), "input and output must be separate")
    require(shutil.which("bwrap") and Path("/usr/bin/ip").is_file(), "bwrap and iproute2 are required")
    token, base = os.environ.get("GRIST_API_KEY", ""), os.environ.get("GRIST_URL", "")
    require(token and base and "\n" not in token and "\r" not in token, "runtime GRIST_URL and GRIST_API_KEY are required")
    require(token not in json.dumps(identities), "layout overlaps runtime credentials")
    output.mkdir(parents=True, mode=0o700)
    evidence = Evidence(output, token)
    evidence.write("layout.json", identities)
    layout_digest = sha((output / "layout.json").read_bytes())
    before = files(backup)
    copied = output / "portable-backup"
    shutil.copytree(backup, copied)
    evidence.expect("portable copy has identical content", files(copied) == before)
    evidence.write("portable-files.json", before)
    config = {"out": str(output), "backup": str(copied), "cli": str(cli),
              "socket": str(output / "grist-bridge.sock"), "host_netns": os.readlink("/proc/self/ns/net"),
              "layout_sha256": layout_digest, "workspace": workspace}
    evidence.write("worker-config.json", config)
    environment = {"PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "GRIST_API_KEY": token}
    command = [shutil.which("bwrap"), "--die-with-parent", "--new-session", "--unshare-user",
               "--unshare-net", "--unshare-pid", "--ro-bind", "/", "/", "--proc", "/proc",
               "--dev", "/dev", "--bind", str(output), str(output), "--ro-bind", str(copied), str(copied),
               "--chdir", str(output), sys.executable, "-B", str(Path(__file__).resolve()),
               "--_worker-config", str(output / "worker-config.json")]
    evidence.write("run.json", {"harness_sha256": sha(Path(__file__).read_bytes()), "cli_sha256": sha(cli.read_bytes()),
        "argv": command, "workspace": workspace, "environment_names": sorted(environment),
        "layout": {"private_copy": "layout.json", "sha256": layout_digest, "input_sha256": layout_input_digest,
                   "selection": "explicit JSON" if args.layout else "historical synthetic fixture defaults"},
        "boundary": "bwrap unshares network and PID namespaces for worker, CLI children, and loopback bridge. The host AF_UNIX forwarder and native Grist backend remain outside.",
        "limits": ["This is IP network denial for the CLI process tree, not network isolation of the Grist server.",
                   "The sole admitted destination is the fixed runtime Grist origin. No source or LLM credentials are inherited.",
                   "The host filesystem is mounted read-only. This is not a sandbox for executing malicious software.",
                   "Captured provenance is retained. This run supplies no native source edit comparison or benchmark ranking.",
                   "Only documents newly imported by this run may be read or edited. Those documents remain for inspection."]})
    try:
        with HostBridge(base, token, output, workspace) as bridge:
            result = subprocess.run(command, env=environment, cwd=output, capture_output=True, text=True,
                                    timeout=900, check=False)
            evidence.write("namespace-process.json", {"exit_code": result.returncode, "stdout": result.stdout,
                                                       "stderr": result.stderr})
            evidence.expect("isolated worker completed successfully", result.returncode == 0)
            worker = json.loads((output / "namespace/result.json").read_bytes())
            evidence.expect("only the restored fixture document was registered", bridge.documents == {worker["document"]})
        evidence.expect("original portable backup remained immutable", files(backup) == before)
        evidence.expect("read-only portable copy remained immutable", files(copied) == before)
        evidence.write("result.json", {"status": "passed", "evidence": str(output), "document": worker["document"],
            "scope": "captured source data checks and native destination restore/reload/edit with CLI IP network denial",
            "source_origin": worker["source_origin"], "layout_sha256": layout_digest,
            "document_reload": worker["document_reload"],
            "bridges": "closed; Unix socket removed", "server_network_isolation": "not established",
            "native_source_equivalence": "unverified"})
        print(json.dumps({"status": "passed", "evidence": str(output), "document": worker["document"]}))
        return 0
    except Exception as error:
        evidence.write("result.json", {"status": "failed", "type": type(error).__name__, "message": str(error)})
        print(json.dumps({"status": "failed", "evidence": str(output), "type": type(error).__name__}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
