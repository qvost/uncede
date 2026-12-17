use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uncede_artifact::*;

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "source_capture_v1_tests.rs"]
mod capture_tests;

#[path = "source_trace_v1.rs"]
mod trace_v1;

#[path = "source_capture_v1.rs"]
mod capture_v1;

#[derive(Clone, Debug)]
pub(crate) enum SourceValue {
    Scalar(Value),
    References(Vec<RecordRef>),
}

#[derive(Clone, Debug)]
pub(crate) struct FieldObservation {
    pub value: Option<SourceValue>,
    pub gap: Option<String>,
    pub partial_reference_members: Option<Vec<RecordRef>>,
}

#[derive(Clone, Debug)]
pub(crate) struct SourceProperty {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub target: Option<String>,
    pub expression: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SourceRecord {
    pub fields: BTreeMap<String, FieldObservation>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SourceTable {
    pub properties: BTreeMap<String, SourceProperty>,
    pub records: BTreeMap<String, SourceRecord>,
    pub schema_receipts: Vec<String>,
    pub multi_target_relations: BTreeMap<String, BTreeSet<String>>,
    pub enumeration_complete: bool,
    pub gaps: Vec<String>,
}

pub(crate) struct SourceData {
    pub manifest: CaptureManifest,
    pub tables: BTreeMap<String, SourceTable>,
    pub gaps: Vec<String>,
}

impl SourceData {
    pub fn read(store: &ObjectStore, capture: &Digest) -> Result<Self> {
        Self::read_with_profile(store, capture, BehaviorProfile::LegacyV0)
    }

    pub fn read_with_profile(
        store: &ObjectStore,
        capture: &Digest,
        profile: BehaviorProfile,
    ) -> Result<Self> {
        let manifest: CaptureManifest = store.read_json(capture)?;
        // Verify each body once, then parse the retained bytes below. The
        // callback preserves the original verification order and integrity
        // checks; only the second read and re-hash disappear.
        let mut verified = BTreeMap::<Digest, Vec<u8>>::new();
        manifest.validate_with_body(|digest| {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                verified.entry(digest.clone())
            {
                entry.insert(store.read(digest)?);
            }
            Ok(())
        })?;
        let mut source = Self {
            tables: manifest
                .scope
                .data_sources
                .iter()
                .map(|id| (id.clone(), SourceTable::default()))
                .collect(),
            manifest,
            gaps: vec![],
        };
        ensure!(
            source.tables.len() == source.manifest.scope.data_sources.len(),
            "duplicate selected source identity"
        );
        let mut bodies = BTreeMap::new();
        for receipt in &source.manifest.observations {
            let bytes = verified
                .get(&receipt.response.body)
                .context("observation body was not verified")?;
            bodies.insert(receipt.id.clone(), serde_json::from_slice::<Value>(bytes)?);
        }
        drop(verified);
        for (table_id, table) in &mut source.tables {
            let schemas: Vec<_> = source.manifest.observations.iter().filter(|r| matches!(&r.kind, ObservationKind::Schema { data_source, .. } if data_source == table_id) && (200..300).contains(&r.response.status)).collect();
            let Some(first) = schemas.first() else {
                table
                    .gaps
                    .push("selected source schema/access was not observed".into());
                continue;
            };
            let first_body = &bodies[&first.id];
            ensure!(
                first_body.get("id").and_then(Value::as_str) == Some(table_id),
                "schema receipt identity disagrees with retained body"
            );
            let properties = first_body
                .get("properties")
                .and_then(Value::as_object)
                .context("schema properties are absent or malformed")?;
            for (name, body) in properties {
                let id = body
                    .get("id")
                    .and_then(Value::as_str)
                    .context("schema property ID absent")?
                    .to_string();
                let kind = body
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                let property = SourceProperty {
                    id: id.clone(),
                    name: body
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(name)
                        .into(),
                    kind,
                    target: body
                        .pointer("/relation/data_source_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    expression: body
                        .pointer("/formula/expression")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                };
                ensure!(
                    table.properties.insert(id, property).is_none(),
                    "duplicate source property identity within one data source"
                );
            }
            for schema in &schemas {
                table.schema_receipts.push(schema.id.clone());
                let body = &bodies[&schema.id];
                if body.get("properties") != first_body.get("properties") {
                    table
                        .gaps
                        .push("source schema changed during capture".into());
                }
            }
            if !schemas.iter().any(|r| matches!(&r.kind, ObservationKind::Schema { phase, .. } if phase == "after" || phase == "final")) { table.gaps.push("source schema recheck was not observed".into()); }
            let receipts: Vec<_> = source.manifest.observations.iter().filter(|r| matches!(&r.kind, ObservationKind::Rows { data_source } if data_source == table_id) && (200..300).contains(&r.response.status)).collect();
            table.enumeration_complete = if profile.is_legacy() {
                complete_enumeration(&receipts, &bodies)
            } else {
                capture_v1::complete(
                    &receipts,
                    &bodies,
                    &source.manifest.api_version,
                    &table.properties,
                )
            };
            if !table.enumeration_complete {
                table
                    .gaps
                    .push("row enumeration is incomplete or lacks a complete receipt chain".into());
            }
            for receipt in receipts {
                let body = &bodies[&receipt.id];
                let rows = body
                    .get("results")
                    .and_then(Value::as_array)
                    .context("row enumeration is not a result list")?;
                if body.pointer("/request_status/type").and_then(Value::as_str)
                    == Some("incomplete")
                {
                    table
                        .gaps
                        .push("native response explicitly marks enumeration incomplete".into());
                }
                for row in rows {
                    let id = row
                        .get("id")
                        .and_then(Value::as_str)
                        .context("page identity missing")?
                        .to_string();
                    ensure!(
                        row.pointer("/parent/data_source_id")
                            .and_then(Value::as_str)
                            == Some(table_id),
                        "row belongs to a different source identity"
                    );
                    let values = row
                        .get("properties")
                        .and_then(Value::as_object)
                        .context("row property object missing")?;
                    let mut record = SourceRecord::default();
                    for property in table.properties.values() {
                        let value = values.values().find(|v| {
                            v.get("id").and_then(Value::as_str) == Some(property.id.as_str())
                        });
                        let field = value.map(|v| parse_field(v, property)).unwrap_or_else(|| {
                            gap("property was not observed; absence and null are distinct")
                        });
                        if has_multiple_targets(&field) {
                            table
                                .multi_target_relations
                                .entry(property.id.clone())
                                .or_default()
                                .insert(receipt.id.clone());
                        }
                        record.fields.insert(property.id.clone(), field);
                    }
                    if let Some(previous) = table.records.insert(id.clone(), record) {
                        let record = &table.records[&id];
                        let previous_raw: Vec<_> = previous
                            .fields
                            .iter()
                            .map(|(k, v)| (k, format!("{v:?}")))
                            .collect();
                        let next_raw: Vec<_> = record
                            .fields
                            .iter()
                            .map(|(k, v)| (k, format!("{v:?}")))
                            .collect();
                        if previous_raw != next_raw {
                            table
                                .gaps
                                .push(format!("conflicting repeated page observation for {id}"));
                        } else {
                            table.gaps.push(format!(
                                "duplicate page identity across enumeration for {id}"
                            ));
                        }
                    }
                }
            }
        }
        let mut property_reads: BTreeMap<(String, String, String), Vec<&ObservationReceipt>> =
            BTreeMap::new();
        for receipt in &source.manifest.observations {
            if let ObservationKind::Property {
                data_source,
                page,
                property,
            } = &receipt.kind
                && (200..300).contains(&receipt.response.status)
            {
                property_reads
                    .entry((data_source.clone(), page.clone(), property.clone()))
                    .or_default()
                    .push(receipt);
            }
        }
        for ((data_source, page, property), mut receipts) in property_reads {
            let Some(table) = source.tables.get_mut(&data_source) else {
                source
                    .gaps
                    .push("property receipt falls outside selected scope".into());
                continue;
            };
            let Some(schema) = table.properties.get(&property) else {
                table
                    .gaps
                    .push("property receipt has no observed schema identity".into());
                continue;
            };
            receipts.sort_by_key(|r| {
                r.enumeration
                    .as_ref()
                    .map(|e| e.ordinal)
                    .unwrap_or_default()
            });
            let body = &bodies[&receipts[0].id];
            let field = if !profile.is_legacy()
                && !capture_v1::complete(
                    &receipts,
                    &bodies,
                    &source.manifest.api_version,
                    &table.properties,
                ) {
                gap("property request identity or continuation chain is unestablished")
            } else if body.get("object").and_then(Value::as_str) == Some("list") {
                let complete = if receipts.len() == 1 && receipts[0].enumeration.is_none() {
                    body.get("has_more").and_then(Value::as_bool) == Some(false)
                } else {
                    complete_enumeration(&receipts, &bodies)
                };
                if !complete {
                    gap("property pagination is incomplete")
                } else {
                    let mut merged = body.clone();
                    let mut items = Vec::new();
                    let mut valid = true;
                    for receipt in &receipts {
                        if let Some(values) =
                            bodies[&receipt.id].get("results").and_then(Value::as_array)
                        {
                            items.extend(values.iter().cloned());
                        } else {
                            valid = false;
                        }
                    }
                    if valid {
                        merged["results"] = Value::Array(items);
                        merged["has_more"] = Value::Bool(false);
                        parse_property_reply(&merged, schema)
                    } else {
                        gap("property result list is malformed")
                    }
                }
            } else if receipts.len() == 1 {
                parse_property_reply(body, schema)
            } else {
                gap("conflicting repeated scalar property observations")
            };
            if let Some(record) = table.records.get_mut(&page) {
                let observed_pages: Vec<_> = receipts
                    .iter()
                    .filter(|receipt| {
                        property_page_has_multiple_relation_targets(&bodies[&receipt.id], schema)
                    })
                    .map(|receipt| receipt.id.clone())
                    .collect();
                if !observed_pages.is_empty() {
                    table
                        .multi_target_relations
                        .entry(property.clone())
                        .or_default()
                        .extend(observed_pages);
                }
                if has_multiple_targets(&field) {
                    table
                        .multi_target_relations
                        .entry(property.clone())
                        .or_default()
                        .extend(receipts.iter().map(|receipt| receipt.id.clone()));
                }
                let conflicting_relation = record
                    .fields
                    .get(&property)
                    .zip(field.value.as_ref())
                    .is_some_and(|(inline, complete)| {
                        let SourceValue::References(complete) = complete else {
                            return false;
                        };
                        match inline.value.as_ref() {
                            Some(SourceValue::References(targets)) => match profile {
                                BehaviorProfile::LegacyV0 => targets != complete,
                                BehaviorProfile::RefListV1 => {
                                    targets.iter().collect::<BTreeSet<_>>()
                                        != complete.iter().collect::<BTreeSet<_>>()
                                }
                            },
                            _ => inline
                                .partial_reference_members
                                .as_ref()
                                .is_some_and(|known| {
                                    known.iter().any(|target| !complete.contains(target))
                                }),
                        }
                    });
                if conflicting_relation {
                    let reason = format!(
                        "row and property relation observations disagree for {page}:{property}"
                    );
                    table.gaps.push(reason.clone());
                    record.fields.insert(property, gap(reason));
                } else {
                    record.fields.insert(property, field);
                }
            }
        }
        let readable: BTreeSet<_> = source
            .tables
            .iter()
            .filter(|(_, t)| !t.schema_receipts.is_empty())
            .map(|(id, _)| id.clone())
            .collect();
        for table in source.tables.values_mut() {
            for property in table.properties.values().filter(|p| p.kind == "relation") {
                let visible = property
                    .target
                    .as_ref()
                    .is_some_and(|target| readable.contains(target));
                for record in table.records.values_mut() {
                    if !visible {
                        record.fields.insert(property.id.clone(), gap("related-source access is unestablished; empty-looking relation is ambiguous"));
                    }
                }
            }
            table.gaps.sort();
            table.gaps.dedup();
        }
        for limit in &source.manifest.limits {
            source
                .gaps
                .push(format!("{}: {}", limit.code, limit.detail));
        }
        source.gaps.sort();
        source.gaps.dedup();
        Ok(source)
    }

    pub fn all_gaps(&self) -> Vec<String> {
        let mut gaps = self.gaps.clone();
        gaps.extend(
            self.tables
                .iter()
                .flat_map(|(id, t)| t.gaps.iter().map(move |g| format!("{id}: {g}"))),
        );
        gaps
    }
}

fn has_multiple_targets(field: &FieldObservation) -> bool {
    match &field.value {
        Some(SourceValue::References(targets)) => targets.len() > 1,
        _ => field
            .partial_reference_members
            .as_ref()
            .is_some_and(|targets| targets.len() > 1),
    }
}

fn property_page_has_multiple_relation_targets(body: &Value, schema: &SourceProperty) -> bool {
    if schema.kind != "relation"
        || schema.target.as_deref().is_none_or(str::is_empty)
        || body.get("object").and_then(Value::as_str) != Some("list")
    {
        return false;
    }
    let Some(items) = body.get("results").and_then(Value::as_array) else {
        return false;
    };
    items
        .iter()
        .filter(|item| {
            item.get("id").and_then(Value::as_str) == Some(schema.id.as_str())
                && item.get("type").and_then(Value::as_str) == Some("relation")
        })
        .filter_map(|item| item.pointer("/relation/id").and_then(Value::as_str))
        .filter(|id| !id.is_empty())
        .collect::<BTreeSet<_>>()
        .len()
        > 1
}

fn complete_enumeration(
    receipts: &[&ObservationReceipt],
    bodies: &BTreeMap<String, Value>,
) -> bool {
    if receipts.is_empty() {
        return false;
    }
    let mut ordered = receipts.to_vec();
    ordered.sort_by_key(|r| {
        r.enumeration
            .as_ref()
            .map(|e| e.ordinal)
            .unwrap_or(u32::MAX)
    });
    let mut series = None;
    for (index, receipt) in ordered.iter().enumerate() {
        let Some(enumeration) = &receipt.enumeration else {
            return false;
        };
        if enumeration.ordinal as usize != index
            || series.as_ref().is_some_and(|s| *s != &enumeration.series)
        {
            return false;
        }
        series = Some(&enumeration.series);
        let body = &bodies[&receipt.id];
        if body.pointer("/request_status/type").and_then(Value::as_str) == Some("incomplete")
            || body.get("has_more").and_then(Value::as_bool) != Some(enumeration.has_more)
        {
            return false;
        }
        if index + 1 < ordered.len() {
            if !enumeration.has_more
                || enumeration.next_receipt.as_deref() != Some(ordered[index + 1].id.as_str())
            {
                return false;
            }
        } else if enumeration.has_more || enumeration.next_receipt.is_some() {
            return false;
        }
    }
    true
}

fn gap(reason: impl Into<String>) -> FieldObservation {
    FieldObservation {
        value: None,
        gap: Some(reason.into()),
        partial_reference_members: None,
    }
}

pub(crate) fn parse_field(body: &Value, property: &SourceProperty) -> FieldObservation {
    if body.get("type").and_then(Value::as_str) != Some(property.kind.as_str()) {
        return gap("observed property type disagrees with schema");
    }
    let scalar = match property.kind.as_str() {
        "number" => match body.get("number") {
            Some(value) if value.is_null() || value.as_f64().is_some_and(f64::is_finite) => {
                Some(value.clone())
            }
            _ => return gap("malformed or nonfinite number"),
        },
        "checkbox" => match body.get("checkbox") {
            Some(value) if value.is_boolean() => Some(value.clone()),
            _ => return gap("malformed checkbox"),
        },
        "title" | "rich_text" => {
            let Some(items) = body.get(&property.kind).and_then(Value::as_array) else {
                return gap("text payload missing");
            };
            let mut text = String::new();
            for item in items {
                if item.get("type").and_then(Value::as_str) != Some("text") {
                    return gap("non-plain rich text is outside the initial text family");
                }
                let Some(content) = item
                    .pointer("/text/content")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("plain_text").and_then(Value::as_str))
                else {
                    return gap("text segment content missing");
                };
                if item
                    .get("plain_text")
                    .and_then(Value::as_str)
                    .is_some_and(|plain| plain != content)
                {
                    return gap("conflicting text representations");
                }
                text.push_str(content);
            }
            Some(Value::String(text))
        }
        "formula" => {
            let Some(formula) = body.get("formula") else {
                return gap("formula result missing");
            };
            let Some(kind) = formula.get("type").and_then(Value::as_str) else {
                return gap("formula result type missing");
            };
            match (kind, formula.get(kind)) {
                ("number", Some(v)) if v.is_null() || v.as_f64().is_some_and(f64::is_finite) => {
                    Some(v.clone())
                }
                ("string", Some(v)) if v.is_null() || v.is_string() => Some(v.clone()),
                ("boolean", Some(v)) if v.is_null() || v.is_boolean() => Some(v.clone()),
                _ => {
                    return gap(
                        "unsupported or malformed formula result is not an observed scalar null",
                    );
                }
            }
        }
        "relation" => {
            let Some(target) = &property.target else {
                return gap("related data-source identity not observed");
            };
            let Some(items) = body.get("relation").and_then(Value::as_array) else {
                return gap("relation payload missing");
            };
            let mut targets = vec![];
            let mut identities = BTreeSet::new();
            for item in items {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    return gap("relation target identity missing");
                };
                if !identities.insert(id) {
                    return gap("duplicate relation target identity");
                }
                targets.push(RecordRef {
                    data_source: target.clone(),
                    id: id.into(),
                });
            }
            if body.get("has_more").and_then(Value::as_bool) != Some(false) {
                return FieldObservation {
                    value: None,
                    gap: Some(
                        "relation enumeration is truncated or its completeness is unobserved"
                            .into(),
                    ),
                    partial_reference_members: Some(targets),
                };
            }
            return FieldObservation {
                value: Some(SourceValue::References(targets)),
                gap: None,
                partial_reference_members: None,
            };
        }
        _ => None,
    };
    match scalar {
        Some(value) => FieldObservation {
            value: Some(SourceValue::Scalar(value)),
            gap: None,
            partial_reference_members: None,
        },
        None => gap(format!("unsupported property family: {}", property.kind)),
    }
}

pub(crate) fn supported_kind(kind: &str) -> bool {
    matches!(
        kind,
        "title" | "rich_text" | "checkbox" | "number" | "relation" | "formula"
    )
}

fn parse_property_reply(body: &Value, schema: &SourceProperty) -> FieldObservation {
    if body.get("object").and_then(Value::as_str) != Some("list") {
        if body.get("id").and_then(Value::as_str) != Some(schema.id.as_str()) {
            return gap("property reply has a different identity");
        }
        return parse_field(body, schema);
    }
    if body.get("has_more").and_then(Value::as_bool) != Some(false) {
        return gap("native property query is incomplete");
    }
    let Some(items) = body.get("results").and_then(Value::as_array) else {
        return gap("property list has no result array");
    };
    if schema.kind == "relation" {
        let Some(target) = &schema.target else {
            return gap("related source identity unavailable");
        };
        let mut targets = Vec::new();
        let mut seen = BTreeSet::new();
        for item in items {
            if item.get("id").and_then(Value::as_str) != Some(schema.id.as_str())
                || item.get("type").and_then(Value::as_str) != Some("relation")
            {
                return gap("property page item has a different identity or type");
            }
            let Some(id) = item.pointer("/relation/id").and_then(Value::as_str) else {
                return gap("property relation target identity unavailable");
            };
            if !seen.insert(id) {
                return gap("duplicate relation target across property pages");
            }
            targets.push(RecordRef {
                data_source: target.clone(),
                id: id.into(),
            });
        }
        return FieldObservation {
            value: Some(SourceValue::References(targets)),
            gap: None,
            partial_reference_members: None,
        };
    }
    if matches!(schema.kind.as_str(), "title" | "rich_text") {
        let mut merged = serde_json::json!({"type":schema.kind});
        let mut content = Vec::new();
        for item in items {
            let Some(value) = item.get(&schema.kind) else {
                return gap("text property page item is malformed");
            };
            content.push(value.clone());
        }
        merged[&schema.kind] = Value::Array(content);
        return parse_field(&merged, schema);
    }
    gap("unsupported paginated property reply")
}

pub(crate) fn int32(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    if number.is_finite()
        && number.fract() == 0.0
        && number >= i32::MIN as f64
        && number <= i32::MAX as f64
    {
        let integer = number as i64;
        same_scalar(value, &Value::from(integer)).then_some(integer)
    } else {
        None
    }
}

pub(crate) fn same_scalar(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Number(a), Value::Number(b)) => crate::numeric::equal(a, b),
        _ => expected == actual,
    }
}

