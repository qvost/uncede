use uncede_artifact::{BehaviorContract, Digest, EvidenceRequirement, Obligation, Scenario};
use uncede_check::validate_finding_inventory;

fn contract() -> BehaviorContract {
    BehaviorContract {
        format_version: 1,
        capture: Digest::of(b"inventory-test"),
        behavior_profile: Default::default(),
        obligations: [true, false]
            .into_iter()
            .enumerate()
            .map(|(index, required)| Obligation {
                id: format!("obligation-{index}"),
                required,
                evidence: EvidenceRequirement::CapturedReads,
                scenario: Scenario::Capability {
                    feature: "inventory-test".into(),
                    data_source: None,
                    property: None,
                },
            })
            .collect(),
        inventory: vec![],
        inputs: Default::default(),
    }
}

#[test]
fn rejects_duplicate_obligation_ids_before_findings() {
    let mut contract = contract();
    contract.obligations[1].id = contract.obligations[0].id.clone();
    let error =
        validate_finding_inventory(&contract, ["obligation-0", "obligation-0"]).unwrap_err();
    assert!(error.to_string().contains("duplicate obligation IDs"));
}

#[test]
fn rejects_missing_unknown_and_duplicate_findings() {
    let contract = contract();
    for (ids, reason) in [
        (vec!["obligation-1"], "missing finding"),
        (vec!["obligation-0"], "missing finding"),
        (
            vec!["obligation-0", "obligation-1", "invented"],
            "unknown finding",
        ),
        (vec!["obligation-0", "obligation-0"], "duplicate finding"),
    ] {
        let error = validate_finding_inventory(&contract, ids).unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
}

#[test]
fn accepts_exact_coverage_in_any_order_without_issuing_a_verdict() {
    validate_finding_inventory(&contract(), ["obligation-1", "obligation-0"]).unwrap();
}
