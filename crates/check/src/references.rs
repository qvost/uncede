//! Checking's interpretation of native reference membership. Migration has its own.

use crate::{Correspondence, FindingStatus, changed, matched, source, unresolved};
use serde_json::Value;
use std::collections::BTreeSet;
use uncede_artifact::{
    Edit, EvidenceRequirement, Obligation, Query, RecordRef, Scenario, TraceStep,
};

pub(crate) const MAX_TARGETS: usize = 100;

pub(crate) fn obligations(
    record: &RecordRef,
    property: &source::SourceProperty,
    field: Option<&source::FieldObservation>,
    source: &source::SourceData,
) -> Vec<Obligation> {
    let prefix = format!("{}:{}:{}", record.data_source, record.id, property.id);
    let unavailable = || {
        vec![Obligation {
            id: format!("references:{prefix}"),
            required: true,
            evidence: EvidenceRequirement::CapturedReads,
            scenario: Scenario::Capability {
                feature: "unobserved_reflist_edit_sequence".into(),
                data_source: Some(record.data_source.clone()),
                property: Some(property.id.clone()),
            },
        }]
    };
    let Some(source::SourceValue::References(targets)) = field.and_then(|f| f.value.as_ref())
    else {
        return unavailable();
    };
    let Some(target_source) = property.target.as_ref() else {
        return unavailable();
    };
    let Some(table) = source.tables.get(target_source) else {
        return unavailable();
    };
    let distinct: BTreeSet<_> = targets.iter().cloned().collect();
    if targets.len() > MAX_TARGETS
        || distinct.len() != targets.len()
        || targets
            .iter()
            .any(|t| &t.data_source != target_source || !table.records.contains_key(&t.id))
    {
        return unavailable();
    }
    let query = Query::Reference {
        record: record.clone(),
        property: property.id.clone(),
    };
    let mut result = Vec::new();
    if let (Some(target), Some(title)) = (
        distinct.first(),
        table.properties.values().find(|p| p.kind == "title"),
    ) {
        result.push(Obligation {
            id: format!("rename:{prefix}"),
            required: true,
            evidence: EvidenceRequirement::NativeTrace,
            scenario: Scenario::EditTrace {
                steps: vec![
                    TraceStep::Edit {
                        edit: Edit::SetField {
                            record: target.clone(),
                            property: title.id.clone(),
                            value: Value::from("Uncede reference rename probe"),
                        },
                    },
                    TraceStep::Query {
                        query: query.clone(),
                    },
                ],
            },
        });
    }
    let mut sequences = Vec::new();
    if !distinct.is_empty() {
        sequences.push((
            "remove",
            distinct.iter().skip(1).cloned().collect::<Vec<_>>(),
        ));
    }
    if let Some(id) = table
        .records
        .keys()
        .find(|id| !distinct.iter().any(|t| &t.id == *id))
    {
        let mut reassigned: Vec<_> = distinct
            .iter()
            .skip(usize::from(!distinct.is_empty()))
            .cloned()
            .collect();
        reassigned.push(RecordRef {
            data_source: target_source.clone(),
            id: id.clone(),
        });
        reassigned.sort();
        sequences.push(("reassign", reassigned));
    }
    sequences.push(("clear", Vec::new()));
    let steps = sequences
        .into_iter()
        .flat_map(|(_, targets)| {
            [
                TraceStep::Edit {
                    edit: Edit::SetReferences {
                        record: record.clone(),
                        property: property.id.clone(),
                        targets,
                    },
                },
                TraceStep::Query {
                    query: query.clone(),
                },
            ]
        })
        .collect();
    result.push(Obligation {
        id: format!("membership:{prefix}"),
        required: true,
        evidence: EvidenceRequirement::NativeTrace,
        scenario: Scenario::EditTrace { steps },
    });
    result
}

