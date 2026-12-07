"""Synthetic missing-evidence inputs for checker-only public development cases."""

from __future__ import annotations

import copy
from pathlib import Path

from support import (SOURCE_CUSTOMERS, SOURCE_TASK, SOURCE_TASKS, encoded,
                     file_sha, read_json, sha)


CONTROLS = ("G02", "G03", "G04", "G05", "G09", "G10")
TASK_QUERY = f"/v1/data_sources/{SOURCE_TASKS}/query"
RELATION_QUERY = f"/v1/pages/{SOURCE_TASK}/properties/cust"


def fixture_payloads(path):
    manifest = read_json(path)
    if (manifest.get("evidence_kind") != "synthetic_api_fixture"
            or not all(item.get("synthetic") is True for item in manifest["observations"])):
        raise ValueError("gap controls require an explicitly synthetic source fixture")
    payloads = []
    for observation in manifest["observations"]:
        body_path = Path(path).parent / observation["response"]["body_path"]
        if file_sha(body_path) != observation["response"]["body_sha256"]:
            raise ValueError("gap-control source body failed content verification")
        payloads.append((observation, read_json(body_path)))
    return manifest, payloads


def prepare_gap_control(source, destination, control):
    """Change only the named observation defect, retaining all other seed values."""
    if control not in CONTROLS:
        raise ValueError("unknown public checker gap control")
    manifest, payloads = fixture_payloads(source)
    manifest = copy.deepcopy(manifest)
    modified = []
    changed = 0
    for observation, body in payloads:
        observation, body = copy.deepcopy(observation), copy.deepcopy(body)
        before = encoded([observation, body])
        path = observation["request"]["path"]
        if control == "G03" and path.startswith(f"/v1/data_sources/{SOURCE_CUSTOMERS}"):
            observation["response"]["status"] = 404
            body = {"object": "error", "status": 404, "code": "object_not_found",
                    "message": "Synthetic fixture denies linked-source visibility"}
        if path == TASK_QUERY:
            for row in body.get("results", []):
                if row.get("id") != SOURCE_TASK:
                    continue
                properties = row["properties"]
                if control == "G02":
                    properties.pop("Estimate")
                elif control == "G03":
                    properties["Customer"]["relation"] = []
                elif control == "G04":
                    properties["Customer"]["has_more"] = True
                elif control == "G09":
                    row["properties"] = {"Name": properties["Name"]}
                    observation["request"]["query"] = [["filter_properties", "title"]]
            if control == "G10":
                body.update(has_more=False, next_cursor=None,
                            request_status={"type": "incomplete", "incomplete_reason": "query_result_limit_reached"})
        if path == RELATION_QUERY:
            if control == "G03":
                body["results"] = []
            elif control == "G04":
                body.update(has_more=True, next_cursor="synthetic-unobserved-relation-page")
                body["property_item"]["next_url"] = f"https://api.notion.com{RELATION_QUERY}?start_cursor=synthetic-unobserved-relation-page"
                observation["pagination"] = {"enumeration": "task-customer", "ordinal": 0,
                                              "next_observation": None, "cursor_redacted": True}
        if control == "G05" and observation["id"] == "tasks-schema-after":
            body["properties"]["Estimate"]["name"] = "Changed estimate"
        changed += before != encoded([observation, body])
        modified.append((observation, body))
    if not changed:
        raise ValueError("gap control did not alter any source observation")
    destination = Path(destination)
    destination.mkdir(parents=True, mode=0o700)
    manifest["fixture_name"] = "benchmark-checker-" + control
    manifest["channel"]["source_instance"] = "synthetic:uncede-benchmark-checker-" + control
    manifest["limitations"].append("Checker-only synthetic missing-evidence submission; not a successful migration of this input")
    manifest["transformations"].append("Public checker control " + control + " derived before checker invocation")
    manifest["observations"] = []
    for observation, body in modified:
        data = encoded(body) + b"\n"
        digest = sha(data)
        relative = Path("objects") / (digest + ".json")
        target = destination / relative
        target.parent.mkdir(exist_ok=True, mode=0o700)
        if not target.exists():
            target.write_bytes(data)
        observation["response"].update(body_path=str(relative), body_sha256=digest)
        manifest["observations"].append(observation)
    path = destination / "capture.json"
    path.write_bytes(encoded(manifest) + b"\n")
    return path


def gap_observations(path, control):
    """Describe retained observations without treating missing fields as null."""
    _, payloads = fixture_payloads(path)
    task = next(row for observation, body in payloads if observation["request"]["path"] == TASK_QUERY
                for row in body.get("results", []) if row.get("id") == SOURCE_TASK)
    if control in {"G02", "G09"}:
        key = "property_knowledge" if control == "G02" else "required_property_knowledge"
        state = "unobserved" if "Estimate" not in task["properties"] else "observed"
        return {key: state}
    if control == "G03":
        inaccessible = any(observation["response"]["status"] == 404
                           and observation["request"]["path"] == f"/v1/data_sources/{SOURCE_CUSTOMERS}"
                           for observation, _ in payloads)
        return {"relation_completeness": "unknown" if inaccessible else "established"}
    if control == "G04":
        partial = any(body.get("has_more") is True for observation, body in payloads
                      if observation["request"]["path"] == RELATION_QUERY)
        return {"relation_completeness": "partial" if partial else "complete"}
    if control == "G05":
        schemas = [body["properties"] for observation, body in payloads
                   if observation["request"]["path"] == f"/v1/data_sources/{SOURCE_TASKS}"]
        return {"capture_consistency": "conflicted" if schemas[0] != schemas[-1] else "unchanged"}
    if control == "G10":
        incomplete = any(body.get("request_status", {}).get("type") == "incomplete"
                         for observation, body in payloads if observation["request"]["path"] == TASK_QUERY)
        return {"enumeration_completeness": "partial" if incomplete else "complete"}
    raise ValueError("unknown public checker gap control")


def raw_control_evidence(path):
    manifest, payloads = fixture_payloads(path)
    return {"manifest": manifest, "bodies": [{"observation": observation["id"], "body": body}
                                             for observation, body in payloads],
            "source_origin": "synthetic", "native_source_observation": False}
