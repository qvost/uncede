"""Pinned processes and exact owned destination execution for the v1 runner."""

from __future__ import annotations

import copy
import contextlib
import json
import os
from pathlib import Path
import re
import subprocess
import socket
import time
import urllib.parse
import urllib.error
import urllib.request

from evidence_integrity import BoundedCas, bounded_bytes
from inputs import put_object, read_reference
from native_campaign import Evaluation, StaleEvaluation
from native_trace_controls import NativeTraceProxy, cell
from protocol import require
from support import ROOT, file_sha, read_object, sha


def pinned_command(run, label, binary, digest, arguments, *, endpoint=None, timeout=180):
    """Retain timeouts and actual arguments without retaining credential values."""
    binary = Path(binary)
    require(file_sha(binary) == digest, "pinned executable changed before execution")
    environment = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "LANG": "C.UTF-8"}
    if endpoint is not None:
        environment.update(GRIST_URL=endpoint, GRIST_API_KEY=run.client._token)
    argv = [str(binary), *map(str, arguments)]
    run.evidence.put(label + "-started", {"argv": argv, "executable_sha256": digest,
        "environment_names": sorted(environment), "source_api_access": False,
        "started_ms": time.time_ns() // 1_000_000}, "command_started")
    began = time.perf_counter_ns()
    timed_out = False
    try:
        process = subprocess.run(argv, cwd=ROOT, env=environment, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout, check=False)
        stdout, stderr, code = process.stdout, process.stderr, process.returncode
    except subprocess.TimeoutExpired as error:
        stdout, stderr, code = error.stdout or b"", error.stderr or b"", None
        timed_out = True
    run.command_count += 1
    require(len(stdout) <= 16 * 1024 * 1024 and len(stderr) <= 1024 * 1024,
            "pinned command output exceeded its retained bound")
    try:
        parsed = json.loads(stdout)
    except (ValueError, UnicodeError):
        parsed = None
    elapsed = time.perf_counter_ns() - began
    receipt = run.evidence.put(label, {"argv": argv, "executable_sha256": digest,
        "returncode": code, "stdout": stdout.decode(errors="replace"),
        "stderr": stderr.decode(errors="replace"), "parsed": parsed,
        "elapsed_ns": elapsed, "timed_out": timed_out, "environment_names": sorted(environment),
        "source_api_access": False}, "candidate_report")
    run.timing.append({"phase": label, "elapsed_ns": elapsed, "returncode": code,
                       "timed_out": timed_out})
    require(file_sha(binary) == digest, "pinned executable changed during execution")
    require(not timed_out, "pinned command timed out; failed evidence retained")
    return {"code": code, "result": parsed, "receipt": receipt,
            "stderr": stderr.decode(errors="replace")}


def copy_closure(source, destination, roots):
    cas = BoundedCas(source)
    for key in cas.closure(roots):
        path = Path(destination) / "objects" / key
        raw = cas.read(key)
        path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        if path.exists():
            require(bounded_bytes(path) == raw, "paired CAS object conflicts")
        else:
            with path.open("xb") as stream:
                stream.write(raw)
            path.chmod(0o600)


class TypedProxy(NativeTraceProxy):
    """Admit typed records only for this pair. Optional substitutions stay synthetic."""

    def __init__(self, client, evidence):
        super().__init__(client, evidence)
        self.raw_cell = None
        self.substitutions = []
        self.forwarded_requests = 0

    def admit(self, method, target):
        parsed = urllib.parse.urlsplit(target)
        match = re.fullmatch(r"/api/docs/([A-Za-z0-9_-]+)/tables/[A-Za-z0-9_]+/records", parsed.path)
        if (method == "GET" and target.startswith("/") and not target.startswith("//")
                and "%" not in target and not parsed.scheme and not parsed.netloc and not parsed.fragment
                and match and match[1] in self.documents
                and sorted(urllib.parse.parse_qsl(parsed.query, keep_blank_values=True))
                    in ([("cellFormat", "typed")], [("cellFormat", "typed"), ("hidden", "true")])):
            return
        return super().admit(method, target)

    def forward(self, method, target, body):
        response, fault = super().forward(method, target, body)
        self.forwarded_requests += 1
        if self.raw_cell is None:
            return response, fault
        parsed = urllib.parse.urlsplit(target)
        table, row_id, column, raw = self.raw_cell
        paths = {f"/api/docs/{d}/tables/{table}/records" for d in self.documents}
        if method != "GET" or parsed.path not in paths or ("cellFormat", "typed") not in urllib.parse.parse_qsl(parsed.query):
            return response, fault
        authored = copy.deepcopy(response)
        rows = [r for r in authored["records"] if r["id"] == row_id]
        require(len(rows) == 1, "authored raw-response target is absent or ambiguous")
        native = copy.deepcopy(rows[0]["fields"][column])
        rows[0]["fields"][column] = copy.deepcopy(raw)
        receipt = self.evidence.put("authored-raw-response", {"path": target, "row": row_id,
            "column": column, "actual_native_value": native, "authored_value": raw,
            "channel": "synthetic", "native_wire_value_claimed": False}, "synthetic_response_control")
        self.substitutions.append(receipt)
        return authored, fault

    def binary(self, handler):
        """Forward bounded SQLite backup and exact multipart restore bytes."""
        began = time.perf_counter_ns()
        try:
            with self.lock:
                require(handler.headers.get("Host") == f"127.0.0.1:{self.server.server_port}"
                        and not handler.headers.get("Transfer-Encoding"), "binary proxy host or framing differs")
                path, method = handler.path, handler.command
                download = method == "GET" and path in {f"/api/docs/{d}/download" for d in self.documents}
                upload = method == "POST" and path == f"/api/workspaces/{self.client.workspace}/import"
                require(download or upload and len(self.documents) < 2,
                        "binary proxy rejected unowned download or excess import")
                length = int(handler.headers.get("Content-Length", "0"))
                require(0 <= length <= 64 * 1024 * 1024, "binary request exceeds retained bound")
                payload = handler.rfile.read(length) if length else None
                require(len(payload or b"") == length and (not download or payload is None),
                        "binary request is truncated or has an unexpected body")
                content_type = handler.headers.get("Content-Type", "")
                if upload:
                    match = re.fullmatch(r"multipart/form-data; boundary=(uncede[0-9a-f]{32})", content_type)
                    require(match is not None, "restore has unexpected multipart framing")
                    boundary = match[1]
                    prefix = (f'--{boundary}\r\nContent-Disposition: form-data; name="upload"; filename="restored.grist"\r\n'
                              'Content-Type: application/octet-stream\r\n\r\n').encode()
                    suffix = f"\r\n--{boundary}--\r\n".encode()
                    require(payload.startswith(prefix + b"SQLite format 3\0") and payload.endswith(suffix),
                            "restore is not one native SQLite upload")
                require(self.client.requests < 2000, "binary transport request cap exhausted")
                self.client.requests += 1
                self.forwarded_requests += 1
                request = urllib.request.Request(self.client.base + path, method=method, data=payload,
                    headers={"Authorization": "Bearer " + self.client._token,
                             "Content-Type": content_type or "application/json"})
                try:
                    response = self.client.opener.open(request, timeout=300)
                except urllib.error.HTTPError as error:
                    response = error
                with response:
                    status, raw = response.status, response.read(64 * 1024 * 1024 + 1)
                    response_type = response.headers.get("Content-Type", "application/octet-stream")
                require(len(raw) <= 64 * 1024 * 1024, "binary response exceeds retained bound")
                self.client.errors += int(not 200 <= status < 300)
                retained = self.evidence.write(Path("binary") / f"{self.evidence.counter + 1:05d}-response.bin",
                                               raw, "native_binary_response")
                request_file = (self.evidence.write(Path("binary") / f"{self.evidence.counter + 1:05d}-request.bin",
                                                   payload, "native_binary_request") if payload else None)
                receipt = self.evidence.put("native-binary-forward", {"method": method, "path": path,
                    "status": status, "response": retained, "request": request_file,
                    "request_sha256": sha(payload) if payload else None, "response_sha256": sha(raw),
                    "content_type": content_type, "elapsed_ns": time.perf_counter_ns() - began}, "destination_request_log")
                self.receipts.append(receipt)
                if upload and 200 <= status < 300:
                    document = json.loads(raw)["id"]
                    require(isinstance(document, str) and re.fullmatch(r"[A-Za-z0-9_-]+", document)
                            and document not in self.documents, "restore returned an unsafe or duplicate identity")
                    self.documents.add(document)
                    self.client.register(document)
                handler.send_response(status)
                handler.send_header("Content-Type", response_type)
                handler.send_header("Content-Length", str(len(raw)))
                handler.send_header("Connection", "close")
                handler.end_headers()
                handler.wfile.write(raw)
        except Exception as error:
            self.evidence.put("binary-proxy-failed", {"path": handler.path,
                "error": str(error), "error_type": type(error).__name__}, "runner_error")
        finally:
            handler.close_connection = True
            with contextlib.suppress(OSError):
                handler.connection.shutdown(socket.SHUT_RDWR)
            handler.connection.close()

    def __enter__(self):
        super().__enter__()
        previous, owner = self.server.RequestHandlerClass, self
        def dispatch(handler):
            path = urllib.parse.urlsplit(handler.path).path
            if path.endswith("/download") or path == f"/api/workspaces/{owner.client.workspace}/import":
                return owner.binary(handler)
            return previous.dispatch(handler)
        self.server.RequestHandlerClass = type("V1TypedHandler", (previous,), {"dispatch": dispatch})
        return self


class PhysicalEvaluation:
    def execute(self, campaign):
        run, directory = campaign.run, campaign.original.directory
        candidate = read_reference(directory, "candidate")
        probe = read_reference(campaign.probe.directory, "candidate")
        copy_closure(campaign.probe.directory, directory, [probe])
        result = pinned_command(run, campaign.label + "-physical", run.checker,
            run.checker_digest, ["--store", directory, "--capture", campaign.inputs.capture,
                "--candidate", candidate, "--contract", campaign.inputs.contract_key,
                *campaign.inputs.trace_arguments(), "--probe-copy", campaign.probe.document],
            endpoint=campaign.endpoint, timeout=600)
        require(result["code"] in {0, 2} and isinstance(result["result"], dict),
                "physical checker failed; retained receipt has no passing interpretation")
        output = result["result"]
        require(read_object(directory, output["evaluation"]) == output["result"],
                "physical stdout report differs from retained CAS report")
        return Evaluation({"evaluation": (output["evaluation"], output["result"])},
            [probe, output["evaluation"]], [result["receipt"]],
            {"physical_receipt": result["receipt"]["path"], "probe_candidate": probe})


class StalePhysicalEvaluation:
    def __init__(self, obligation):
        self.obligation = obligation

    def execute(self, campaign):
        physical = PhysicalEvaluation().execute(campaign)
        stale = StaleEvaluation(campaign.run.stale, campaign.run.stale_digest,
                                self.obligation).execute(campaign)
        positive, rejected = stale.reports["positive"], stale.reports["stale"]
        probe = physical.details["probe_candidate"]
        state = stale.details["driver"]["state_binding"]
        reports = {"evaluation": rejected, "physical": physical.reports["evaluation"],
                   "positive": positive}
        return Evaluation(reports, [probe, *[key for key, _ in reports.values()], state],
            [*physical.receipts, *stale.receipts], {**physical.details, **stale.details,
                                                   "state_binding": state})


def substitute_raw(value, *, target, row):
    if isinstance(value, list):
        return [substitute_raw(v, target=target, row=row) for v in value]
    return {"$target": target, "$row": row}.get(value, value) if isinstance(value, str) else value


def mutate_pair(campaign, source, case):
    record, prop = source.address(case["cell"])
    def change(candidate):
        table, row, column = cell(candidate, record, prop["id"])
        document = candidate["destination"]["document_id"]
        operation = case["operation"]
        if operation in {"wrong_identity", "truncate", "scalar_ref", "text_list", "wrong_table"}:
            target_source = prop["relation"]["data_source_id"]
            target_table = next(t for t in candidate["tables"] if t["source_data_source"] == target_source)
            target_name = target_table["destination_table"]
            mapped = {r["source_record"]: r["destination_row"] for r in target_table["rows"]}
            members = source.relations[(record["id"], prop["id"])]
            ids = [mapped[r] for r in members]
            if operation == "wrong_identity":
                campaign.client.cell(document, table, row, column,
                    ["L", mapped[source.fixture["pages"][case["target"]]["id"]]])
            elif operation == "truncate":
                campaign.client.cell(document, table, row, column, ["L", *ids[:-1]])
            else:
                kind = {"scalar_ref": "Ref:" + target_name,
                        "text_list": "Text", "wrong_table": "RefList:" + table}[operation]
                campaign.client.column(document, table, column,
                    {"type": kind, "isFormula": False, "formula": ""})
                value = (ids[0] if ids else 0) if operation == "scalar_ref" else ("Acme, Acme" if ids else "")
                campaign.client.cell(document, table, row, column, None if operation == "wrong_table" else value)
        elif operation == "frozen_formula":
            captured = source.fields[record["id"]][prop["name"]]["formula"]["number"]
            campaign.client.column(document, table, column,
                {"type": "Numeric", "isFormula": False, "formula": ""})
            campaign.client.cell(document, table, row, column, captured)
        else:
            raise ValueError("unknown genuine destination mutation")
    return campaign.mutate(case["operation"], change)
