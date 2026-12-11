"""Bounded structural CAS closure, without source or destination semantics."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import stat
import tempfile

from support import Evidence, encoded, sha


MAX_OBJECT = 64 * 1024 * 1024
MAX_TOTAL = 128 * 1024 * 1024
MAX_OBJECTS = 2048


def require(condition, message):
    if not condition:
        raise ValueError(message)


def bounded_bytes(path, limit=MAX_OBJECT):
    path = Path(path)
    metadata = path.lstat()
    require(stat.S_ISREG(metadata.st_mode) and metadata.st_size <= limit,
            "native evidence must be a bounded regular file")
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(descriptor, "rb") as stream:
        current = os.fstat(stream.fileno())
        require(stat.S_ISREG(current.st_mode) and current.st_size <= limit,
                "native evidence must be a bounded regular file")
        raw = stream.read(limit + 1)
    require(len(raw) <= limit, "native evidence exceeded its byte bound")
    return raw


def content_key(key):
    require(isinstance(key, str) and re.fullmatch(r"[0-9a-f]{64}", key),
            "invalid native content identity")
    return key


class BoundedCas:
    """Charge each distinct object before its read across all admitted graphs."""

    def __init__(self, directory):
        self.directory = Path(directory)
        require(self.directory.is_dir() and not self.directory.is_symlink()
                and not (self.directory / "objects").is_symlink(),
                "native evidence directory is unavailable or indirect")
        self.objects = {}
        self.bytes = 0

    def read(self, key):
        content_key(key)
        if key not in self.objects:
            remaining = MAX_TOTAL - self.bytes
            require(len(self.objects) < MAX_OBJECTS and remaining > 0,
                    "native evidence closure exceeds aggregate bounds")
            raw = bounded_bytes(self.directory / "objects" / key, min(MAX_OBJECT, remaining))
            require(sha(raw) == key, "native CAS evidence failed integrity validation")
            self.objects[key] = raw
            self.bytes += len(raw)
        return self.objects[key]

    def closure(self, roots):
        require(isinstance(roots, (list, tuple)) and 0 < len(roots) <= MAX_OBJECTS,
                "native evidence requires bounded explicit roots")
        pending, edges = list(roots), {}
        while pending:
            key = content_key(pending.pop())
            if key in edges:
                continue
            raw = self.read(key)
            try:
                value = json.loads(raw)
            except (ValueError, UnicodeError):
                value = None  # Original response bodies may be opaque or malformed.
            dependencies = artifact_dependencies(value)
            edges[key] = dependencies
            pending.extend(dependencies)
        return edges


def artifact_dependencies(value):
    """Enumerate declared artifact fields, never arbitrary hash-looking values."""
    if not isinstance(value, dict):
        return []
    kind = value.get("kind")
    if kind == "destination_observation":
        require(type(value.get("format_version")) is int
                and value["format_version"] == 1
                and isinstance(value.get("receipts"), list),
                "destination observation artifact is malformed")
        receipts = value["receipts"]
        require(all(isinstance(key, str) and re.fullmatch(r"[0-9a-f]{64}", key)
                    for key in receipts),
                "destination observation receipt identity is invalid")
    stale = kind in {"stale_probe_native_request", "stale_probe_state_binding"}
    if value.get("format_version") != 1 and not stale:
        return []
    keys = [value[name] for name in ("capture", "contract", "plan", "candidate", "parent")
            if isinstance(value.get(name), str)]
    results = value.get("finding_results", []) if value.get("evaluation_encoding") == "finding_dictionary_v1" else []
    if value.get("evaluation_encoding") == "finding_dictionary_v1":
        require(isinstance(results, list), "normalized evaluation result dictionary is malformed")
    for finding in value.get("findings", []):
        if "evidence" in finding:
            keys.extend(finding["evidence"])
        else:
            index = finding.get("result")
            require(isinstance(index, int) and 0 <= index < len(results),
                    "normalized evaluation result index is invalid")
            evidence = results[index].get("evidence")
            require(isinstance(evidence, list), "normalized evaluation result evidence is malformed")
            keys.extend(evidence)
    for observation in value.get("observations", []):
        keys.append(observation["response"]["body"])
    for table in value.get("tables", []) if isinstance(value.get("tables"), list) else []:
        for mapping in table.get("mapping", table).get("properties", []):
            disposition = mapping.get("disposition", {})
            if disposition.get("type") == "archived":
                keys.append(disposition["blob"])
    if "document_blob" in value:
        keys.append(value["document_blob"])
        keys.extend(value["evidence_roots"])
    if kind == "destination_observation":
        keys.extend(value["receipts"])
    elif kind == "destination_probe_trace":
        keys.extend(value["receipts"])
    elif kind in {"grist_read", "grist_disposable_edit", "stale_probe_native_request"}:
        keys.append(value["body"])
    elif kind == "stale_probe_state_binding":
        keys.extend(value[name] for name in ("source_trace", "positive_evaluation",
                                             "positive_destination_probe"))
        keys.extend(value["native_requests"])
    return sorted({content_key(key) for key in keys})


def retain_closure(evidence, directory, relative, roots, *, purpose):
    """Validate the entire closure, then publish its objects and index together."""
    relative = Path(relative)
    require(not relative.is_absolute() and relative.parts and ".." not in relative.parts,
            "native closure must remain inside its evidence root")
    root = evidence.root.resolve()
    target = root / relative
    require(not target.exists() and not target.is_symlink(), "native closure already exists")
    require(target.resolve().is_relative_to(root), "native closure path is indirect")
    cas = BoundedCas(directory)
    edges = cas.closure(roots)
    files = [{"path": str(relative / key), "sha256": key, "kind": "native_destination_cas_object"}
             for key in sorted(edges)]
    index = {"format_version": 1, "purpose": purpose, "roots": list(roots),
             "objects": files, "dependencies": edges, "distinct_objects": len(edges),
             "bytes": sum(len(cas.objects[key]) for key in edges),
             "scope": "Reachable structural CAS references. Fingerprints and rule identities are values."}
    index_raw = encoded(index) + b"\n"
    total = index["bytes"] + len(index_raw)
    require(evidence.bytes + total <= 256 * 1024 * 1024,
            "benchmark retained-evidence budget exhausted")
    target.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    require(target.parent.resolve().is_relative_to(root), "native closure parent is indirect")
    with tempfile.TemporaryDirectory(prefix=".closure-", dir=target.parent) as temporary:
        staged = Path(temporary) / "complete"
        staged.mkdir(mode=0o700)
        writer = Evidence(staged, secret=evidence.secret)
        for key in sorted(edges):
            writer.write(key, cas.objects[key], "native_destination_cas_object")
        writer.write("index.json", index_raw, "native_destination_cas_index")
        require(not target.exists() and not target.is_symlink(), "native closure already exists")
        staged.rename(target)
    index_item = {"path": str(relative / "index.json"), "sha256": sha(index_raw),
                  "kind": "native_destination_cas_index"}
    evidence.bytes += total
    evidence.entries.extend([*files, index_item])
    return [index_item, *files]