/// Independent narrow recognition, not migration's parser or expected-answer evaluator.
pub(crate) fn doubled_property(expression: &str) -> Option<String> {
    let rest = expression
        .trim()
        .strip_prefix("prop")?
        .trim_start()
        .strip_prefix('(')?
        .trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut escaped = false;
    let mut end = None;
    for (index, ch) in rest.char_indices().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            end = Some(index + 1);
            break;
        }
    }
    let end = end?;
    let name: String = serde_json::from_str(&rest[..end]).ok()?;
    let rest = rest[end..]
        .trim_start()
        .strip_prefix(')')?
        .trim_start()
        .strip_prefix('*')?
        .trim();
    if rest == "2" { Some(name) } else { None }
}

fn admitted_record<'a>(source: &'a SourceData, record: &RecordRef) -> Result<&'a SourceTable> {
    let table = source
        .tables
        .get(&record.data_source)
        .context("trace record is outside selected source scope")?;
    ensure!(
        table.records.contains_key(&record.id),
        "trace record was not captured in its declared data source"
    );
    Ok(table)
}

fn edit_matches(edit: &Edit, value: &SourceValue) -> bool {
    match (edit, value) {
        (Edit::SetField { value, .. }, SourceValue::Scalar(observed)) => {
            same_scalar(value, observed)
        }
        (Edit::SetReference { target, .. }, SourceValue::References(observed)) => match target {
            Some(target) => observed == std::slice::from_ref(target),
            None => observed.is_empty(),
        },
        (Edit::SetReferences { targets, .. }, SourceValue::References(observed)) => {
            let expected: BTreeSet<_> = targets.iter().collect();
            let actual: BTreeSet<_> = observed.iter().collect();
            targets.len() <= crate::references::MAX_TARGETS
                && expected.len() == targets.len()
                && actual.len() == observed.len()
                && expected == actual
        }
        _ => false,
    }
}

