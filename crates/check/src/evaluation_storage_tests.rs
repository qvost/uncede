use super::*;

fn sample() -> EvaluatedCandidate {
    EvaluatedCandidate {
        format_version: FORMAT_VERSION,
        capture: Digest::of(b"capture"),
        contract: Digest::of(b"contract"),
        candidate: Digest::of(b"candidate"),
        behavior_profile: BehaviorProfile::RefListV1,
        destination: DestinationIdentity {
            base_url: "http://127.0.0.1:8484".into(),
            document_id: "doc".into(),
        },
        source_origin: EvidenceOrigin::Synthetic,
        checked_started_ms: 1,
        checked_finished_ms: 2,
        state_before: Some("before".into()),
        state_after: Some("after".into()),
        verdict: Verdict::Partial,
        findings: vec![
            Finding {
                obligation: "record:a".into(),
                status: FindingStatus::Matched,
                detail: "same result".into(),
                evidence: vec![Digest::of(b"receipt")],
            },
            Finding {
                obligation: "record:b".into(),
                status: FindingStatus::Matched,
                detail: "same result".into(),
                evidence: vec![Digest::of(b"receipt")],
            },
        ],
        limitations: vec!["synthetic".into()],
        checker_build: "test".into(),
    }
}

#[test]
fn persisted_dictionary_expands_to_unchanged_public_report() {
    let expected = serde_json::to_value(sample()).unwrap();
    let stored = serde_json::to_value(sample()).unwrap();
    let mut stored = stored;
    let findings = stored["findings"].as_array().unwrap().clone();
    let result = serde_json::json!({
        "status": findings[0]["status"],
        "detail": findings[0]["detail"],
        "evidence": findings[0]["evidence"],
    });
    stored["evaluation_encoding"] = "finding_dictionary_v1".into();
    stored["finding_results"] = serde_json::json!([result]);
    stored["findings"] = serde_json::json!([
        {"obligation": findings[0]["obligation"], "result": 0},
        {"obligation": findings[1]["obligation"], "result": 0}
    ]);

    let expanded: EvaluatedCandidate = serde_json::from_value(stored).unwrap();
    assert_eq!(serde_json::to_value(expanded).unwrap(), expected);
}

#[test]
fn legacy_expanded_report_remains_readable() {
    let expected = serde_json::to_value(sample()).unwrap();
    let decoded: EvaluatedCandidate = serde_json::from_value(expected.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), expected);
}

#[test]
fn normalized_report_rejects_unknown_mixed_and_dangling_encodings() {
    let mut valid = serde_json::to_value(sample()).unwrap();
    let finding = valid["findings"][0].clone();
    let result = serde_json::json!({
        "status": finding["status"],
        "detail": finding["detail"],
        "evidence": finding["evidence"],
    });
    valid["evaluation_encoding"] = "finding_dictionary_v1".into();
    valid["finding_results"] = serde_json::json!([result]);
    valid["findings"] = serde_json::json!([
        {"obligation": "record:a", "result": 0},
        {"obligation": "record:b", "result": 0}
    ]);

    for mutate in [
        |value: &mut serde_json::Value| value["evaluation_encoding"] = "future".into(),
        |value: &mut serde_json::Value| value["findings"][0]["result"] = 4.into(),
        |value: &mut serde_json::Value| value["finding_results"] = serde_json::json!([]),
        |value: &mut serde_json::Value| value["findings"][0]["evidence"] = serde_json::json!([]),
    ] {
        let mut invalid = valid.clone();
        mutate(&mut invalid);
        assert!(serde_json::from_value::<EvaluatedCandidate>(invalid).is_err());
    }
}
