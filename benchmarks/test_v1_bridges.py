"""Authored HTTP fixtures exercise the actual v1 bridge policies, not native admission."""

import http.client
import http.server
import json
from pathlib import Path
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "v1"))
from execution import TypedProxy
from offline_v1 import native_support, restore_bridge
from support import Evidence, Grist, ROOT


class BridgePolicies(unittest.TestCase):
    def test_typed_only_records_reach_the_authored_http_destination_through_both_proxies(self):
        native = native_support(ROOT / "tools" / "offline_destination.py")
        observed = []
        expected = {"records": [{"id": 1, "fields": {"Targets": ["r", "People", []]}}]}
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass
            def do_GET(self):
                observed.append(self.path)
                raw = json.dumps(expected).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="u-v1-typed-") as temporary:
                package = Path(temporary)
                evidence = Evidence(package / "typed")
                client = Grist(f"http://127.0.0.1:{server.server_port}", "authored-key", 5, evidence)
                run = SimpleNamespace(grist_url=client.base, workspace=5, client=client)
                with TypedProxy(client, evidence) as proxy, restore_bridge(native, run, package) as bridge:
                    proxy.documents.add("owned")
                    bridge.documents.add("owned")
                    target = "/api/docs/owned/tables/People/records?cellFormat=typed"
                    for policy in (proxy, bridge):
                        connection = (native.UnixConnection(str(bridge.path)) if policy is bridge else
                                      http.client.HTTPConnection("127.0.0.1", proxy.server.server_port))
                        try:
                            headers = {"Host": "uncede-bridge.invalid"} if policy is bridge else {}
                            connection.request("GET", target, headers=headers)
                            response = connection.getresponse()
                            self.assertEqual(response.status, 200)
                            self.assertEqual(json.loads(response.read()), expected)
                        finally:
                            connection.close()
                    self.assertEqual(observed, [target, target])
                    self.assertEqual(proxy.forwarded_requests, 1)
                    self.assertEqual(len(proxy.receipts), 1)
                    self.assertEqual(bridge.requests, 1)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=3)

    def test_actual_typed_queries_and_exact_denials_in_both_proxies(self):
        with tempfile.TemporaryDirectory(prefix="uncede-v1-policy-") as temporary:
            package = Path(temporary)
            native = native_support(ROOT / "tools" / "offline_destination.py")
            run = SimpleNamespace(grist_url="http://127.0.0.1:1", workspace=5,
                                  client=SimpleNamespace(_token="authored-key", workspace=5))
            bridge = restore_bridge(native, run, package)
            proxy = TypedProxy(run.client, Evidence(package / "e"))
            try:
                for policy in (bridge, proxy):
                    policy.documents.add("owned")
                    path = "/api/docs/owned/tables/People/records"
                    for query in ("?cellFormat=typed", "?cellFormat=typed&hidden=true",
                                  "?hidden=true&cellFormat=typed"):
                        with self.subTest(policy=type(policy).__name__, query=query):
                            policy.admit("GET", path + query)
                    for method, target in (("GET", path.replace("owned", "foreign") + "?cellFormat=typed"),
                            ("POST", path + "?cellFormat=typed"),
                            ("GET", path + "?cellFormat=typed&extra=true"),
                            ("GET", path + "?cellFormat=typed&cellFormat=typed"),
                            ("GET", path.replace("records", "columns") + "?cellFormat=typed"),
                            ("GET", path.replace("records", "undeclared") + "?cellFormat=typed"),
                            ("GET", "https://foreign.invalid" + path + "?cellFormat=typed"),
                            ("GET", "/" + path + "?cellFormat=typed"),
                            ("GET", path + "?cellFormat=%74yped")):
                        with self.subTest(policy=type(policy).__name__, target=target), self.assertRaises(Exception):
                            policy.admit(method, target)
            finally:
                bridge.server.server_close()
                bridge.path.unlink(missing_ok=True)

    def test_two_imports_register_once_and_bind_native_receipts_in_each_workspace(self):
        native = native_support(ROOT / "tools" / "offline_destination.py")
        for workspace in (4, 5):
            for identities in (("first", "second", "excess"), ("first", "first", "excess"),
                               ("unsafe/id", None, "excess"), (None, "second", "excess"),
                               ("first", "unsafe/id", "excess")):
                with self.subTest(workspace=workspace, identities=identities), tempfile.TemporaryDirectory(prefix="u-v1-") as temporary:
                    package, observed = Path(temporary), []
                    class Handler(http.server.BaseHTTPRequestHandler):
                        def log_message(self, *_):
                            pass
                        def do_POST(self):
                            observed.append((self.path, self.rfile.read(int(self.headers["Content-Length"]))))
                            raw = json.dumps({"id": identities[len(observed) - 1]}).encode()
                            self.send_response(200)
                            self.send_header("Content-Length", str(len(raw)))
                            self.end_headers()
                            self.wfile.write(raw)
                    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
                    thread = threading.Thread(target=server.serve_forever)
                    thread.start()
                    try:
                        run = SimpleNamespace(grist_url=f"http://127.0.0.1:{server.server_port}",
                            workspace=workspace, client=SimpleNamespace(_token="authored-key"))
                        with restore_bridge(native, run, package) as bridge:
                            def request(identity, expected_status):
                                connection = native.UnixConnection(str(bridge.path))
                                try:
                                    connection.request("POST", f"/api/workspaces/{workspace}/import", body=b"authored-upload",
                                        headers={"Host": "uncede-bridge.invalid", "Content-Type": "application/octet-stream"})
                                    response = connection.getresponse()
                                    body = response.read()
                                    self.assertEqual(response.status, expected_status, body)
                                    if expected_status == 200:
                                        self.assertEqual(json.loads(body)["id"], identity)
                                finally:
                                    connection.close()
                            for index, identity in enumerate(identities):
                                accepted = identity in {"first", "second"} and identity not in identities[:index]
                                request(identity, 200 if accepted and index < 2 else 403)
                            expected = {i for i in identities[:2] if i in {"first", "second"}}
                            self.assertEqual(bridge.documents, expected)
                            self.assertEqual(len(observed), min(len(identities), 2))
                            with self.assertRaises(Exception):
                                bridge.admit("GET", "/api/docs/unknown/tables")
                            if expected:
                                registration = json.loads((package / "host" / "documents.json").read_bytes())
                                receipt = json.loads((package / "host" / registration["registration_receipt"]).read_bytes())
                                self.assertEqual(registration["workspace"], workspace)
                                self.assertEqual(registration["imported_documents"], sorted(expected))
                                self.assertEqual(receipt["request"]["path"], f"/api/workspaces/{workspace}/import")
                                self.assertEqual(receipt["response"]["status"], 200)
                    finally:
                        server.shutdown()
                        server.server_close()
                        thread.join(timeout=3)

    def test_failed_or_ambiguous_upstream_imports_never_return_attempt_capacity(self):
        native = native_support(ROOT / "tools" / "offline_destination.py")
        for workspace in (4, 5):
            for failure in ("http_error", "ambiguous", "malformed"):
                with self.subTest(workspace=workspace, failure=failure), tempfile.TemporaryDirectory(prefix="u-v1-fail-") as temporary:
                    package, observed = Path(temporary), []
                    class Handler(http.server.BaseHTTPRequestHandler):
                        def log_message(self, *_):
                            pass
                        def do_POST(self):
                            observed.append(self.rfile.read(int(self.headers["Content-Length"])))
                            if failure == "ambiguous":
                                self.close_connection = True
                                return
                            raw = b'not-json' if failure == "malformed" else b'{"error":"failed"}'
                            self.send_response(503 if failure == "http_error" else 200)
                            self.send_header("Content-Length", str(len(raw)))
                            self.end_headers()
                            self.wfile.write(raw)
                    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
                    thread = threading.Thread(target=server.serve_forever)
                    thread.start()
                    try:
                        run = SimpleNamespace(grist_url=f"http://127.0.0.1:{server.server_port}",
                            workspace=workspace, client=SimpleNamespace(_token="authored-key"))
                        with restore_bridge(native, run, package) as bridge:
                            for index in range(3):
                                connection = native.UnixConnection(str(bridge.path))
                                try:
                                    connection.request("POST", f"/api/workspaces/{workspace}/import", body=b"authored-upload",
                                        headers={"Host": "uncede-bridge.invalid"})
                                    response = connection.getresponse()
                                    response.read()
                                    self.assertEqual(response.status, 503 if failure == "http_error" and index < 2 else 403)
                                finally:
                                    connection.close()
                            self.assertEqual(len(observed), 2)
                            self.assertEqual(bridge.documents, set())
                            self.assertEqual(bridge.import_attempts, 2)
                            intents = list((package / "host" / "receipts").glob("*-import-attempt.json"))
                            self.assertEqual(len(intents), 2)
                    finally:
                        server.shutdown()
                        server.server_close()
                        thread.join(timeout=3)

    def test_noncanonical_imports_never_forward_through_any_dispatch_boundary(self):
        native = native_support(ROOT / "tools" / "offline_destination.py")
        for workspace in (4, 5):
            for access in ("direct", "unix", "namespace"):
                with self.subTest(workspace=workspace, access=access), tempfile.TemporaryDirectory(prefix="u-v1-target-") as temporary:
                    package, observed = Path(temporary), []
                    class Handler(http.server.BaseHTTPRequestHandler):
                        def log_message(self, *_):
                            pass
                        def do_POST(self):
                            observed.append((self.path, self.rfile.read(int(self.headers["Content-Length"]))))
                            raw = json.dumps({"id": f"doc{len(observed)}"}).encode()
                            self.send_response(200)
                            self.send_header("Content-Length", str(len(raw)))
                            self.end_headers()
                            self.wfile.write(raw)
                    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
                    thread = threading.Thread(target=server.serve_forever)
                    thread.start()
                    try:
                        run = SimpleNamespace(grist_url=f"http://127.0.0.1:{server.server_port}",
                            workspace=workspace, client=SimpleNamespace(_token="authored-key"))
                        with restore_bridge(native, run, package) as bridge, native.NamespaceBridge(
                                str(bridge.path), native.Evidence(package / "namespace", "authored-key")) as namespace:
                            canonical = f"/api/workspaces/{workspace}/import"
                            def request(target, expected_status):
                                if access == "direct":
                                    try:
                                        status, _, _ = bridge.forward("POST", target, b"authored-upload", "application/octet-stream")
                                    except ValueError:
                                        status = 403
                                else:
                                    connection = (native.UnixConnection(str(bridge.path)) if access == "unix" else
                                                  http.client.HTTPConnection("127.0.0.1", namespace.server.server_port))
                                    try:
                                        headers = {"Host": "uncede-bridge.invalid"} if access == "unix" else {}
                                        connection.request("POST", target, body=b"authored-upload", headers=headers)
                                        response = connection.getresponse()
                                        status = response.status
                                        response.read()
                                    finally:
                                        connection.close()
                                with self.subTest(target=target, expected_status=expected_status):
                                    self.assertEqual(status, expected_status)
                            for phase in range(3):
                                for suffix in ("?", "?&&", "?"):
                                    request(canonical + suffix, 403)
                                    with self.subTest(phase=phase, suffix=suffix):
                                        self.assertEqual(len(observed), phase)
                                if phase < 2:
                                    request(canonical, 200)
                            request(canonical, 403)
                            self.assertEqual(observed, [(canonical, b"authored-upload")] * 2)
                            self.assertEqual(bridge.import_attempts, 2)
                            self.assertEqual(bridge.documents, {"doc1", "doc2"})
                            self.assertEqual(len(list((package / "host" / "receipts").glob("*-import-attempt.json"))), 2)
                    finally:
                        server.shutdown()
                        server.server_close()
                        thread.join(timeout=3)


if __name__ == "__main__":
    unittest.main()
