"""Execute declared native edit sequences on fresh owned destination copies.

The source API is never contacted. Retained source receipts remain unchanged,
including their provenance assumptions. The product checker interprets them.
"""

from __future__ import annotations

import json
import math
from pathlib import Path
import re
import stat
import time
import urllib.parse

from fault_controls import FaultProxy
from operational_controls import invoke, require
from support import Grist, encoded, independent_state, read_object, read_ref, sha


MAX_OBJECT = 64 * 1024 * 1024
MAX_TOTAL = 128 * 1024 * 1024
MAX_OBJECTS = 2048
FORMULA_INPUTS = [7, -7, 0, -2147483648, 2147483647]


def bounded_bytes(path, limit=MAX_OBJECT):
    metadata = path.lstat()
    require(stat.S_ISREG(metadata.st_mode) and metadata.st_size <= limit,
            "native evidence must be a bounded regular file")
    with path.open("rb") as stream:
        raw = stream.read(limit + 1)
    require(len(raw) <= limit, "native evidence exceeded its byte bound")
    return raw


class BoundedCas:
    """Read each content object once within a shared closure budget."""

    def __init__(self, directory):
        self.directory = Path(directory)
        self.objects = {}
        self.bytes = 0

    def read(self, key):
        require(isinstance(key, str) and re.fullmatch(r"[0-9a-f]{64}", key),
                "invalid native content identity")
        if key not in self.objects:
            remaining = MAX_TOTAL - self.bytes
            require(len(self.objects) < MAX_OBJECTS and remaining > 0,
                    "native evidence closure exceeds aggregate bounds")
            raw = bounded_bytes(self.directory / "objects" / key, min(MAX_OBJECT, remaining))
            require(sha(raw) == key, "native CAS evidence failed integrity validation")
            self.objects[key] = raw
            self.bytes += len(raw)
        return self.objects[key]


def artifact_dependencies(value):
    """Follow content references, excluding fingerprints and rule identities."""
    if not isinstance(value, dict) or value.get("format_version") != 1:
        return []
    keys = [value[name] for name in ("capture", "contract", "plan", "candidate", "parent")
            if isinstance(value.get(name), str)]
    keys.extend(key for finding in value.get("findings", []) for key in finding["evidence"])
    keys.extend(observation["response"]["body"] for observation in value.get("observations", []))
    if value.get("kind") == "destination_probe_trace":
        keys.extend(value["receipts"])
    elif value.get("kind") in ("grist_read", "grist_disposable_edit"):
        keys.append(value["body"])
    return keys


def retain_destination_closure(evidence, directory, label, roots):
    """Retain every reachable candidate, evaluation, probe and response object."""
    cas, pending, edges = BoundedCas(directory), list(roots), {}
    while pending:
        key = pending.pop()
        if key in edges:
            continue
        dependencies = artifact_dependencies(json.loads(cas.read(key)))
        edges[key] = dependencies
        pending.extend(dependencies)
    files = [evidence.write(Path("native-destination-objects") / label / key, raw,
                            "native_destination_cas_object") for key, raw in sorted(cas.objects.items())]
    index = evidence.put("native-" + label + "-object-closure", {
        "roots": roots, "objects": files, "dependencies": edges,
        "distinct_objects": len(cas.objects), "bytes": cas.bytes,
        "scope": "Reachable content-addressed observations. Fingerprints and reviewed rule identities are values, not CAS references."},
        "native_destination_cas_index")
    return [index, *files]


