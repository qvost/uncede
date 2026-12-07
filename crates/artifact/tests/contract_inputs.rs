use uncede_artifact::{BehaviorContract, ContractInputs, Digest};

#[test]
fn default_contract_inputs_preserve_legacy_serialized_bytes() {
    let raw = format!(
        "{{\"format_version\":1,\"capture\":\"{}\",\"obligations\":[],\"inventory\":[]}}",
        Digest::of(b"legacy contract")
    );
    let contract: BehaviorContract = serde_json::from_str(&raw).unwrap();
    assert!(contract.inputs.is_default());
    assert_eq!(serde_json::to_string(&contract).unwrap(), raw);
}

#[test]
fn literal_rename_inputs_are_bounded_and_do_not_include_expected_answers() {
    for value in ["", "   ", "line\nbreak", "\0", &"x".repeat(257)] {
        assert!(
            ContractInputs {
                reference_rename: Some(value.into())
            }
            .validate()
            .is_err()
        );
    }
    for value in ["South renamed", &"界".repeat(256)] {
        ContractInputs {
            reference_rename: Some(value.into()),
        }
        .validate()
        .unwrap();
    }
    assert!(serde_json::from_str::<ContractInputs>(r#"{"expected":14}"#).is_err());
}
