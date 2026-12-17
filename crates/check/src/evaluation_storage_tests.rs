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

fn previous_dictionary_bytes(report: &EvaluatedCandidate) -> Vec<u8> {
    let mut results = Vec::<FindingResult>::new();
    let mut indices = BTreeMap::<FindingResult, usize>::new();
    let mut findings = Vec::new();
    for finding in &report.findings {
        let result = FindingResult {
            status: finding.status,
            detail: finding.detail.clone(),
            evidence: finding.evidence.clone(),
        };
        let result = if let Some(index) = indices.get(&result) {
            *index
        } else {
            let index = results.len();
            indices.insert(result.clone(), index);
            results.push(result);
            index
        };
        findings.push(NormalizedFinding {
            obligation: finding.obligation.clone(),
            result,
        });
    }
    let mut value = serde_json::to_value(report).unwrap();
    value["evaluation_encoding"] = "finding_dictionary_v1".into();
    value["finding_results"] = serde_json::to_value(results).unwrap();
    value["findings"] = serde_json::to_value(findings).unwrap();
    serde_json::to_vec(&value).unwrap()
}

#[test]
fn persistence_preserves_canonical_dictionary_bytes() {
    let root = std::env::temp_dir().join(format!(
        "uncede-evaluation-encoding-{}-{}",
        std::process::id(),
        now_ms()
    ));
    let store = ObjectStore::new(&root);
    for profile in [BehaviorProfile::LegacyV0, BehaviorProfile::RefListV1] {
        for with_states in [false, true] {
            let mut report = sample();
            report.behavior_profile = profile;
            if with_states {
                report
                    .limitations
                    .push("quotes \" newline\n Unicode 日本語".into());
            } else {
                report.state_before = None;
                report.state_after = None;
                report.limitations.clear();
            }
            for status in [FindingStatus::Unresolved, FindingStatus::Changed] {
                report.findings.push(Finding {
                    obligation: format!("status:{status:?}"),
                    status,
                    detail: "same result".into(),
                    evidence: vec![Digest::of(b"receipt"), Digest::of(b"second")],
                });
            }
            report.findings.push(report.findings[0].clone());
            report.findings.last_mut().unwrap().obligation = "later duplicate".into();
            for empty in [false, true] {
                if empty {
                    report.findings.clear();
                }
                let expected = previous_dictionary_bytes(&report);
                let digest = report.persist(&store).unwrap();
                assert_eq!(digest, Digest::of(&expected));
                assert_eq!(store.read(&digest).unwrap(), expected);
                let expanded: EvaluatedCandidate = store.read_json(&digest).unwrap();
                assert_eq!(
                    serde_json::to_value(expanded).unwrap(),
                    serde_json::to_value(&report).unwrap()
                );
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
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