class NativeInputs:
    """Admit one bounded unchanged native capture and its exact frozen traces."""

    def __init__(self, source):
        self.source = Path(source)
        require(self.source.is_dir() and not self.source.is_symlink()
                and not (self.source / "objects").is_symlink(),
                "native source evidence directory is unavailable or indirect")
        self.capture = self.reference("capture")
        self.contract_key = self.reference("contract")
        self.cas = BoundedCas(self.source)
        self.graph, self.capture_graph, self.traces = {}, {}, {}
        self.contract = self.object(self.contract_key, self.capture_graph)
        require(self.contract.get("capture") == self.capture,
                "native contract does not bind this capture")
        key, ancestors = self.capture, set()
        while key is not None:
            require(key not in ancestors and len(ancestors) < 32,
                    "native capture ancestry is cyclic or exceeds bounds")
            ancestors.add(key)
            manifest = self.object(key, self.capture_graph)
            require(manifest.get("format_version") == 1 and manifest.get("origin") == "native",
                    "native controls reject synthetic source evidence")
            require(0 < len(manifest.get("observations", [])) <= 4096,
                    "native capture receipt inventory exceeds bounds")
            for observation in manifest["observations"]:
                self.receipt(observation, self.capture_graph)
            key = manifest.get("parent")
        obligations = self.contract.get("obligations", [])
        require(0 < len(obligations) <= 4096
                and len({o["id"] for o in obligations}) == len(obligations),
                "native contract inventory is missing, duplicate or unbounded")
        indexed = {o["id"]: o for o in obligations}
        references = sorted(self.source.glob("*.ref"))
        require(len(references) <= 128, "native trace reference inventory exceeds bounds")
        for path in references:
            reference = json.loads(bounded_bytes(path, 16384))
            if reference.get("kind") != "source_trace":
                continue
            require(reference.get("format_version") == 1, "invalid source trace reference")
            trace_key = reference.get("digest")
            trace = self.object(trace_key, self.graph)
            require(trace.get("format_version") == 1 and trace.get("origin") == "native"
                    and trace.get("capture") == self.capture,
                    "native trace capture or provenance differs")
            steps, observations = trace.get("steps", []), trace.get("observations", [])
            require(0 < len(steps) <= 128 and len(steps) == len(observations),
                    "native trace lacks bounded per-step receipts")
            obligation = indexed.get(trace.get("obligation"))
            require(obligation and obligation.get("evidence") == "native_trace"
                    and obligation.get("scenario") == {"type": "edit_trace", "steps": steps},
                    "native trace differs from the frozen declared sequence")
            require(trace["obligation"] not in self.traces, "duplicate native trace obligation")
            for step, observation in enumerate(observations):
                require(observation.get("kind") == {"type": "source_trace",
                    "trace": trace["obligation"], "step": step},
                    "native step receipt binding differs")
                self.receipt(observation, self.graph)
            self.traces[trace["obligation"]] = (trace_key, trace)
        required = {o["id"] for o in obligations if o["required"] and o["evidence"] == "native_trace"}
        require(0 < len(self.traces) <= 32 and required <= self.traces.keys(),
                "native source traces do not cover the required declared sequences")
        self.controls = self.select_controls()
        self.assess_args = ["--reference-rename", self.controls["rename_value"]]

    def reference(self, kind):
        value = json.loads(bounded_bytes(self.source / (kind + ".ref"), 16384))
        require(value.get("format_version") == 1 and value.get("kind") == kind,
                "invalid native artifact reference")
        key = value.get("digest")
        require(isinstance(key, str) and re.fullmatch(r"[0-9a-f]{64}", key),
                "invalid native content identity")
        return key

    def object(self, key, graph):
        raw = self.cas.read(key)
        graph[key] = raw
        return json.loads(raw)

    def receipt(self, value, graph):
        require(isinstance(value, dict) and isinstance(value.get("request"), dict)
                and value.get("response", {}).get("status") == 200,
                "native source receipt is missing or unsuccessful")
        self.object(value["response"]["body"], graph)

    def select_controls(self):
        selected = {}
        for label, prefix in (("formula", "edits:"), ("rename", "rename:"), ("reassign", "reassign:")):
            matches = [key for key in self.traces if key.startswith(prefix)]
            require(len(matches) == 1, "native control needs one exact " + label + " sequence")
            selected[label + "_obligation"] = matches[0]
        formula = self.traces[selected["formula_obligation"]][1]["steps"]
        require(len(formula) == 10 and [s["type"] for s in formula] == ["edit", "query"] * 5,
                "native formula sequence differs from the five literal controls")
        edits, queries = [s["edit"] for s in formula[::2]], [s["query"] for s in formula[1::2]]
        require([e.get("value") for e in edits] == FORMULA_INPUTS
                and all(type(e["value"]) is int for e in edits)
                and all(e.get("type") == "set_field" and e["record"] == edits[0]["record"]
                        and e["property"] == edits[0]["property"] for e in edits)
                and all(q == queries[0] for q in queries) and queries[0].get("type") == "field"
                and queries[0]["record"] == edits[0]["record"],
                "native formula input or query bindings differ")
        rename = self.traces[selected["rename_obligation"]][1]["steps"]
        reassign = self.traces[selected["reassign_obligation"]][1]["steps"]
        require(len(rename) == len(reassign) == 2 and rename[0]["type"] == reassign[0]["type"] == "edit"
                and rename[1]["type"] == reassign[1]["type"] == "query",
                "native reference sequences are outside the bounded controls")
        name, reference, reassignment = rename[0]["edit"], rename[1]["query"], reassign[0]["edit"]
        require(name.get("type") == "set_field" and name.get("value") == "South renamed"
                and self.contract.get("inputs") == {"reference_rename": name["value"]}
                and reference.get("type") == "reference" and reassign[1]["query"] == reference
                and reassignment.get("type") == "set_reference" and reassignment["record"] == reference["record"]
                and reassignment["property"] == reference["property"] and reassignment.get("target") is not None
                and reassignment["target"] != name["record"]
                and reassignment["target"]["data_source"] == name["record"]["data_source"],
                "native reference controls lack exact distinct identity and rename bindings")
        snapshot = next((o["id"] for o in self.contract["obligations"]
                         if o["scenario"] == {"type": "snapshot", "query": queries[0]}), None)
        require(snapshot is not None, "native formula snapshot obligation is absent")
        return {**selected, "formula_query": queries[0], "operand": edits[0],
                "formula_snapshot": snapshot, "reference_query": reference,
                "original_customer": name["record"], "alternate_customer": reassignment["target"],
                "customer_title": name["property"], "rename_value": name["value"]}

    def copy_objects(self, directory, graph):
        objects = Path(directory) / "objects"
        objects.mkdir(parents=True, exist_ok=True, mode=0o700)
        require(not objects.is_symlink(), "native destination object store is indirect")
        for key, raw in graph.items():
            target = objects / key
            if target.exists() or target.is_symlink():
                require(bounded_bytes(target) == raw, "native evidence conflicts with destination CAS")
            else:
                with target.open("xb") as stream:
                    stream.write(raw)
                target.chmod(0o600)

    def copy_capture(self, directory):
        directory = Path(directory)
        require(not directory.exists(), "native assessment input must be fresh")
        self.copy_objects(directory, self.capture_graph)
        (directory / "capture.ref").write_bytes(bounded_bytes(self.source / "capture.ref", 16384))

    def copy_traces(self, directory):
        self.copy_objects(directory, self.graph)

    def trace_arguments(self):
        return [argument for key, _ in self.traces.values() for argument in ("--source-trace", key)]

    def retain(self, evidence):
        files = []
        for key, raw in sorted((self.capture_graph | self.graph).items()):
            files.append(evidence.write(Path("native-source-input/objects") / key, raw, "raw_capture"))
        return evidence.put("native-source-input-index", {"capture": self.capture,
            "contract": self.contract_key, "traces": {o: key for o, (key, _) in self.traces.items()},
            "source_origin": "native", "source_api_access": False, "objects": files,
            "provenance_boundary": "Collector provenance is a retained trusted assertion. CAS integrity and exact declared sequences are validated locally; native service authentication is not independently proved by this benchmark."},
            "native_source_trace")