fn request_edit_value(
    body: &Value,
    schema: &SourceProperty,
    profile: BehaviorProfile,
) -> Result<SourceValue> {
    let object = body
        .as_object()
        .context("edit property request must be an object")?;
    ensure!(
        object
            .keys()
            .all(|key| key == &schema.kind || key == "type")
            && object
                .get("type")
                .is_none_or(|value| value.as_str() == Some(schema.kind.as_str())),
        "edit request includes an undeclared property effect or type"
    );
    let value = object
        .get(&schema.kind)
        .context("edit request lacks its declared property value")?;
    match schema.kind.as_str() {
        "number" => {
            ensure!(
                value.is_null() || value.is_number(),
                "number edit payload has the wrong value type"
            );
            Ok(SourceValue::Scalar(value.clone()))
        }
        "checkbox" => {
            ensure!(
                value.is_boolean(),
                "checkbox edit payload has the wrong value type"
            );
            Ok(SourceValue::Scalar(value.clone()))
        }
        "title" | "rich_text" => {
            let mut text = String::new();
            for segment in value
                .as_array()
                .context("text edit payload is not an array")?
            {
                let object = segment
                    .as_object()
                    .context("text edit segment is not an object")?;
                ensure!(
                    object
                        .keys()
                        .all(|key| matches!(key.as_str(), "type" | "text"))
                        && object
                            .get("type")
                            .is_none_or(|value| value.as_str() == Some("text")),
                    "text edit has an undeclared segment or formatting effect"
                );
                let content = object
                    .get("text")
                    .and_then(Value::as_object)
                    .context("text edit segment has no text payload")?;
                ensure!(
                    content.keys().all(|key| key == "content" || key == "link")
                        && content.get("link").is_none_or(Value::is_null),
                    "text edit has an undeclared link effect"
                );
                text.push_str(
                    content
                        .get("content")
                        .and_then(Value::as_str)
                        .context("text edit content is not a string")?,
                );
            }
            Ok(SourceValue::Scalar(Value::String(text)))
        }
        "relation" => {
            let target = schema
                .target
                .as_ref()
                .context("relation edit has no captured target data source")?;
            let mut targets = Vec::new();
            for item in value
                .as_array()
                .context("relation edit payload is not an array")?
            {
                let object = item
                    .as_object()
                    .context("relation edit target is not an object")?;
                ensure!(
                    object.len() == 1 && object.contains_key("id"),
                    "relation edit includes an undeclared target effect"
                );
                targets.push(RecordRef {
                    data_source: target.clone(),
                    id: object["id"]
                        .as_str()
                        .context("relation target is not an identity")?
                        .into(),
                });
            }
            ensure!(
                targets.len()
                    <= if profile.is_legacy() {
                        1
                    } else {
                        crate::references::MAX_TARGETS
                    },
                "relation edit exceeds the declared target family"
            );
            let distinct: BTreeSet<_> = targets.iter().collect();
            ensure!(
                distinct.len() == targets.len(),
                "relation edit repeats a target identity"
            );
            Ok(SourceValue::References(targets))
        }
        _ => bail!("edit request is outside the admitted property family"),
    }
}

