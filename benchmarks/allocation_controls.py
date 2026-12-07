"""Observe a real alternate compiler allocation with unchanged logical identities."""

from __future__ import annotations

import time

from operational_controls import OperationalProxy, invoke, prepare, raw_variant
from support import SOURCE_CUSTOMERS, SOURCE_NORTH, SOURCE_SOUTH, independent_state, read_ref


def allocation(snapshot):
    state, bindings = independent_state(snapshot)
    customers = bindings["customers_by_code"]
    if set(customers) != {"north", "south"}:
        raise ValueError("allocation proof needs exactly the two independent customer codes")
    reference = bindings["task"]["fields"][bindings["task_columns"]["Customer"]["id"]]
    return state, {code: customers[code]["id"] for code in sorted(customers)}, reference


def compare_allocations(before, after):
    old_state, old_ids, old_reference = allocation(before)
    state, ids, reference = allocation(after)
    if old_ids == ids or set(old_ids.values()) != set(ids.values()):
        raise ValueError("alternative allocation did not permute actual customer row IDs")
    if any(old_ids[code] == ids[code] for code in old_ids):
        raise ValueError("every customer must have a different native row allocation")
    if old_reference != old_ids["south"] or reference != ids["south"] or old_reference == reference:
        raise ValueError("actual native task reference did not follow the changed allocation")
    if state != old_state:
        raise ValueError("alternative allocation changed independently observed logical state")
    return state, {"before_customer_ids": old_ids, "after_customer_ids": ids,
                   "before_native_reference": old_reference, "after_native_reference": reference}


def collect(run, fixture):
    directory = run.root / "allocation-controls/P05"
    base_candidate = read_ref(run.run_directory, "candidate")
    before = run.client.snapshot(base_candidate["destination"]["document_id"])
    path = prepare(fixture, directory / "input", "source-order")
    raw = raw_variant(run, path, "allocation-source-order")
    _, imported, _ = run.cli_run("P05-allocation-import", ["capture", "import", path,
        "--out", directory / "capture"])
    _, assessed, _ = run.cli_run("P05-allocation-assess", ["assess", "--capture", directory / "capture",
        "--out", directory / "run", "--destination-row-order", "reverse-source-id"])
    with OperationalProxy(run.client, run.evidence, "record", directory / "run") as proxy:
        result = invoke(run, "P05-alternate-allocation", ["migrate", "--run", directory / "run",
            "--grist-url", proxy.url, "--workspace", run.workspace], proxy.url)
        if result["code"] not in {0, 2} or proxy.document is None:
            raise ValueError("compiler did not complete the bound alternate allocation")
        run.created.append(proxy.document)
        after = run.client.snapshot(proxy.document)
        state, permutation = compare_allocations(before, after)
        candidate = read_ref(directory / "run", "candidate")
        source_rows = next(item["rows"] for item in candidate["tables"]
                           if item["source_data_source"] == SOURCE_CUSTOMERS)
        mapped = {item["source_record"]: item["destination_row"] for item in source_rows}
        if mapped != {SOURCE_NORTH: permutation["after_customer_ids"]["north"],
                      SOURCE_SOUTH: permutation["after_customer_ids"]["south"]}:
            raise ValueError("candidate row correspondence differs from actual native allocation")
        finding = run.finding(result["result"], "identity:" + SOURCE_CUSTOMERS)
        receipt = run.evidence.put("P05-alternate-native-allocation", {
            "before": before, "after": after, "permutation": permutation,
            "candidate": candidate, "adapted_state": state,
            "source_origin": "synthetic", "native_source_snapshot": False,
            "allocation_policy": "reverse_source_id",
            "scope": "Compiler-generated plan, native writes and candidate mapping use the bound alternate allocation. Raw source enumeration is separately reversed. No row-ID or candidate substitution occurs in the transport.",
        }, "native_destination_snapshot")
    return {"state": state, "findings": {"identity": finding} if finding is not None else {}}, [
        raw, imported, assessed, result["receipt"], receipt] + proxy.receipts


def execute(run, fixture):
    if run.name != "uncede" or run.client is None:
        return
    began, start = time.perf_counter_ns(), len(run.evidence.entries)
    try:
        observations, receipts = collect(run, fixture)
        run.set_case("P05", observations, receipts, time.perf_counter_ns() - began)
    except Exception as error:
        message = run.evidence.safe(str(error))
        receipt = run.evidence.put("P05-allocation-error", {"error": message}, "runner_error")
        run.created = sorted(set(run.created) | run.client.owned)
        run.rows["P05"] = {"id": "P05", "status": "failed", "observations": {},
            "evidence": run.evidence.entries[start:] or [receipt],
            "elapsed_ns": time.perf_counter_ns() - began, "errors": [message]}