def cell(candidate, record, prop):
    tables = [t for t in candidate["tables"] if t["source_data_source"] == record["data_source"]]
    require(len(tables) == 1, "native table correspondence is ambiguous")
    table = tables[0]
    rows = [r["destination_row"] for r in table["rows"] if r["source_record"] == record["id"]]
    columns = [p["destination_column"] for p in table["properties"]
               if p["source_property"] == prop and p["disposition"] == {"type": "native"}]
    require(len(rows) == len(columns) == 1, "native cell correspondence is ambiguous")
    return table["destination_table"], rows[0], columns[0]


class NativeTraceProxy(FaultProxy):
    """Record two newly created owned documents without rewriting native replies."""

    def __init__(self, client, evidence):
        super().__init__(client, evidence, "row-response")
        self.documents, self.aliases, self.edits = set(), set(), []
        self.observed_edits = []

    def admit(self, method, target):
        parsed = urllib.parse.urlsplit(target)
        require(target.startswith("/") and not target.startswith("//") and "%" not in target
                and not parsed.scheme and not parsed.netloc and not parsed.fragment,
                "native trace proxy requires literal origin-form paths")
        workspace = f"/api/workspaces/{self.client.workspace}"
        if method == "GET" and parsed.path in {"/api/profile/user", workspace, workspace + "/access"} and not parsed.query:
            return
        if method == "POST" and parsed.path == workspace + "/docs" and not parsed.query:
            require(len(self.documents) < 2, "native trace pair refuses a third document creation")
            return
        if method == "GET" and parsed.path in {"/api/docs/" + alias for alias in self.aliases} and not parsed.query:
            return
        match = re.fullmatch(r"/api/docs/([A-Za-z0-9_-]+)(.*)", parsed.path)
        require(match and match[1] in self.documents, "native trace proxy rejected an unowned document")
        suffix, query = match[2], urllib.parse.parse_qsl(parsed.query, keep_blank_values=True)
        if method == "GET" and ((suffix in {"", "/access", "/states", "/tables"} and not query)
                or (re.fullmatch(r"/tables/[A-Za-z0-9_]+/(columns|records)", suffix)
                    and query in ([], [("hidden", "true")]))):
            return
        if ((method == "POST" and suffix == "/apply")
                or (method == "PATCH" and re.fullmatch(r"/tables/[A-Za-z0-9_]+/records", suffix))) and not query:
            return
        raise ValueError("native trace proxy rejected an unadmitted method or path")

    def forward(self, method, target, body):
        with self.lock:
            self.admit(method, target)
            parsed = urllib.parse.urlsplit(target)
            creation = method == "POST" and parsed.path == f"/api/workspaces/{self.client.workspace}/docs"
            if creation:
                alias = body.get("urlId") if isinstance(body, dict) else None
                require(isinstance(alias, str) and re.fullmatch(r"[A-Za-z0-9_-]+", alias),
                        "native trace create requires a bounded durable alias")
                self.aliases.add(alias)
            before = len(self.evidence.entries)
            response = self.client.request(method, *parsed.path.strip("/").split("/"), payload=body,
                query=urllib.parse.parse_qsl(parsed.query, keep_blank_values=True) or None)
            native = self.evidence.entries[before:].copy()
            if creation:
                require(isinstance(response, str) and re.fullmatch(r"[A-Za-z0-9_-]+", response),
                        "native trace create returned an unsafe identity")
                self.client.register(response)
                self.documents.add(response)
                self.document = response
            receipt = self.evidence.put("native-trace-forward", {"method": method,
                "path": target, "request": body, "native_response": response, "native_receipts": native,
                "wire_boundary": "Native JSON is decoded and re-encoded without content substitution"},
                "destination_request_log")
            self.receipts.append(receipt)
            if method == "PATCH" and body in self.observed_edits:
                document = parsed.path.split("/")[3]
                snapshot = self.client.snapshot(document)
                self.edits.append({"document": document, "path": target, "request": body,
                                   "snapshot": snapshot, "receipt": receipt})
            return response, False

    def __enter__(self):
        super().__enter__()
        handler = self.server.RequestHandlerClass
        self.server.RequestHandlerClass = type("NativeTraceHandler", (handler,), {"do_PATCH": handler.do_POST})
        return self