pub(crate) fn decode(value: &Value, table: &str) -> Result<BTreeSet<i64>, String> {
    if value.is_null() {
        return Ok(BTreeSet::new());
    }
    let values = value
        .as_array()
        .ok_or("native RefList is not an encoded list")?;
    let members = match values.first().and_then(Value::as_str) {
        Some("L") => &values[1..],
        Some("r") if values.len() == 3 && values[1].as_str() == Some(table) => values[2]
            .as_array()
            .ok_or("typed RefList members are not an array")?,
        _ => return Err("native RefList has an invalid tag, target table or shape".into()),
    };
    if members.len() > MAX_TARGETS {
        return Err("destination RefList exceeds the declared target bound".into());
    }
    let mut result = BTreeSet::new();
    for value in members {
        let row = value
            .as_i64()
            .filter(|row| *row > 0)
            .ok_or("native RefList includes a noninteger or invalid row identity")?;
        if !result.insert(row) {
            return Err("native RefList contains a duplicate row identity".into());
        }
    }
    Ok(result)
}

pub(crate) fn write_back(value: &Value, table: &str) -> Result<Value, String> {
    decode(value, table)?;
    if value.get(0).and_then(Value::as_str) == Some("r") {
        let mut result = vec![Value::from("L")];
        result.extend(
            value[2]
                .as_array()
                .ok_or("typed RefList has no member array")?
                .iter()
                .cloned(),
        );
        Ok(Value::Array(result))
    } else {
        Ok(value.clone())
    }
}

pub(crate) fn compare(
    target_source: Option<&str>,
    targets: &[RecordRef],
    value: &Value,
    column_kind: &str,
    source: &source::SourceData,
    map: &Correspondence<'_>,
) -> (FindingStatus, String) {
    if targets.len() > MAX_TARGETS {
        return unresolved("captured relation exceeds the declared 100-target membership bound");
    }
    let Some(target_source) = target_source else {
        return unresolved("relation schema target identity is unobserved");
    };
    let Some(schema) = source.tables.get(target_source) else {
        return unresolved("relation target source is outside the observed scope");
    };
    if !schema.enumeration_complete || !schema.gaps.is_empty() || schema.schema_receipts.is_empty()
    {
        return unresolved("relation target source inventory or access is unestablished");
    }
    if let Some(reason) = map.gaps.get(target_source) {
        return unresolved(reason);
    }
    if let Some(reason) = map.errors.get(target_source) {
        return changed(reason);
    }
    let Some(table) = map.tables.get(target_source) else {
        return unresolved("relation schema target has no validated table correspondence");
    };
    if column_kind != format!("RefList:{}", table.destination_table) {
        return changed("actual column is not a RefList to the declared mapped target table");
    }
    let mut expected = BTreeSet::new();
    for target in targets {
        if target.data_source != target_source || !schema.records.contains_key(&target.id) {
            return unresolved("captured reference target is outside its declared observed source");
        }
        let Some(row) = map.row_id(target) else {
            return unresolved("captured target identity has no validated row correspondence");
        };
        if !expected.insert(row) {
            return unresolved("captured relation has duplicate or ambiguous target identities");
        }
    }
    match decode(value, &table.destination_table) {
        Ok(actual) if actual == expected => matched(
            "native RefList metadata and duplicate-free target identities agree with the complete captured relation; ordering is not claimed",
        ),
        Ok(_) => {
            changed("native RefList target identity membership differs from the captured relation")
        }
        Err(reason) => changed(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn complete_membership_accepts_both_encodings_without_order_claims() {
        for value in [json!(["L", 2, 1]), json!(["r", "People", [1, 2]])] {
            assert_eq!(decode(&value, "People").unwrap(), BTreeSet::from([1, 2]));
        }
        for value in [Value::Null, json!(["L"]), json!(["r", "People", []])] {
            assert!(decode(&value, "People").unwrap().is_empty());
        }
    }

    #[test]
    fn duplicate_and_invalid_entries_cannot_normalize_to_matches() {
        for value in [
            json!(["L", 1, 1]),
            json!(["L", 0]),
            json!(["L", -1]),
            json!(["L", 1.5]),
            json!(["L", true]),
            json!(["L", "1"]),
            json!(["L", null]),
            json!(["C"]),
            json!(["E", "Invalid Ref"]),
            json!(["l", 1]),
            json!(["r", "Other", []]),
            json!(["r", "People", [1], "extra"]),
            json!(["L", ["C"]]),
            json!(1),
            json!("1,2"),
            json!([]),
        ] {
            assert!(decode(&value, "People").is_err(), "{value}");
        }
    }
}
