"""Frozen literal workload identities and explicit reviewed admission decisions."""

from __future__ import annotations

import json
from pathlib import Path
import re

from evidence_integrity import bounded_bytes
from support import encoded, file_sha, sha


HERE = Path(__file__).resolve().parent
PROFILE = "v1-reflist-int32-double"
STATUSES = {"matched", "changed", "unresolved"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def load_json(path):
    return json.loads(bounded_bytes(path))


def manifest(path=HERE / "suite-dev-v1.json"):
    value = load_json(path)
    cases = value.get("cases", [])
    require(value.get("format_version") == 1 and value.get("id") == "suite-dev-v1"
            and value.get("behavior_profile") == PROFILE, "unsupported v1 manifest")
    require(0 < len(cases) <= 128 and len({c["id"] for c in cases}) == len(cases),
            "v1 cases are empty, duplicate or unbounded")
    for case in cases:
        require(re.fullmatch(r"[A-Z][0-9]{2}", case["id"])
                and case["schema"] in value["schemas"]
                and set(case["families"]) <= set(value["families"]), "invalid v1 literal case")
        expected = case["expectation"]
        require(expected == "healthy_inventory" or isinstance(expected, dict)
                and expected and set(expected.values()) <= STATUSES, "invalid literal expectations")
    require(file_sha(HERE / "contract-v1.md") == value["contract_sha256"],
            "v1 contract bytes differ from the literal manifest")
    return value


def freeze(path, decisions, clarifications):
    """Publish once before candidate execution. Source-bound IDs are sealed later."""
    value = manifest(path)
    require(file_sha(decisions) == value["decisions_sha256"], "reviewed decisions differ")
    clarification = load_json(clarifications)
    require(clarification["contract_sha256"] == value["contract_sha256"]
            and clarification["decisions_sha256"] == value["decisions_sha256"],
            "clarification binds different design decisions")
    return {"format_version": 1, "manifest_sha256": file_sha(path),
            "contract_sha256": value["contract_sha256"],
            "decisions_sha256": value["decisions_sha256"],
            "clarifications_sha256": file_sha(clarifications),
            "partition": value["partition"], "behavior_profile": PROFILE}


def write_once(path, value):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with path.open("xb") as stream:
        stream.write(encoded(value) + b"\n")
    path.chmod(0o600)
    return {"path": str(path), "sha256": file_sha(path)}


def admission_binding(run, index_digest):
    """The decision binds bytes and exact roots, not an authenticity assertion."""
    return {"campaign": run["campaign"], "system": run["system"],
            "freeze": run["freeze"], "tools": run["tools"],
            "bindings_sha256": run["bindings_sha256"],
            "source_roots": run["source_roots"],
            "case_roots": {r["id"]: r.get("roots", {}) for r in run["cases"]},
            "retained_index_sha256": index_digest}


def admitted_ids(run, index_digest, decision=None):
    """No implicit discovery. Caller must explicitly supply a reviewed decision."""
    if decision is None:
        return {}
    require(decision.get("format_version") == 1
            and decision.get("kind") == "coordinator_native_admission"
            and decision.get("reviewed") is True
            and decision.get("binding") == admission_binding(run, index_digest),
            "admission decision binds different campaign, tools, evidence or index")
    inventory = {r["id"]: r for r in run["cases"]}
    admitted = {}
    entries = decision.get("cases", [])
    require(isinstance(entries, list) and len(entries) <= len(inventory), "unbounded admission")
    for item in entries:
        key = item["id"]
        require(key in inventory and key not in admitted, "unknown or duplicate admitted case")
        row = inventory[key]
        require(row.get("channel") == "native_pending" and row.get("status") == "complete"
                and row.get("execution_channel") == "current_native",
                "synthetic, hybrid, failed or missing case cannot acquire native admission")
        ids = item.get("obligations", [])
        require(isinstance(ids, list) and len(ids) == len(set(ids))
                and set(ids) <= set(row.get("expected", {})),
                "admission includes unknown or duplicate obligations")
        require(item.get("roots") == row.get("roots"), "admitted roots differ")
        admitted[key] = set(ids)
    return admitted


def expectations_digest(expectations):
    return sha(encoded(expectations))