def probe_receipt(directory, finding, source_trace, steps, *, changed=False, negative=False):
    if not negative:
        require(source_trace in finding["evidence"], "native finding omitted its original source trace")
    artifacts = [(key, read_object(directory, key)) for key in finding["evidence"]]
    probes = [(key, value) for key, value in artifacts
              if isinstance(value, dict) and value.get("kind") == "destination_probe_trace"]
    require(len(probes) == 1, "native finding lacks exactly one executed destination trace")
    key, value = probes[0]
    expected = "reference_representation_counterexample" if negative else "admitted_native_source_trace"
    comparison_result = (value.get("counterexample") is None if negative
                         else bool(value.get("counterexample")) == changed)
    require(value.get("comparison") == expected and value.get("steps") == steps
            and comparison_result
            and len(value.get("queries", [])) == sum(s["type"] == "query" for s in steps)
            and all(value.get(name) is None for name in ("run_error", "restoration_error", "validation_error"))
            and value.get("forward_writes", 0) > 0 and value.get("restoration_writes", 0) > 0,
            "native destination sequence was not executed and restored under the declared comparison")
    return key, value


def numeric_query_values(receipt):
    values = [q["actual"] for q in receipt["queries"]]
    require(all(type(v) in {int, float} and math.isfinite(v) for v in values),
            "native formula output is not numeric and finite")
    return values


