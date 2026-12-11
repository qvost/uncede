//! Route-private decoding. Checking deliberately has its own Notion interpretation.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uncede_artifact::{
    BehaviorContract, BehaviorProfile, CaptureManifest, Digest, Disposition, Edit, ObjectStore,
    ObservationKind, PropertyMapping, Query, RowMapping, Scenario, TableMapping, TraceStep,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub format_version: u32,
    pub capture: Digest,
    pub contract: Digest,
    #[serde(default, skip_serializing_if = "BehaviorProfile::is_legacy")]
    pub behavior_profile: BehaviorProfile,
    pub compiler: String,
    pub rules: String,
    #[serde(default, skip_serializing_if = "DestinationRowOrder::is_default")]
    pub destination_row_order: DestinationRowOrder,
    pub materialize_unsupported_formulas: bool,
    pub blockers: Vec<String>,
    pub disclosures: Vec<String>,
    pub tables: Vec<PlannedTable>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DestinationRowOrder {
    #[default]
    SourceId,
    ReverseSourceId,
}

impl DestinationRowOrder {
    fn is_default(&self) -> bool {
        *self == Self::SourceId
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlannedTable {
    pub mapping: TableMapping,
    pub columns: Vec<Column>,
    pub rows: Vec<DesiredRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Column {
    pub id: String,
    pub label: String,
    pub kind: ColumnKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ColumnKind {
    Text,
    Numeric,
    Bool,
    Reference { table: String },
    ReferenceList { table: String },
    Double { operand: String },
}

impl ColumnKind {
    pub(crate) fn reference_default(&self) -> Option<Value> {
        match self {
            Self::Reference { .. } => Some(json!(0)),
            Self::ReferenceList { .. } => Some(Value::Null),
            _ => None,
        }
    }
}

impl Column {
    pub fn grist_definition(&self) -> Value {
        let (kind, formula) = match &self.kind {
            ColumnKind::Text => ("Text".to_owned(), String::new()),
            ColumnKind::Numeric => ("Numeric".to_owned(), String::new()),
            ColumnKind::Bool => ("Bool".to_owned(), String::new()),
            ColumnKind::Reference { table } => (format!("Ref:{table}"), String::new()),
            ColumnKind::ReferenceList { table } => (format!("RefList:{table}"), String::new()),
            ColumnKind::Double { operand } => ("Numeric".to_owned(), format!("${operand} * 2")),
        };
        json!({"id":self.id,"label":self.label,"type":kind,
            "isFormula":!formula.is_empty(),"formula":formula})
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DesiredRow {
    pub id: i64,
    pub fields: BTreeMap<String, Value>,
    pub references: BTreeMap<String, Value>,
}

#[derive(Clone)]
struct Property {
    id: String,
    name: String,
    kind: String,
    raw: Value,
}

struct SourceTable {
    id: String,
    name: String,
    properties: Vec<Property>,
    rows: BTreeMap<String, Value>,
}

struct DecodedCapture {
    tables: Vec<SourceTable>,
    blockers: Vec<String>,
}

fn required_property(contract: &BehaviorContract, table: &str, property: &str) -> bool {
    let query_matches = |q: &Query| match q {
        Query::Field {
            record,
            property: p,
        }
        | Query::Reference {
            record,
            property: p,
        } => record.data_source == table && p == property,
        _ => false,
    };
    contract
        .obligations
        .iter()
        .filter(|o| o.required)
        .any(|o| match &o.scenario {
            Scenario::Snapshot { query } => query_matches(query),
            Scenario::EditTrace { steps } => steps.iter().any(|step| match step {
                TraceStep::Query { query } => query_matches(query),
                TraceStep::Edit { edit } => match edit {
                    Edit::SetField {
                        record,
                        property: p,
                        ..
                    }
                    | Edit::SetReference {
                        record,
                        property: p,
                        ..
                    }
                    | Edit::SetReferences {
                        record,
                        property: p,
                        ..
                    } => record.data_source == table && p == property,
                },
            }),
            Scenario::Capability {
                data_source,
                property: p,
                ..
            } => data_source.as_deref() == Some(table) && p.as_deref() == Some(property),
        })
}

fn field<'a>(row: &'a Value, id: &str) -> Option<&'a Value> {
    row.get("properties")?
        .as_object()?
        .values()
        .find(|v| v.get("id").and_then(Value::as_str) == Some(id))
}

fn text(value: &Value) -> Result<Value> {
    let parts = value.as_array().context("text value is not an array")?;
    let mut result = String::new();
    for part in parts {
        result.push_str(
            part.get("plain_text")
                .and_then(Value::as_str)
                .or_else(|| part.pointer("/text/content").and_then(Value::as_str))
                .context("text item has no retained plain text")?,
        );
    }
    Ok(Value::String(result))
}

fn scalar(raw: &Value, kind: &str) -> Result<Value> {
    ensure!(
        raw.get("type").and_then(Value::as_str) == Some(kind),
        "property value type disagrees with schema"
    );
    let value = raw.get(kind).context("property value is missing")?;
    match kind {
        "title" | "rich_text" => text(value),
        "number" => {
            ensure!(
                value.is_number() || value.is_null(),
                "invalid numeric value"
            );
            Ok(value.clone())
        }
        "checkbox" => {
            ensure!(value.is_boolean(), "invalid checkbox value");
            Ok(value.clone())
        }
        _ => bail!("unsupported scalar type"),
    }
}

fn formula_value(raw: &Value) -> Result<Value> {
    ensure!(
        raw.get("type").and_then(Value::as_str) == Some("formula"),
        "formula value type mismatch"
    );
    let value = raw.get("formula").context("missing formula result")?;
    match value.get("type").and_then(Value::as_str) {
        Some("number")
            if value
                .get("number")
                .is_some_and(|v| v.is_number() || v.is_null()) =>
        {
            Ok(value["number"].clone())
        }
        Some("string") if value.get("string").is_some_and(Value::is_string) => {
            Ok(value["string"].clone())
        }
        Some("boolean") if value.get("boolean").is_some_and(Value::is_boolean) => {
            Ok(value["boolean"].clone())
        }
        _ => bail!("unsupported or absent captured formula result"),
    }
}

// Accept only this reviewed grammar, including JSON string escaping. No source code is emitted.
fn double_operand(expression: &str) -> Option<String> {
    let expression = expression.trim();
    let rest = expression.strip_prefix("prop(")?;
    let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<String>();
    let name = stream.next()?.ok()?;
    let suffix = rest.get(stream.byte_offset()..)?.trim_start();
    let suffix = suffix
        .strip_prefix(')')?
        .trim_start()
        .strip_prefix('*')?
        .trim();
    (suffix == "2").then_some(name)
}

fn identifier(name: &str, used: &mut BTreeSet<String>, index: usize) -> String {
    let mut id: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(48)
        .collect();
    if id.is_empty()
        || !id.starts_with(|c: char| c.is_ascii_alphabetic())
        || id.starts_with("_grist")
    {
        id = format!("UncedeTable{index}");
    }
    // New documents have a default Table1. Never overwrite or remove it implicitly.
    if id == "Table1" || used.contains(&id) {
        id = format!("UncedeTable{index}");
    }
    while !used.insert(id.clone()) {
        id.push('_');
    }
    id
}

fn complete_series(
    receipts: &[&uncede_artifact::ObservationReceipt],
    store: &ObjectStore,
) -> Result<Vec<String>> {
    let mut gaps = Vec::new();
    if receipts.is_empty() {
        return Ok(vec![
            "selected source has no successful row observations".into(),
        ]);
    }
    for (index, receipt) in receipts.iter().enumerate() {
        ensure!(
            (200..300).contains(&receipt.response.status),
            "row observation failed"
        );
        let body: Value = store.read_json(&receipt.response.body)?;
        if let Some(status) = body.get("request_status")
            && status.get("type").and_then(Value::as_str) != Some("complete")
        {
            let reason = status
                .get("incomplete_reason")
                .and_then(Value::as_str)
                .unwrap_or("unrecognized native completion status");
            gaps.push(format!(
                "source enumeration is incomplete at {}: {reason}",
                receipt.id
            ));
        }
        let more = body
            .get("has_more")
            .and_then(Value::as_bool)
            .context("row completeness is unobserved")?;
        if let Some(enumeration) = &receipt.enumeration {
            ensure!(
                enumeration.ordinal as usize == index,
                "pagination ordinal gap"
            );
            ensure!(
                enumeration.has_more == more,
                "pagination receipt conflicts with raw response"
            );
            ensure!(
                enumeration.next_receipt.as_deref()
                    == receipts.get(index + 1).map(|r| r.id.as_str()),
                "pagination chain is incomplete"
            );
        } else {
            if receipts.len() != 1 || more {
                gaps.push(format!(
                    "pagination chain lacks complete receipts at {}",
                    receipt.id
                ));
            }
        }
        if more != (index + 1 < receipts.len()) {
            gaps.push(format!("enumeration is incomplete at {}", receipt.id));
        }
    }
    Ok(gaps)
}

/// Orders v1 row creation after every target row used by a non-empty RefList.
pub(crate) fn reference_insert_order(tables: &[PlannedTable]) -> Result<Vec<usize>> {
    let table_indexes: BTreeMap<_, _> = tables
        .iter()
        .enumerate()
        .map(|(index, table)| (table.mapping.destination_table.as_str(), index))
        .collect();
    ensure!(
        table_indexes.len() == tables.len(),
        "duplicate destination table identity in reference plan"
    );

    let mut dependents = vec![BTreeSet::new(); tables.len()];
    let mut dependency_counts = vec![0; tables.len()];
    for (source_index, source) in tables.iter().enumerate() {
        for column in &source.columns {
            let ColumnKind::ReferenceList { table: target } = &column.kind else {
                continue;
            };
            let has_targets = source.rows.iter().any(|row| {
                row.references
                    .get(&column.id)
                    .is_some_and(|value| match value.as_array() {
                        Some(items) if items.first().and_then(Value::as_str) == Some("L") => {
                            items.len() > 1
                        }
                        Some(_) => true,
                        None => !value.is_null(),
                    })
            });
            if !has_targets {
                continue;
            }
            let target_index = *table_indexes
                .get(target.as_str())
                .with_context(|| format!("RefList target table {target} is absent from plan"))?;
            if dependents[target_index].insert(source_index) {
                dependency_counts[source_index] += 1;
            }
        }
    }

    let mut ready: BTreeSet<_> = dependency_counts
        .iter()
        .enumerate()
        .filter_map(|(index, count)| (*count == 0).then_some(index))
        .collect();
    let mut order = Vec::with_capacity(tables.len());
    while let Some(index) = ready.iter().next().copied() {
        ready.remove(&index);
        order.push(index);
        for dependent in &dependents[index] {
            dependency_counts[*dependent] -= 1;
            if dependency_counts[*dependent] == 0 {
                ready.insert(*dependent);
            }
        }
    }
    ensure!(
        order.len() == tables.len(),
        "v1 RefList target dependencies contain a cycle; safe row insertion order is unavailable"
    );
    Ok(order)
}

fn decode(store: &ObjectStore, capture: &CaptureManifest) -> Result<DecodedCapture> {
    let mut tables = Vec::new();
    let mut blockers = Vec::new();
    let mut all_ids = BTreeSet::new();
    let selected: BTreeSet<_> = capture.scope.data_sources.iter().collect();
    ensure!(
        selected.len() == capture.scope.data_sources.len(),
        "duplicate selected source identity"
    );
    for receipt in &capture.observations {
        let source = match &receipt.kind {
            ObservationKind::Schema { data_source, .. }
            | ObservationKind::Rows { data_source }
            | ObservationKind::Property { data_source, .. }
            | ObservationKind::Access { data_source } => data_source,
            ObservationKind::SourceTrace { .. } => bail!(
                "source edit evidence cannot be substituted for original capture observations"
            ),
        };
        ensure!(
            selected.contains(source),
            "capture observation is outside selected source identities"
        );
        // A legitimate observation gap cannot hide malformed or corrupt evidence.
        let _: Value = store.read_json(&receipt.response.body)?;
    }
    for id in &capture.scope.data_sources {
        let schema_attempts: Vec<_> = capture
            .observations
            .iter()
            .filter(|r| {
                matches!(&r.kind,
            ObservationKind::Schema {data_source,..} if data_source == id)
            })
            .collect();
        let schemas: Vec<_> = schema_attempts
            .iter()
            .copied()
            .filter(|r| (200..300).contains(&r.response.status))
            .collect();
        if schemas.is_empty() {
            let attempts = schema_attempts
                .iter()
                .map(|r| format!("{} HTTP {}", r.id, r.response.status))
                .collect::<Vec<_>>()
                .join(", ");
            blockers.push(format!(
                "source {id} schema is unavailable; {}",
                if attempts.is_empty() {
                    "no schema receipt"
                } else {
                    &attempts
                }
            ));
        }
        let mut selected = None;
        let mut properties = Vec::new();
        for receipt in schemas {
            let body: Value = store.read_json(&receipt.response.body)?;
            ensure!(
                body.get("id").and_then(Value::as_str) == Some(id),
                "schema identity mismatch"
            );
            if let Some(previous) = &selected {
                let previous: &Value = previous;
                if previous.get("properties") != body.get("properties") {
                    blockers.push(format!(
                        "source {id} schema changed during capture at {}",
                        receipt.id
                    ));
                }
            }
            properties.clear();
            let mut property_ids = BTreeSet::new();
            for (name, raw) in body
                .get("properties")
                .and_then(Value::as_object)
                .context("invalid schema properties")?
            {
                let property_id = raw
                    .get("id")
                    .and_then(Value::as_str)
                    .context("missing stable property ID")?
                    .to_owned();
                ensure!(
                    !property_id.is_empty() && property_ids.insert(property_id.clone()),
                    "empty or duplicate property ID"
                );
                properties.push(Property {
                    id: property_id,
                    name: raw
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(name)
                        .to_owned(),
                    kind: raw
                        .get("type")
                        .and_then(Value::as_str)
                        .context("missing property type")?
                        .to_owned(),
                    raw: raw.clone(),
                });
            }
            selected = Some(body);
        }
        properties.sort_by(|a, b| a.id.cmp(&b.id));
        let mut receipts: Vec<_> = capture
            .observations
            .iter()
            .filter(|r| (200..300).contains(&r.response.status))
            .filter(|r| {
                matches!(&r.kind,
            ObservationKind::Rows {data_source} if data_source == id)
            })
            .collect();
        receipts.sort_by_key(|r| r.enumeration.as_ref().map(|e| e.ordinal).unwrap_or(0));
        for gap in complete_series(&receipts, store)? {
            blockers.push(format!("source {id}: {gap}"));
        }
        let mut rows = BTreeMap::new();
        for receipt in receipts {
            let body: Value = store.read_json(&receipt.response.body)?;
            for row in body
                .get("results")
                .and_then(Value::as_array)
                .context("invalid query results")?
            {
                let row_id = row
                    .get("id")
                    .and_then(Value::as_str)
                    .context("row has no identity")?
                    .to_owned();
                ensure!(
                    !row_id.is_empty() && all_ids.insert(row_id.clone()),
                    "empty or duplicate/conflicting source record observation"
                );
                ensure!(
                    row.pointer("/parent/data_source_id")
                        .and_then(Value::as_str)
                        == Some(id),
                    "record parent identity is absent or belongs to a different data source"
                );
                rows.insert(row_id, row.clone());
            }
        }
        ensure!(
            rows.len() <= 1_000_000,
            "Grist explicit row-ID domain exceeded"
        );
        let Some(schema) = selected else {
            continue;
        };
        let name = schema
            .get("title")
            .and_then(|v| text(v).ok())
            .and_then(|v| v.as_str().map(str::to_owned))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| format!("Table{}", tables.len() + 1));
        tables.push(SourceTable {
            id: id.clone(),
            name,
            properties,
            rows,
        });
    }
    Ok(DecodedCapture { tables, blockers })
}

fn relation_targets(
    store: &ObjectStore,
    capture: &CaptureManifest,
    table: &str,
    row: &str,
    property: &str,
    raw: &Value,
) -> Result<Vec<String>> {
    ensure!(
        raw.get("type").and_then(Value::as_str) == Some("relation"),
        "relation value type mismatch"
    );
    let inline: Vec<String> = raw
        .get("relation")
        .and_then(Value::as_array)
        .context("missing relation IDs")?
        .iter()
        .map(|v| {
            v.get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .context("invalid relation ID")
        })
        .collect::<Result<_>>()?;
    let mut receipts: Vec<_> = capture.observations.iter().filter(|r| (200..300).contains(&r.response.status)).filter(|r|matches!(&r.kind,
        ObservationKind::Property {data_source,page,property:p} if data_source==table && page==row && p==property)).collect();
    let inline_complete = raw.get("has_more").and_then(Value::as_bool) == Some(false);
    if receipts.is_empty() && inline_complete {
        return Ok(inline);
    }
    receipts.sort_by_key(|r| r.enumeration.as_ref().map(|e| e.ordinal).unwrap_or(0));
    let gaps = complete_series(&receipts, store)?;
    ensure!(gaps.is_empty(), "{}", gaps.join("; "));
    let mut targets = Vec::new();
    for receipt in receipts {
        let body: Value = store.read_json(&receipt.response.body)?;
        for item in body
            .get("results")
            .and_then(Value::as_array)
            .context("missing property items")?
        {
            targets.push(
                item.pointer("/relation/id")
                    .and_then(Value::as_str)
                    .context("invalid relation item")?
                    .to_owned(),
            );
        }
    }
    let inline_set: BTreeSet<_> = inline.iter().collect();
    let targets_set: BTreeSet<_> = targets.iter().collect();
    ensure!(
        inline_set.len() == inline.len() && targets_set.len() == targets.len(),
        "duplicate relation identity"
    );
    ensure!(
        inline_set.is_subset(&targets_set) && (!inline_complete || inline_set == targets_set),
        "relation property observations conflict with captured row"
    );
    Ok(targets)
}

pub fn lower(
    store: &ObjectStore,
    capture_ref: Digest,
    contract_ref: Digest,
    contract: &BehaviorContract,
    materialize: bool,
    destination_row_order: DestinationRowOrder,
) -> Result<Plan> {
    let capture: CaptureManifest = store.read_json(&capture_ref)?;
    capture.validate(store)?;
    ensure!(
        contract.capture == capture_ref && contract.format_version == 1,
        "contract does not bind this capture"
    );
    let decoded = decode(store, &capture)?;
    let executable = std::fs::read(std::env::current_exe()?)
        .context("cannot bind assessment to the current executable build")?;
    let mut plan = Plan {
        format_version: 1,
        capture: capture_ref,
        contract: contract_ref,
        behavior_profile: contract.behavior_profile,
        compiler: format!(
            "{}:executable:{}:source:{}",
            env!("CARGO_PKG_VERSION"),
            Digest::of(&executable),
            Digest::of(
                format!(
                    "{}{}{}{}{}{}",
                    include_str!("lib.rs"),
                    include_str!("lower.rs"),
                    include_str!("grist.rs"),
                    include_str!("journal.rs"),
                    include_str!("numeric.rs"),
                    include_str!("create.rs")
                )
                .as_bytes()
            )
        ),
        rules: "notion-grist-bounded-v1-numeric-double".into(),
        destination_row_order,
        materialize_unsupported_formulas: materialize,
        blockers: decoded.blockers,
        disclosures: capture
            .limits
            .iter()
            .map(|l| format!("{}: {}", l.code, l.detail))
            .chain(capture.assumptions.iter().cloned())
            .chain(std::iter::once(crate::create::RECOVERY_PREMISE.to_owned()))
            .collect(),
        tables: Vec::new(),
    };
    for limit in &capture.limits {
        plan.blockers.push(format!(
            "capture limit requires resolution before v0 writes: {}",
            limit.code
        ));
    }
    if !plan.blockers.is_empty() {
        return Ok(plan);
    }
    let sources = decoded.tables;
    let mut used = BTreeSet::new();
    let table_ids: BTreeMap<_, _> = sources
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), identifier(&t.name, &mut used, i + 1)))
        .collect();
    let row_ids: BTreeMap<_, _> = sources
        .iter()
        .flat_map(|t| {
            t.rows.keys().enumerate().map(|(i, id)| {
                let row = match destination_row_order {
                    DestinationRowOrder::SourceId => i + 1,
                    DestinationRowOrder::ReverseSourceId => t.rows.len() - i,
                };
                ((t.id.clone(), id.clone()), row as i64)
            })
        })
        .collect();
    for source in &sources {
        let columns: BTreeMap<_, _> = source
            .properties
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.clone(), format!("P{}", i + 1)))
            .collect();
        let mut table = PlannedTable {
            mapping: TableMapping {
                source_data_source: source.id.clone(),
                destination_table: table_ids[&source.id].clone(),
                properties: Vec::new(),
                rows: source
                    .rows
                    .keys()
                    .map(|id| RowMapping {
                        source_record: id.clone(),
                        destination_row: row_ids[&(source.id.clone(), id.clone())],
                    })
                    .collect(),
            },
            columns: vec![Column {
                id: "UncedeSourceId".into(),
                label: "Source record ID".into(),
                kind: ColumnKind::Text,
            }],
            rows: Vec::new(),
        };
        let mut values: BTreeMap<String, BTreeMap<String, Value>> = source
            .rows
            .keys()
            .map(|id| (id.clone(), BTreeMap::new()))
            .collect();
        let mut references = values.clone();
        for property in &source.properties {
            let column = columns[&property.id].clone();
            let mut disposition = Disposition::Native;
            let result: Result<ColumnKind> = (|| {
                let kind = match property.kind.as_str() {
                    "title" | "rich_text" => ColumnKind::Text,
                    "number" => ColumnKind::Numeric,
                    "checkbox" => ColumnKind::Bool,
                    "relation" => {
                        let target = property
                            .raw
                            .pointer("/relation/data_source_id")
                            .and_then(Value::as_str)
                            .or_else(|| {
                                property
                                    .raw
                                    .pointer("/relation/database_id")
                                    .and_then(Value::as_str)
                            })
                            .context("relation target schema is unobserved")?;
                        let target_table = table_ids
                            .get(target)
                            .context("relation target is outside captured scope")?;
                        for (id, row) in &source.rows {
                            let raw =
                                field(row, &property.id).context("relation value is unobserved")?;
                            let targets = relation_targets(
                                store,
                                &capture,
                                &source.id,
                                id,
                                &property.id,
                                raw,
                            )?;
                            let value = match contract.behavior_profile {
                                BehaviorProfile::LegacyV0 => {
                                    ensure!(
                                        targets.len() <= 1,
                                        "multi-reference relation is outside v0"
                                    );
                                    json!(match targets.first() {
                                        Some(id) =>
                                            *row_ids.get(&(target.to_owned(), id.clone())).context(
                                                "relation target is unobserved or inaccessible"
                                            )?,
                                        None => 0,
                                    })
                                }
                                BehaviorProfile::RefListV1 => {
                                    ensure!(
                                        targets.len() <= 100,
                                        "relation exceeds the declared 100-target membership bound"
                                    );
                                    let distinct: BTreeSet<_> = targets.iter().collect();
                                    ensure!(
                                        distinct.len() == targets.len(),
                                        "duplicate relation identity"
                                    );
                                    let mut rows =
                                        targets
                                            .iter()
                                            .map(|id| {
                                                row_ids
                                        .get(&(target.to_owned(), id.clone())).copied()
                                        .context("relation target is unobserved or inaccessible")
                                            })
                                            .collect::<Result<Vec<_>>>()?;
                                    rows.sort_unstable();
                                    if rows.is_empty() {
                                        Value::Null
                                    } else {
                                        let mut encoded = vec![json!("L")];
                                        encoded.extend(rows.into_iter().map(Value::from));
                                        Value::Array(encoded)
                                    }
                                }
                            };
                            references
                                .get_mut(id)
                                .unwrap()
                                .insert(column.clone(), value);
                        }
                        match contract.behavior_profile {
                            BehaviorProfile::LegacyV0 => ColumnKind::Reference {
                                table: target_table.clone(),
                            },
                            BehaviorProfile::RefListV1 => ColumnKind::ReferenceList {
                                table: target_table.clone(),
                            },
                        }
                    }
                    "formula" => {
                        let expression = property
                            .raw
                            .pointer("/formula/expression")
                            .and_then(Value::as_str)
                            .context("formula expression is unobserved")?;
                        let operand = double_operand(expression).and_then(|name| {
                            source
                                .properties
                                .iter()
                                .find(|p| p.name == name && p.kind == "number")
                        });
                        let operand = if let Some(operand) = operand {
                            let mut supported = true;
                            for row in source.rows.values() {
                                let value = scalar(
                                    field(row, &operand.id)
                                        .context("formula operand is unobserved")?,
                                    "number",
                                )?;
                                supported &= crate::numeric::int32(&value).is_some();
                            }
                            ensure!(
                                supported || materialize,
                                "formula operand outside declared exact integer domain"
                            );
                            supported.then_some(operand)
                        } else {
                            None
                        };
                        if let Some(operand) = operand {
                            ColumnKind::Double {
                                operand: columns[&operand.id].clone(),
                            }
                        } else if materialize {
                            let mut kind = None;
                            for (id, row) in &source.rows {
                                let value = formula_value(
                                    field(row, &property.id)
                                        .context("formula result is unobserved")?,
                                )?;
                                let current = if value.is_number() || value.is_null() {
                                    ColumnKind::Numeric
                                } else if value.is_boolean() {
                                    ColumnKind::Bool
                                } else {
                                    ColumnKind::Text
                                };
                                ensure!(
                                    kind.as_ref().is_none_or(|k| k == &current),
                                    "mixed materialized formula result types"
                                );
                                kind = Some(current);
                                values.get_mut(id).unwrap().insert(column.clone(), value);
                            }
                            disposition=Disposition::Materialized{reason:"explicitly retained captured result; no recalculation preservation claim".into()};
                            kind.unwrap_or(ColumnKind::Numeric)
                        } else {
                            bail!("unsupported formula requires an explicit materialization choice")
                        }
                    }
                    _ => bail!("unsupported property type {}", property.kind),
                };
                if matches!(
                    property.kind.as_str(),
                    "title" | "rich_text" | "number" | "checkbox"
                ) {
                    for (id, row) in &source.rows {
                        values.get_mut(id).unwrap().insert(
                            column.clone(),
                            scalar(
                                field(row, &property.id).context("property value is unobserved")?,
                                &property.kind,
                            )?,
                        );
                    }
                }
                Ok(kind)
            })();
            match result {
                Ok(kind) => table.columns.push(Column {
                    id: column.clone(),
                    label: property.name.clone(),
                    kind,
                }),
                Err(error) => {
                    let reason = format!("{} / {}: {error}", source.id, property.id);
                    plan.disclosures.push(reason.clone());
                    if required_property(contract, &source.id, &property.id) {
                        plan.blockers.push(reason.clone());
                    }
                    disposition = Disposition::Omitted { reason };
                    for row in values.values_mut() {
                        row.remove(&column);
                    }
                    for row in references.values_mut() {
                        row.remove(&column);
                    }
                }
            }
            table.mapping.properties.push(PropertyMapping {
                source_property: property.id.clone(),
                destination_column: column,
                disposition,
            });
        }
        for (id, mut fields) in values {
            fields.insert("UncedeSourceId".into(), json!(id));
            table.rows.push(DesiredRow {
                id: row_ids[&(source.id.clone(), id.clone())],
                fields,
                references: references.remove(&id).unwrap_or_default(),
            });
        }
        plan.tables.push(table);
    }
    if plan.behavior_profile == BehaviorProfile::RefListV1
        && let Err(error) = reference_insert_order(&plan.tables)
    {
        plan.blockers.push(error.to_string());
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricted_parser_never_emits_source_code() {
        assert_eq!(
            double_operand("prop(\"Estimate\") * 2"),
            Some("Estimate".into())
        );
        assert_eq!(double_operand("prop(\"a\\\"b\")*2"), Some("a\"b".into()));
        for expression in [
            "prop(\"Estimate\") * 2; evil()",
            "__import__('os')",
            "prop(\"Estimate\") * 20",
            "prop(\"Estimate\") * 2.0",
        ] {
            assert_eq!(double_operand(expression), None);
        }
    }
    #[test]
    fn double_results_use_numeric_instead_of_int() {
        let column = Column {
            id: "P2".into(),
            label: "Double".into(),
            kind: ColumnKind::Double {
                operand: "P1".into(),
            },
        };
        assert_eq!(column.grist_definition()["type"], "Numeric");
        assert_eq!(column.grist_definition()["formula"], "$P1 * 2");
    }
}