pub(crate) fn native_trace_queries_with_profile(
    store: &ObjectStore,
    source: &SourceData,
    trace: &SourceTraceEvidence,
    profile: BehaviorProfile,
) -> Result<Vec<SourceValue>> {
    match profile {
        BehaviorProfile::LegacyV0 => native_trace_queries(store, source, trace),
        BehaviorProfile::RefListV1 => trace_v1::queries(store, source, trace),
    }
}

pub(crate) fn native_trace_queries(
    store: &ObjectStore,
    source: &SourceData,
    trace: &SourceTraceEvidence,
) -> Result<Vec<SourceValue>> {
    ensure!(
        trace.format_version == FORMAT_VERSION
            && trace.origin == EvidenceOrigin::Native
            && !trace.obligation.is_empty()
            && trace
                .assumptions
                .iter()
                .all(|a| !a.to_ascii_lowercase().contains("synthetic")),
        "trace is not admitted native evidence"
    );
    ensure!(
        trace.observations.len() == trace.steps.len(),
        "native trace must retain exactly one receipt per step"
    );
    let mut indices = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for receipt in &trace.observations {
        ensure!(
            !receipt.id.is_empty() && ids.insert(&receipt.id),
            "native trace receipt IDs are empty or duplicate"
        );
        let ObservationKind::SourceTrace {
            trace: binding,
            step,
        } = &receipt.kind
        else {
            bail!("native trace includes a receipt of the wrong observation kind");
        };
        ensure!(
            binding == &trace.obligation
                && *step < trace.steps.len()
                && indices.insert(*step, receipt).is_none(),
            "native receipt trace/step binding is wrong or duplicate"
        );
        for header in receipt
            .request
            .headers
            .keys()
            .chain(receipt.response.headers.keys())
        {
            ensure!(
                !matches!(
                    header.to_ascii_lowercase().as_str(),
                    "authorization" | "cookie" | "set-cookie" | "proxy-authorization"
                ),
                "native trace contains credential-bearing headers"
            );
        }
        let versions: Vec<_> = receipt
            .request
            .headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("Notion-Version"))
            .collect();
        ensure!(
            versions.len() == 1 && versions[0].1 == &source.manifest.api_version,
            "native trace request version does not match captured source semantics"
        );
        ensure!(
            receipt.request.query.is_empty() && receipt.enumeration.is_none(),
            "native trace requires a single complete request for each step"
        );
    }
    let mut previous_time = source.manifest.interval.finished_ms;
    let mut values = Vec::new();
    for (step, action) in trace.steps.iter().enumerate() {
        let receipt = indices.get(&step).context("native step receipt absent")?;
        ensure!(
            receipt.observed_ms >= previous_time,
            "native step observation times are not monotonic after capture"
        );
        previous_time = receipt.observed_ms;
        ensure!(
            (200..300).contains(&receipt.response.status),
            "native step response was unsuccessful"
        );
        let body: Value = store.read_json(&receipt.response.body)?;
        match action {
            TraceStep::Query {
                query: Query::RecordExists { record },
            } => {
                admitted_record(source, record)?;
                ensure!(
                    receipt.request.method == "GET"
                        && receipt.request.body.is_none()
                        && receipt.request.path == format!("/v1/pages/{}", record.id)
                        && body.get("id").and_then(Value::as_str) == Some(record.id.as_str())
                        && body
                            .pointer("/parent/data_source_id")
                            .and_then(Value::as_str)
                            == Some(record.data_source.as_str()),
                    "native existence receipt binding mismatch"
                );
                values.push(SourceValue::Scalar(Value::Bool(true)));
            }
            TraceStep::Query { query } => {
                let (record, property, reference) = match query {
                    Query::Field { record, property } => (record, property, false),
                    Query::Reference { record, property } => (record, property, true),
                    Query::RecordExists { .. } => unreachable!(),
                };
                let table = admitted_record(source, record)?;
                ensure!(
                    receipt.request.method == "GET"
                        && receipt.request.body.is_none()
                        && receipt.request.path
                            == format!("/v1/pages/{}/properties/{property}", record.id),
                    "native query receipt path does not bind the declared object/property"
                );
                let schema = table
                    .properties
                    .get(property)
                    .context("native query has no source schema binding")?;
                ensure!(
                    reference == (schema.kind == "relation"),
                    "native query kind disagrees with captured property kind"
                );
                let value = parse_property_reply(&body, schema)
                    .value
                    .context("native query value is not independently interpretable")?;
                if let SourceValue::References(targets) = &value {
                    for target in targets {
                        admitted_record(source, target)?;
                    }
                }
                values.push(value);
            }
            TraceStep::Edit { edit } => {
                let (record, property_id) = match edit {
                    Edit::SetField {
                        record, property, ..
                    }
                    | Edit::SetReference {
                        record, property, ..
                    }
                    | Edit::SetReferences {
                        record, property, ..
                    } => (record, property),
                };
                let table = admitted_record(source, record)?;
                let schema = table
                    .properties
                    .get(property_id)
                    .context("native edit has no schema identity")?;
                match edit {
                    Edit::SetReference { target, .. } => {
                        ensure!(
                            schema.kind == "relation",
                            "reference edit targets a nonrelation property"
                        );
                        if let Some(target) = target {
                            ensure!(
                                schema.target.as_deref() == Some(target.data_source.as_str()),
                                "reference edit targets a different source data source"
                            );
                            admitted_record(source, target)?;
                        }
                    }
                    Edit::SetField { .. } => ensure!(
                        matches!(
                            schema.kind.as_str(),
                            "number" | "title" | "rich_text" | "checkbox"
                        ),
                        "scalar edit is outside the supported family"
                    ),
                    Edit::SetReferences { .. } => {
                        bail!("multi-target edits require the declared v1 behavior profile")
                    }
                }
                ensure!(
                    receipt.request.method == "PATCH"
                        && receipt.request.path == format!("/v1/pages/{}", record.id)
                        && body.get("id").and_then(Value::as_str) == Some(record.id.as_str())
                        && body
                            .pointer("/parent/data_source_id")
                            .and_then(Value::as_str)
                            == Some(record.data_source.as_str()),
                    "native edit receipt binding mismatch"
                );
                let request = receipt
                    .request
                    .body
                    .as_ref()
                    .and_then(Value::as_object)
                    .context("native edit request body absent")?;
                ensure!(
                    request.len() == 1 && request.contains_key("properties"),
                    "native edit request includes undeclared effects"
                );
                let updates = request["properties"]
                    .as_object()
                    .context("native edit properties payload is not an object")?;
                ensure!(
                    updates.len() == 1,
                    "native edit request must modify exactly its declared property"
                );
                let (key, requested) = updates
                    .iter()
                    .next()
                    .context("native property update missing")?;
                let matching_properties: Vec<_> = table
                    .properties
                    .values()
                    .filter(|property| &property.id == key || &property.name == key)
                    .collect();
                ensure!(
                    matching_properties.len() == 1 && matching_properties[0].id == *property_id,
                    "native edit request updates a different or ambiguous property"
                );
                ensure!(
                    edit_matches(
                        edit,
                        &request_edit_value(requested, schema, BehaviorProfile::LegacyV0)?
                    ),
                    "native request payload differs from the declared edit"
                );
                let actual: Vec<_> = body
                    .get("properties")
                    .and_then(Value::as_object)
                    .context("native edit response omits properties")?
                    .values()
                    .filter(|value| {
                        value.get("id").and_then(Value::as_str) == Some(property_id.as_str())
                    })
                    .collect();
                ensure!(
                    actual.len() == 1,
                    "native edit response omits or duplicates the edited property identity"
                );
                let actual = parse_field(actual[0], schema)
                    .value
                    .context("native edit response is not interpretable")?;
                ensure!(
                    edit_matches(edit, &actual),
                    "native edit response does not establish the declared edit"
                );
            }
        }
    }
    ensure!(!values.is_empty(), "native trace has no observed query");
    Ok(values)
}