def create_pair(run, inputs, client, proxy, label):
    pair = []
    for side in ("candidate", "probe"):
        root = run.root / "native-traces" / label / side
        capture, directory = root / "capture", root / "run"
        inputs.copy_capture(capture)
        assessment = invoke(run, label + "-" + side + "-assess", ["assess", "--capture", capture,
            "--out", directory, *inputs.assess_args], proxy.url)
        require(assessment["code"] == 0, "native pair assessment failed")
        require(json.loads(bounded_bytes(directory / "contract.ref", 16384))["digest"] == inputs.contract_key,
                "native pair re-freezing changed the declared contract")
        migration = invoke(run, label + "-" + side + "-migrate", ["migrate", "--run", directory,
            "--grist-url", proxy.url, "--workspace", run.workspace], proxy.url)
        require(migration["code"] in {0, 2}, "native pair migration failed")
        candidate = read_ref(directory, "candidate")
        document = candidate["destination"]["document_id"]
        require(document in proxy.documents and candidate["capture"] == inputs.capture
                and candidate["contract"] == inputs.contract_key,
                "native candidate differs from its owned source dependencies")
        inputs.copy_traces(directory)
        run.created.append(document)
        pair.append((directory, candidate, client.snapshot(document)))
    require(pair[0][1]["tables"] == pair[1][1]["tables"], "native pair correspondence differs")
    require(pair[0][2]["tables"] == pair[1][2]["tables"], "native pair initial contents differ")
    return pair


def evaluate_pair(run, inputs, client, proxy, pair, label):
    directory, candidate, before = pair[0]
    probe = pair[1][1]["destination"]["document_id"]
    start = len(proxy.edits)
    result = invoke(run, label + "-check", ["check", "--run", directory,
        *inputs.trace_arguments(), "--probe-copy", probe], proxy.url)
    require(result["code"] in {0, 2} and isinstance(result["result"], dict), "native checker failed")
    report = result["result"]["result"]
    require(report == read_object(directory, result["result"]["evaluation"])
            and report["capture"] == inputs.capture and report["contract"] == inputs.contract_key
            and report["source_origin"] == "native" and report["destination"] == candidate["destination"],
            "native report CAS or dependency binding differs")
    findings = {f["obligation"]: f for f in report["findings"]}
    require(len(findings) == len(report["findings"])
            and findings.keys() == {o["id"] for o in inputs.contract["obligations"]},
            "native finding inventory differs")
    after = client.snapshot(candidate["destination"]["document_id"])
    restored = client.snapshot(probe)
    require(before["tables"] == after["tables"] == restored["tables"],
            "native candidate or disposable copy contents were not restored")
    executed = {"source_origin": "native", "source_api_access": False, "candidate": candidate,
        "evaluation": result["result"]["evaluation"], "report": report,
        "before": before, "after": after, "restored_probe": restored,
        "edit_observations": proxy.edits[start:]}
    receipt = run.evidence.put("native-" + label + "-execution", executed, "native_destination_trace")
    candidate_key = json.loads(bounded_bytes(directory / "candidate.ref", 16384))["digest"]
    closure = retain_destination_closure(run.evidence, directory, label,
                                        [candidate_key, result["result"]["evaluation"]])
    return findings, proxy.edits[start:], [result["receipt"], receipt, *closure]


