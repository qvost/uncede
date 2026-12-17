"""Rebind preserved native report fingerprints to typed CandidateManifest CAS bytes."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import sys

BENCHMARKS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARKS))

from inputs import put_candidate_manifest, read_reference
from protocol import require, write_once
from support import encoded, sha


EXPECTED_FAILURES = 22
MAX_RECEIPT_BYTES = 32 * 1024 * 1024


def read_receipt(path):
    require(path.stat().st_size <= MAX_RECEIPT_BYTES, "preserved failure receipt exceeds its bound")
    return json.loads(path.read_bytes())


def read_candidate_object(directory, digest):
    require(isinstance(digest, str) and re.fullmatch(r"[0-9a-f]{64}", digest),
            "candidate reference digest is invalid")
    path = Path(directory) / "objects" / digest
    require(path.stat().st_size <= MAX_RECEIPT_BYTES, "candidate CAS object exceeds its bound")
    raw = path.read_bytes()
    require(sha(raw) == digest, "candidate CAS object digest differs from its path")
    return raw, json.loads(raw)


def index_output(output):
    files = []
    for path in sorted(item for item in output.rglob("*") if item.is_file() and item.name != "index.json"):
        raw = path.read_bytes()
        files.append({"path": str(path.relative_to(output)), "bytes": len(raw), "sha256": sha(raw)})
    write_once(output / "index.json", {
        "schema_version": 1,
        "purpose": "Generated candidate CAS and binding control receipts; index excludes itself.",
        "files": files,
        "file_count": len(files),
        "file_bytes": sum(item["bytes"] for item in files),
        "files_sha256": sha(encoded(files)),
    })


def bind_preserved_reports(failed_run, output):
    failed_run, output = Path(failed_run), Path(output)
    failures = sorted((failed_run / "evidence").glob("*-native-*-failure.json"))
    require(len(failures) == EXPECTED_FAILURES,
            f"expected {EXPECTED_FAILURES} preserved native failure receipts")
    output.mkdir(parents=True, exist_ok=False, mode=0o700)
    cases = []
    for receipt_path in failures:
        receipt = read_receipt(receipt_path)
        case = receipt_path.name.split("-native-", 1)[1].removesuffix("-failure.json")
        require(re.fullmatch(r"[A-Z][0-9]{2}", case), "preserved case identity is invalid")
        candidate = receipt["candidate"]
        report = receipt["reports"]["evaluation"]["report"]
        case_root = failed_run / "work" / case
        candidate_refs = sorted(case_root.rglob("candidate.ref"))
        require(candidate_refs and len(candidate_refs) <= 16,
                f"{case} candidate reference inventory is absent or exceeds its bound")
        matches = []
        for reference in candidate_refs:
            directory = reference.parent
            key = read_reference(directory, "candidate")
            raw, stored = read_candidate_object(directory, key)
            if stored == candidate:
                matches.append((directory, key, raw))
        matching_keys = {key for _, key, _ in matches}
        require(matches and len(matching_keys) == 1,
                f"{case} retained failure candidate does not resolve to one case-local CAS object")
        primary = next(((directory, key, raw) for directory, key, raw in matches
                        if directory == case_root / "candidate" / "run"), None)
        historical_dir, historical_key, historical_raw = primary or matches[0]
        require(report["capture"] == candidate["capture"]
                and report["contract"] == candidate["contract"]
                and report["destination"] == candidate["destination"],
                f"{case} report source or destination binding differs")
        require(historical_key != report["candidate"],
                f"{case} no longer matches the preserved candidate-binding failure")
        report_absent = all(not (directory / "objects" / report["candidate"]).exists()
                            for directory, _, _ in matches)
        require(report_absent, f"{case} report digest already exists in a matched historical store")

        repaired_dir = output / "cases" / case / "candidate" / "run"
        candidate_key = put_candidate_manifest(repaired_dir, candidate)
        write_once(repaired_dir / "candidate.ref", {
            "format_version": 1, "kind": "candidate", "digest": candidate_key,
        })
        resolved_key = read_reference(repaired_dir, "candidate")
        raw = (repaired_dir / "objects" / resolved_key).read_bytes()
        _, corrected_candidate = read_candidate_object(repaired_dir, resolved_key)
        require(resolved_key == report["candidate"]
                and sha(raw) == report["candidate"]
                and corrected_candidate == candidate,
                f"{case} report fingerprint does not resolve to the corrected candidate CAS bytes")
        cases.append({
            "case": case,
            "historical_candidate_ref_paths": sorted(
                str(directory.relative_to(failed_run)) for directory, _, _ in matches
            ),
            "historical_candidate_ref": historical_key,
            "historical_candidate_object_sha256": sha(historical_raw),
            "historical_ref_equals_report_result_candidate": historical_key == report["candidate"],
            "report_digest_absent_in_matched_historical_stores": report_absent,
            "report_result_candidate": report["candidate"],
            "typed_encoding_sha256": candidate_key,
            "corrected_candidate_ref": resolved_key,
            "corrected_candidate_object_sha256": sha(raw),
            "report_resolves_to_corrected_cas": True,
        })

    result = {
        "schema_version": 1,
        "control": "offline-preserved-candidate-report-binding",
        "failed_run": str(failed_run),
        "output": str(output),
        "historical_failure_tree_modified": False,
        "native_calls": 0,
        "checker_changed": False,
        "cases_checked": len(cases),
        "historical_ref_mismatch_count": sum(
            not case["historical_ref_equals_report_result_candidate"] for case in cases
        ),
        "typed_encoding_report_match_count": sum(
            case["typed_encoding_sha256"] == case["report_result_candidate"] for case in cases
        ),
        "historical_stores_missing_report_digests": sum(
            case["report_digest_absent_in_matched_historical_stores"] for case in cases
        ),
        "cases": cases,
    }
    write_once(output / "result.json", result)
    index_output(output)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--failed-run", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    result = bind_preserved_reports(args.failed_run, args.out)
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
