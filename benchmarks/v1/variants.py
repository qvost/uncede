"""Disclosed missing-evidence controls, sealed before destination candidates exist."""

from __future__ import annotations

import copy
from pathlib import Path

from evidence_integrity import BoundedCas
from execution import copy_closure
from inputs import put_candidate_manifest, put_capture_manifest, put_object, read_reference
from protocol import require, write_once


def make_variant(run, source, case):
    if case["operation"] == "missing_trace":
        key = next(iter(source.expected(case)))
        return source.without_trace(key)
    directory = run.root / "input-variants" / case["id"]
    source.copy_objects(directory, source.graph)
    captured = copy.deepcopy(source.captured)
    captured.update(origin="synthetic", parent=source.capture)
    captured["assumptions"].append("Authored missing-evidence control " + case["id"]
        + ". Retained parent is the unchanged native capture; this view is not a native response.")
    record, prop = source.address(case["cell"])
    operation = case["operation"]
    observations = captured["observations"]
    changed = 0
    if operation == "incomplete_pagination":
        pages = [r for r in observations if r["kind"]["type"] == "property"
                 and r["kind"]["page"] == record["id"] and r["kind"]["property"] == prop["id"]]
        pages.sort(key=lambda r: r["enumeration"]["ordinal"])
        require(len(pages) >= 2, "missing-pagination control has no native terminal page")
        observations.remove(pages[-1])
        pages[-2]["enumeration"]["next_receipt"] = None
        changed = 1
    elif operation == "linked_visibility":
        target = prop["relation"]["data_source_id"]
        before = len(observations)
        observations[:] = [r for r in observations if r["kind"].get("data_source") != target]
        changed = before - len(observations)
    elif operation in {"request_incomplete", "unobserved_property"}:
        for receipt in observations:
            kind = receipt["kind"]
            body = source.object(receipt["response"]["body"])
            if (operation == "request_incomplete" and kind["type"] == "property"
                    and kind["page"] == record["id"] and kind["property"] == prop["id"]):
                body["request_status"] = {"type": "incomplete"}
            elif operation == "unobserved_property" and kind["type"] == "rows":
                affected = [r for r in body["results"] if r["id"] == record["id"]]
                if not affected:
                    continue
                del affected[0]["properties"][prop["name"]]
            else:
                continue
            receipt["response"]["body"] = put_object(directory, body)
            receipt["transformations"].append("Authored missing-evidence control, not native wire content")
            changed += 1
    else:
        raise ValueError("unknown source evidence control")
    require(changed > 0, "missing-evidence control did not alter any source observation")
    capture = put_capture_manifest(directory, captured)
    write_once(directory / "capture.ref", {"format_version": 1, "kind": "capture", "digest": capture})
    assessed_dir = directory / "assessment"
    assessed = run.invoke(case["id"] + "-variant-assess", ["assess", "--capture", directory,
                          "--out", assessed_dir, *source.assess_args], run.grist_url)
    require(assessed["code"] in {0, 3}, "missing-evidence contract could not be frozen")
    contract = read_reference(assessed_dir, "contract")
    copy_closure(assessed_dir, directory, [contract])
    variant = copy.copy(source)
    variant.source, variant.capture, variant.contract_key = directory, capture, contract
    variant.cas = BoundedCas(directory)
    variant.graph = variant.cas.closure([capture, contract])
    variant.capture_graph = variant.graph
    variant.captured, variant.contract = variant.object(capture), variant.object(contract)
    variant.traces, variant.origin = {}, "synthetic"
    return variant


def bind_checking_view(campaign, variant, case):
    """Inspect a healthy native destination against an explicitly incomplete source view.

    This is a checker counterexample, never a claim that Migration accepted an
    incomplete source contract. Keep original candidate evidence in the view CAS.
    """
    for member in campaign.members:
        original = read_reference(member.directory, "candidate")
        directory = member.directory.parent / ("checking-view-" + case["id"])
        copy_closure(member.directory, directory, [original])
        variant.copy_objects(directory, variant.graph)
        candidate = copy.deepcopy(member.candidate)
        candidate.update(capture=variant.capture, contract=variant.contract_key)
        for name, key in [("capture", variant.capture), ("contract", variant.contract_key),
                          ("candidate", put_candidate_manifest(directory, candidate))]:
            write_once(directory / (name + ".ref"), {"format_version": 1, "kind": name, "digest": key})
        member.directory, member.candidate = directory, candidate
    campaign.inputs = variant
    return campaign