def state_after_edit(edits, expected):
    matching = [item for item in edits if item["request"] == expected]
    require(len(matching) == 1, "native sequence lacks one independently observed declared edit")
    return independent_state(matching[0]["snapshot"])[0]


def collect_healthy(run, inputs, client, source):
    with NativeTraceProxy(client, run.evidence) as proxy:
        pair = create_pair(run, inputs, client, proxy, "healthy")
        candidate = pair[0][1]
        for label in ("rename", "reassign"):
            edit = inputs.traces[inputs.controls[label + "_obligation"]][1]["steps"][0]["edit"]
            _, row, column = cell(candidate, edit["record"], edit["property"])
            value = (edit["value"] if label == "rename"
                     else cell(candidate, edit["target"], inputs.controls["customer_title"])[1])
            proxy.observed_edits.append({"records": [{"id": row, "fields": {column: value}}]})
        findings, edits, receipts = evaluate_pair(run, inputs, client, proxy, pair, "healthy")
        require(all(findings[o["id"]]["status"] == "matched"
                    for o in inputs.contract["obligations"] if o["required"]),
                "native healthy positive control did not match every required obligation")
        controls, candidate = inputs.controls, pair[0][1]
        for label, case, finding_label in (("rename", "P02", "reference_after_rename"),
                                           ("reassign", "P03", "reference_after_reassignment")):
            obligation = controls[label + "_obligation"]
            trace_key, trace = inputs.traces[obligation]
            key, native = probe_receipt(pair[0][0], findings[obligation], trace_key, trace["steps"])
            edit = trace["steps"][0]["edit"]
            table, row, column = cell(candidate, edit["record"], edit["property"])
            value = edit["value"] if label == "rename" else cell(candidate, edit["target"], controls["customer_title"])[1]
            state = state_after_edit(edits, {"records": [{"id": row, "fields": {column: value}}]})
            proof = run.evidence.put("native-" + case + "-probe", {"artifact": key, "trace": native,
                "source_trace": trace_key, "state": state}, "native_destination_trace")
            run.set_case(case, {"state": state, "findings": {finding_label: findings[obligation]["status"]}},
                         [source, proof, *receipts])
        obligation = controls["formula_obligation"]
        trace_key, trace = inputs.traces[obligation]
        key, native = probe_receipt(pair[0][0], findings[obligation], trace_key, trace["steps"])
        values = numeric_query_values(native)
        proof = run.evidence.put("native-P04-probe", {"artifact": key, "trace": native,
            "source_trace": trace_key}, "native_destination_trace")
        run.set_case("P04", {"state": {"formula_results": values},
            "findings": {"formula_edits": findings[obligation]["status"]}}, [source, proof, *receipts])


def collect_mutant(run, inputs, client, source, case):
    label = {"M03": "display-text", "M04": "constant-six", "M05": "plus-three"}[case]
    with NativeTraceProxy(client, run.evidence) as proxy:
        pair = create_pair(run, inputs, client, proxy, label)
        controls = inputs.controls
        changes = []
        for index, (directory, candidate, before) in enumerate(pair):
            document = candidate["destination"]["document_id"]
            query = controls["reference_query"] if case == "M03" else controls["formula_query"]
            table, row, column = cell(candidate, query["record"], query["property"])
            if case == "M03":
                client.column(document, table, column, {"type": "Text", "isFormula": False, "formula": ""})
                client.cell(document, table, row, column, "Acme")
            else:
                operand = controls["operand"]
                operand_column = cell(candidate, operand["record"], operand["property"])[2]
                formula = "6" if case == "M04" else "$" + operand_column + " + 3"
                client.column(document, table, column, {"type": "Numeric", "isFormula": True, "formula": formula})
            after = client.snapshot(document)
            changes.append({"document": document, "before": before, "after": after})
            pair[index] = (directory, candidate, after)
        mutation = run.evidence.put("native-" + case + "-mutation", {
            "mechanism": label, "actual_native_mutations": changes,
            "candidate_mapping_changed": False, "source_evidence_changed": False}, "mutant_manifest")
        findings, edits, receipts = evaluate_pair(run, inputs, client, proxy, pair, label)
        obligation = controls["rename_obligation" if case == "M03" else "formula_obligation"]
        trace_key, trace = inputs.traces[obligation]
        key, native = probe_receipt(pair[0][0], findings[obligation], trace_key, trace["steps"],
                                    changed=True, negative=case == "M03")
        if case == "M03":
            require(native.get("edit_observations") and native["edit_observations"][0]["actual"] == "South renamed"
                    and native["queries"][0]["actual"] == "Acme",
                    "display-text loss lacks actual post-rename target and query observations")
            observations = {"findings": {"reference_after_rename": findings[obligation]["status"]}}
        else:
            require(native["queries"][0]["actual"] == (6 if case == "M04" else 10),
                    "actual mutant result after Estimate=7 differs from the declared mechanism")
            observations = {"findings": {"formula_snapshot": findings[controls["formula_snapshot"]]["status"],
                                         "formula_edits": findings[obligation]["status"]}}
        proof = run.evidence.put("native-" + case + "-probe", {"artifact": key,
            "trace": native, "source_trace": trace_key, "edit_observations": edits}, "native_destination_trace")
        run.set_case(case, observations, [source, mutation, proof, *receipts])


def execute(run, _fixture=None):
    source_run = getattr(run, "native_source_run", None)
    if run.name != "uncede" or run.client is None or source_run is None:
        return
    started = time.perf_counter_ns()
    campaigns = []
    try:
        inputs = NativeInputs(source_run)
        source = inputs.retain(run.evidence)
        run.retained_native_source_evidence = True
        for cases, collect in ((["P02", "P03", "P04"], lambda: collect_healthy(run, inputs, client, source)),
                               *[([case], lambda case=case: collect_mutant(run, inputs, client, source, case))
                                 for case in ("M03", "M04", "M05")]):
            start = len(run.evidence.entries)
            campaign_started = time.perf_counter_ns()
            client = Grist(run.grist_url, run.client._token, run.workspace, run.evidence)
            try:
                client.preflight()
                collect()
            except Exception as error:
                message = run.evidence.safe(str(error))
                receipt = run.evidence.put("native-trace-case-error", {"cases": cases, "error": message}, "runner_error")
                for case in cases:
                    run.rows[case] = {"id": case, "status": "failed", "observations": {},
                        "evidence": run.evidence.entries[start:] or [receipt], "errors": [message], "elapsed_ns": 0}
            finally:
                run.created = sorted(set(run.created) | client.owned)
                run.client.owned.update(client.owned)
                campaign = {"cases": cases, "http_requests_by_separate_observer": client.requests,
                    "http_errors_by_separate_observer": client.errors, "request_limit": 2000,
                    "created_documents": sorted(client.owned),
                    "elapsed_ns": time.perf_counter_ns() - campaign_started}
                campaigns.append(campaign)
                run.evidence.put("native-pair-measurements", campaign, "raw_measurements")
    except Exception as error:
        run.evidence.put("native-trace-admission-error", {"error": run.evidence.safe(str(error))}, "runner_error")
    finally:
        run.experiments.append({"name": "retained-native-source-campaign",
            "http_requests_by_separate_observers": sum(c["http_requests_by_separate_observer"] for c in campaigns),
            "http_errors_by_separate_observers": sum(c["http_errors_by_separate_observer"] for c in campaigns),
            "pair_campaigns": campaigns, "request_limit_per_pair": 2000,
            "source_api_access": False,
            "elapsed_ns": time.perf_counter_ns() - started})
