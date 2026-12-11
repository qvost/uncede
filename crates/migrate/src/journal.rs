use crate::{
    grist::{
        GristConnection, Head, MAX_JSON_REQUEST_BYTES, RemoteColumn, RemoteState, RemoteTable,
    },
    lower::{Column, ColumnKind, DesiredRow, Plan, PlannedTable, reference_insert_order},
    numeric::number_equal,
};
use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    path::Path,
};
use uncede_artifact::{BehaviorProfile, Digest, now_ms};

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Effect {
    CreateTable {
        table: String,
        columns: Vec<Column>,
    },
    AddColumn {
        table: String,
        column: Column,
    },
    InsertRows {
        table: String,
        columns: Vec<Column>,
        rows: Vec<DesiredRow>,
        #[serde(default, skip_serializing_if = "is_false")]
        include_references: bool,
    },
    PatchReferences {
        table: String,
        rows: Vec<DesiredRow>,
    },
}

const MAX_BATCH_ROWS: usize = 10_000;

fn apply_request_size(action: &Value) -> Result<usize> {
    Ok(serde_json::to_vec(&[action])?.len())
}

fn empty_state() -> RemoteState {
    RemoteState {
        head: Head {
            number: 0,
            hash: String::new(),
        },
        tables: BTreeMap::new(),
    }
}

// These placeholders only reserve request bytes. They are never source answers,
// executable writes, or checking evidence. Runtime serialization is checked again.
fn reference_sizing_state(table: &PlannedTable, rows: &[DesiredRow]) -> RemoteState {
    let mut state = empty_state();
    let reserve = Value::String("0".repeat(64));
    let rows = rows
        .iter()
        .map(|row| {
            let mut fields = row.fields.clone();
            for column in &table.columns {
                fields
                    .entry(column.id.clone())
                    .or_insert_with(|| match column.kind {
                        ColumnKind::Double { .. } => reserve.clone(),
                        ColumnKind::Reference { .. } => json!(0),
                        ColumnKind::ReferenceList { .. } => Value::Null,
                        _ => Value::Null,
                    });
            }
            fields.insert("manualSort".into(), reserve.clone());
            (row.id, fields)
        })
        .collect();
    state.tables.insert(
        table.mapping.destination_table.clone(),
        RemoteTable {
            columns: BTreeMap::new(),
            rows,
        },
    );
    state
}

fn append_row_batch(
    result: &mut Vec<Effect>,
    table: &PlannedTable,
    rows: &[DesiredRow],
    patch_references: bool,
    include_references: bool,
) -> Result<()> {
    let effect = if patch_references {
        Effect::PatchReferences {
            table: table.mapping.destination_table.clone(),
            rows: rows.to_vec(),
        }
    } else {
        Effect::InsertRows {
            table: table.mapping.destination_table.clone(),
            columns: table.columns.clone(),
            rows: rows.to_vec(),
            include_references,
        }
    };
    let before = if patch_references {
        reference_sizing_state(table, rows)
    } else {
        empty_state()
    };
    if apply_request_size(&effect.action(&before)?)? <= MAX_JSON_REQUEST_BYTES {
        result.push(effect);
        return Ok(());
    }
    ensure!(
        rows.len() > 1,
        "a single destination row exceeds the 1 MiB request bound, including conditional reference preconditions"
    );
    let (left, right) = rows.split_at(rows.len() / 2);
    append_row_batch(result, table, left, patch_references, include_references)?;
    append_row_batch(result, table, right, patch_references, include_references)
}

pub(crate) fn effects(plan: &Plan) -> Result<Vec<Effect>> {
    let mut result = Vec::new();
    for table in &plan.tables {
        result.push(Effect::CreateTable {
            table: table.mapping.destination_table.clone(),
            columns: table
                .columns
                .iter()
                .filter(|c| c.kind.reference_default().is_none())
                .cloned()
                .collect(),
        });
    }
    for table in &plan.tables {
        for column in &table.columns {
            if column.kind.reference_default().is_some() {
                result.push(Effect::AddColumn {
                    table: table.mapping.destination_table.clone(),
                    column: column.clone(),
                });
            }
        }
    }
    if plan.behavior_profile == BehaviorProfile::RefListV1 {
        for index in reference_insert_order(&plan.tables)? {
            let table = &plan.tables[index];
            for rows in table.rows.chunks(MAX_BATCH_ROWS) {
                append_row_batch(&mut result, table, rows, false, true)?;
            }
        }
    } else {
        for table in &plan.tables {
            for rows in table.rows.chunks(MAX_BATCH_ROWS) {
                append_row_batch(&mut result, table, rows, false, false)?;
            }
        }
        for table in &plan.tables {
            let rows: Vec<_> = table
                .rows
                .iter()
                .filter(|r| {
                    r.references
                        .values()
                        .any(|v| !v.is_null() && v.as_i64() != Some(0))
                })
                .cloned()
                .collect();
            for rows in rows.chunks(MAX_BATCH_ROWS) {
                append_row_batch(&mut result, table, rows, true, false)?;
            }
        }
    }
    for effect in &result {
        if matches!(
            effect,
            Effect::CreateTable { .. } | Effect::AddColumn { .. }
        ) {
            ensure!(
                apply_request_size(&effect.action(&empty_state())?)? <= MAX_JSON_REQUEST_BYTES,
                "destination schema action exceeds the 1 MiB request bound"
            );
        }
    }
    Ok(result)
}

impl Effect {
    fn table(&self) -> &str {
        match self {
            Self::CreateTable { table, .. }
            | Self::AddColumn { table, .. }
            | Self::InsertRows { table, .. }
            | Self::PatchReferences { table, .. } => table,
        }
    }
    fn action(&self, before: &RemoteState) -> Result<Value> {
        Ok(match self {
            Self::CreateTable { table, columns } => json!([
                "AddTable",
                table,
                columns
                    .iter()
                    .map(Column::grist_definition)
                    .collect::<Vec<_>>()
            ]),
            Self::AddColumn { table, column } => {
                json!(["AddColumn", table, column.id, column.grist_definition()])
            }
            Self::InsertRows {
                table,
                columns,
                rows,
                include_references,
            } => {
                let fields: BTreeMap<_, _> = columns
                    .iter()
                    .filter(|c| !matches!(c.kind, ColumnKind::Double { .. }))
                    .map(|column| {
                        let values: Vec<_> = rows
                            .iter()
                            .map(|row| {
                                let reference = include_references
                                    .then(|| row.references.get(&column.id))
                                    .flatten()
                                    .cloned();
                                reference
                                    .or_else(|| row.fields.get(&column.id).cloned())
                                    .unwrap_or_else(|| {
                                        column.kind.reference_default().unwrap_or(Value::Null)
                                    })
                            })
                            .collect();
                        (column.id.clone(), values)
                    })
                    .collect();
                json!([
                    "BulkAddRecord",
                    table,
                    rows.iter().map(|r| r.id).collect::<Vec<_>>(),
                    fields
                ])
            }
            Self::PatchReferences { table, rows } => {
                let fields: BTreeMap<_, _> = rows
                    .first()
                    .map(|r| {
                        r.references
                            .keys()
                            .map(|column| {
                                (
                                    column.clone(),
                                    rows.iter()
                                        .map(|row| {
                                            row.references.get(column).cloned().unwrap_or(json!(0))
                                        })
                                        .collect::<Vec<_>>(),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let previous = before
                    .tables
                    .get(table)
                    .context("reference table is absent")?;
                let mut require = BTreeMap::from([(
                    "id".to_owned(),
                    rows.iter().map(|r| json!(r.id)).collect::<Vec<_>>(),
                )]);
                let first = rows.first().context("empty reference effect")?;
                let keys = previous
                    .rows
                    .get(&first.id)
                    .context("reference row is absent")?
                    .keys();
                for column in keys {
                    let values = rows
                        .iter()
                        .map(|row| {
                            previous
                                .rows
                                .get(&row.id)
                                .and_then(|fields| fields.get(column))
                                .cloned()
                                .context("reference precondition is absent")
                        })
                        .collect::<Result<Vec<_>>>()?;
                    require.insert(column.clone(), values);
                }
                // The engine evaluates require and updates in the same action. A racing
                // owner edit makes the row fail its predicate instead of being overwritten.
                json!(["BulkAddOrUpdateRecord", table, require, fields,
                    {"add":false,"update":true,"on_many":"none"}])
            }
        })
    }
}

pub(crate) struct Journal {
    _lock: File,
    db: Connection,
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn regular_or_missing(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => ensure!(
            metadata.is_file() && !metadata.file_type().is_symlink(),
            "journal target is not a regular file"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

impl Journal {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        fs::create_dir_all(path)?;
        let lock_path = path.join("run.lock");
        regular_or_missing(&lock_path)?;
        let lock = private_options().open(lock_path)?;
        FileExt::try_lock_exclusive(&lock).context("another process owns this migration run")?;
        let db_path = path.join("run.sqlite");
        regular_or_missing(&db_path)?;
        let db = Connection::open(&db_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600))?;
        }
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS effects (seq INTEGER PRIMARY KEY, body TEXT NOT NULL,
                before_state TEXT, after_state TEXT, receipt TEXT, completed INTEGER NOT NULL DEFAULT 0);")?;
        File::open(path)?.sync_all()?;
        Ok(Self { _lock: lock, db })
    }

    pub(crate) fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let value: Option<String> = self
            .db
            .query_row("SELECT value FROM metadata WHERE key=?", [key], |r| {
                r.get(0)
            })
            .optional()?;
        value
            .map(|v| serde_json::from_str(&v).map_err(Into::into))
            .transpose()
    }
    pub(crate) fn set<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.db.execute("INSERT INTO metadata(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,serde_json::to_string(value)?])?;
        Ok(())
    }
    pub(crate) fn bind<T: Serialize + DeserializeOwned + PartialEq>(
        &self,
        key: &str,
        value: &T,
    ) -> Result<()> {
        if let Some(previous) = self.get::<T>(key)? {
            ensure!(
                previous == *value,
                "run dependency {key} changed; make a new plan/run"
            );
        } else {
            self.set(key, value)?;
        }
        Ok(())
    }
    pub(crate) fn run_id(&self) -> Result<String> {
        if let Some(id) = self.get("run_id")? {
            ensure!(
                self.get::<u64>("created_ms")?.is_some(),
                "run creation time is missing"
            );
            return Ok(id);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let transaction = self.db.unchecked_transaction()?;
        transaction.execute(
            "INSERT INTO metadata(key,value) VALUES('run_id',?),('created_ms',?)",
            params![
                serde_json::to_string(&id)?,
                serde_json::to_string(&now_ms())?
            ],
        )?;
        transaction.commit()?;
        Ok(id)
    }

    pub(crate) fn prepare(
        &mut self,
        plan: &Digest,
        base: &str,
        workspace: i64,
        owner: i64,
        expected: &[Effect],
    ) -> Result<()> {
        self.bind("plan", plan)?;
        self.bind("base_url", &base.to_owned())?;
        self.bind("workspace", &workspace)?;
        self.bind("owner", &owner)?;
        let transaction = self.db.transaction()?;
        for (index, effect) in expected.iter().enumerate() {
            let body = serde_json::to_string(effect)?;
            let previous: Option<String> = transaction
                .query_row("SELECT body FROM effects WHERE seq=?", [index], |r| {
                    r.get(0)
                })
                .optional()?;
            if let Some(previous) = previous {
                ensure!(
                    previous == body,
                    "journal effect differs from immutable plan"
                );
            } else {
                transaction.execute(
                    "INSERT INTO effects(seq,body) VALUES(?,?)",
                    params![index, body],
                )?;
            }
        }
        let count: usize =
            transaction.query_row("SELECT count(*) FROM effects", [], |r| r.get(0))?;
        ensure!(
            count == expected.len(),
            "journal contains effects outside immutable plan"
        );
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn execute(
        &mut self,
        connection: &GristConnection,
        document: &str,
        owner: i64,
        expected: &[Effect],
    ) -> Result<()> {
        let mut previous: Option<RemoteState> = self.get("expected_destination_state")?;
        let mut verified_in_process = false;
        for (index, effect) in expected.iter().enumerate() {
            let (complete, before, after): (bool, Option<String>, Option<String>) =
                self.db.query_row(
                    "SELECT completed,before_state,after_state FROM effects WHERE seq=?",
                    [index],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
            if complete {
                verified_in_process = false;
                previous = Some(serde_json::from_str(
                    &after.context("completed journal effect has no observed state")?,
                )?);
                continue;
            }
            connection.private_document(document, owner)?;
            let stored_before = before
                .as_ref()
                .map(|value| serde_json::from_str::<RemoteState>(value))
                .transpose()?;
            let current = if before.is_none() && verified_in_process {
                let verified = previous
                    .as_ref()
                    .context("verified destination state is missing")?;
                ensure!(
                    connection.head(document)? == verified.head,
                    "candidate changed outside migration; preserve edits and replan"
                );
                verified.clone()
            } else if let Some(stored) = &stored_before {
                // A matching head means no action was applied since this effect's
                // before state was observed. Reuse the stored state instead of a
                // full observe. If the head differs, do a full observe so the
                // reconciliation path can compare complete states.
                if connection.head(document)? == stored.head {
                    stored.clone()
                } else {
                    connection.observe(document)?
                }
            } else {
                connection.observe(document)?
            };
            let before: RemoteState = if let Some(stored) = stored_before {
                if current != stored {
                    verify_transition(&stored, &current, effect)
                        .context("ambiguous write does not reconcile; candidate is stale")?;
                    self.complete(index, &current, None)?;
                    previous = Some(current);
                    verified_in_process = true;
                    continue;
                }
                stored
            } else {
                if let Some(previous) = &previous {
                    ensure!(
                        previous == &current,
                        "candidate changed outside migration; preserve edits and replan"
                    );
                }
                self.db.execute(
                    "UPDATE effects SET before_state=? WHERE seq=?",
                    params![serde_json::to_string(&current)?, index],
                )?;
                current
            };
            let receipt = connection.apply(document, &effect.action(&before)?)?;
            let after = connection.observe(document)?;
            verify_transition(&before, &after, effect)
                .context("destination changed outside the intended effect; candidate is stale")?;
            ensure!(
                receipt.get("actionNum").and_then(Value::as_u64) == Some(after.head.number),
                "write receipt does not bind observed action number"
            );
            ensure!(
                receipt.get("actionHash").and_then(Value::as_str) == Some(after.head.hash.as_str()),
                "write receipt does not bind observed action hash"
            );
            self.complete(index, &after, Some(&receipt))?;
            previous = Some(after);
            verified_in_process = true;
        }
        if let Some(expected) = previous {
            connection.private_document(document, owner)?;
            if verified_in_process {
                // The last effect was observed and verified in this process.
                // A matching head proves no further action was applied.
                ensure!(
                    connection.head(document)? == expected.head,
                    "completed candidate changed; recheck instead of rerunning writes"
                );
            } else {
                ensure!(
                    connection.observe(document)? == expected,
                    "completed candidate changed; recheck instead of rerunning writes"
                );
            }
        }
        Ok(())
    }

    fn complete(
        &mut self,
        index: usize,
        after: &RemoteState,
        receipt: Option<&Value>,
    ) -> Result<()> {
        let transaction = self.db.transaction()?;
        let state = serde_json::to_string(after)?;
        transaction.execute(
            "UPDATE effects SET completed=1,after_state=?,receipt=? WHERE seq=?",
            params![
                state,
                receipt.map(serde_json::to_string).transpose()?,
                index
            ],
        )?;
        transaction.execute("INSERT INTO metadata(key,value) VALUES('expected_destination_state',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[state])?;
        transaction.commit()?;
        Ok(())
    }
}

fn column_matches(remote: &RemoteColumn, column: &Column) -> bool {
    let wanted = column.grist_definition();
    remote.kind == wanted["type"].as_str().unwrap_or_default()
        && remote.is_formula == wanted["isFormula"].as_bool().unwrap_or(false)
        && remote.formula == wanted["formula"].as_str().unwrap_or_default()
        && remote.label == column.label
}

fn verify_transition(before: &RemoteState, after: &RemoteState, effect: &Effect) -> Result<()> {
    ensure!(
        after.head.number == before.head.number + 1,
        "unexpected number of destination actions"
    );
    ensure!(
        after.head.hash != before.head.hash,
        "destination history did not advance"
    );
    let table = effect.table();
    for (id, previous) in &before.tables {
        if id != table {
            ensure!(
                after.tables.get(id) == Some(previous),
                "another destination table changed"
            );
        }
    }
    let expected_count =
        before.tables.len() + usize::from(matches!(effect, Effect::CreateTable { .. }));
    ensure!(
        after.tables.len() == expected_count,
        "destination table inventory changed unexpectedly"
    );
    let observed = after
        .tables
        .get(table)
        .context("intended destination table is absent")?;
    match effect {
        Effect::CreateTable { columns, .. } => {
            ensure!(
                !before.tables.contains_key(table),
                "refuse to overwrite an existing table"
            );
            ensure!(
                observed.rows.is_empty(),
                "new table contains unexpected rows"
            );
            ensure!(
                observed
                    .columns
                    .keys()
                    .all(|id| id == "manualSort" || columns.iter().any(|c| &c.id == id)),
                "new table has unexpected columns"
            );
            for column in columns {
                ensure!(
                    observed
                        .columns
                        .get(&column.id)
                        .is_some_and(|c| column_matches(c, column)),
                    "new table column does not match intended schema"
                );
            }
        }
        Effect::AddColumn { column, .. } => {
            let previous = before
                .tables
                .get(table)
                .context("column target table is absent")?;
            ensure!(
                previous.rows == observed.rows,
                "rows changed during schema creation"
            );
            ensure!(
                !previous.columns.contains_key(&column.id)
                    && observed.columns.len() == previous.columns.len() + 1,
                "column identity conflict"
            );
            for (id, value) in &previous.columns {
                ensure!(
                    observed.columns.get(id) == Some(value),
                    "existing column changed"
                );
            }
            ensure!(
                observed
                    .columns
                    .get(&column.id)
                    .is_some_and(|c| column_matches(c, column)),
                "new reference column differs from intended schema"
            );
        }
        Effect::InsertRows {
            columns,
            rows,
            include_references,
            ..
        } => {
            let previous = before
                .tables
                .get(table)
                .context("row target table is absent")?;
            ensure!(
                previous.columns == observed.columns,
                "schema changed during row creation"
            );
            ensure!(
                observed.rows.len() == previous.rows.len() + rows.len(),
                "row count does not reconcile"
            );
            for (id, fields) in &previous.rows {
                ensure!(
                    observed.rows.get(id) == Some(fields),
                    "existing row changed"
                );
            }
            for row in rows {
                ensure!(
                    !previous.rows.contains_key(&row.id),
                    "refuse to overwrite an existing row"
                );
                let fields = observed
                    .rows
                    .get(&row.id)
                    .context("intended row is missing")?;
                for column in columns {
                    if matches!(column.kind, ColumnKind::Double { .. }) {
                        continue;
                    }
                    let reference = include_references
                        .then(|| row.references.get(&column.id))
                        .flatten()
                        .cloned();
                    let expected = reference
                        .or_else(|| row.fields.get(&column.id).cloned())
                        .unwrap_or_else(|| column.kind.reference_default().unwrap_or(Value::Null));
                    ensure!(
                        fields
                            .get(&column.id)
                            .is_some_and(|v| number_equal(v, &expected)),
                        "created row value differs from intent"
                    );
                }
            }
        }
        Effect::PatchReferences { rows, .. } => {
            let previous = before
                .tables
                .get(table)
                .context("reference target table is absent")?;
            ensure!(
                previous.columns == observed.columns && previous.rows.len() == observed.rows.len(),
                "reference patch changed schema or row inventory"
            );
            let patches: BTreeMap<_, _> = rows.iter().map(|r| (r.id, &r.references)).collect();
            for (id, fields) in &previous.rows {
                let actual = observed
                    .rows
                    .get(id)
                    .context("reference patch removed a row")?;
                ensure!(
                    actual.len() == fields.len(),
                    "reference patch changed field inventory"
                );
                for (column, before_value) in fields {
                    let expected = patches
                        .get(id)
                        .and_then(|p| p.get(column))
                        .unwrap_or(before_value);
                    ensure!(
                        actual
                            .get(column)
                            .is_some_and(|v| number_equal(v, expected)),
                        "reference patch overwrote another value"
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grist::{Head, RemoteTable};
    use crate::lower::{DestinationRowOrder, PlannedTable};

    fn table(
        source: &str,
        destination: &str,
        columns: Vec<Column>,
        rows: Vec<DesiredRow>,
    ) -> PlannedTable {
        PlannedTable {
            mapping: uncede_artifact::TableMapping {
                source_data_source: source.into(),
                destination_table: destination.into(),
                properties: Vec::new(),
                rows: rows
                    .iter()
                    .map(|row| uncede_artifact::RowMapping {
                        source_record: format!("{source}-{}", row.id),
                        destination_row: row.id,
                    })
                    .collect(),
            },
            columns,
            rows,
        }
    }

    fn column(id: &str, kind: ColumnKind) -> Column {
        Column {
            id: id.into(),
            label: id.into(),
            kind,
        }
    }

    fn reflist_plan(tables: Vec<PlannedTable>) -> Plan {
        Plan {
            format_version: 1,
            capture: Digest::of(b"capture"),
            contract: Digest::of(b"contract"),
            behavior_profile: uncede_artifact::BehaviorProfile::RefListV1,
            compiler: "authored test".into(),
            rules: "authored test".into(),
            destination_row_order: DestinationRowOrder::SourceId,
            materialize_unsupported_formulas: false,
            blockers: Vec::new(),
            disclosures: Vec::new(),
            tables,
        }
    }

    fn inserted_rows(plan: &Plan) -> Vec<(String, Value)> {
        effects(plan)
            .unwrap()
            .iter()
            .filter_map(|effect| match effect {
                Effect::InsertRows { table, .. } => {
                    Some((table.clone(), effect.action(&empty_state()).unwrap()))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn reconciliation_compares_decimal_values_without_integer_rounding() {
        let value = |text: &str| serde_json::from_str::<Value>(text).unwrap();
        for (a, b) in [
            ("14", "14.0"),
            ("140e-1", "14"),
            ("-0.0", "0"),
            ("1e100", "10e99"),
        ] {
            assert!(number_equal(&value(a), &value(b)), "{a} and {b}");
        }
        for (a, b) in [
            ("9007199254740992", "9007199254740993"),
            ("1.0000000000000001", "1"),
            ("14", "\"14\""),
            ("1", "true"),
            ("-14", "14"),
        ] {
            assert!(!number_equal(&value(a), &value(b)), "{a} and {b}");
        }
    }
    fn state(number: u64, name: &str) -> RemoteState {
        RemoteState {
            head: Head {
                number,
                hash: format!("hash{number}"),
            },
            tables: BTreeMap::from([(
                "Customers".into(),
                RemoteTable {
                    columns: BTreeMap::from([(
                        "Name".into(),
                        RemoteColumn {
                            kind: "Text".into(),
                            formula: String::new(),
                            is_formula: false,
                            label: "Name".into(),
                        },
                    )]),
                    rows: if name.is_empty() {
                        BTreeMap::new()
                    } else {
                        BTreeMap::from([(7, BTreeMap::from([("Name".into(), json!(name))]))])
                    },
                },
            )]),
        }
    }
    #[test]
    fn applied_write_can_reconcile_but_conflicting_values_cannot() {
        let effect = Effect::InsertRows {
            table: "Customers".into(),
            columns: vec![Column {
                id: "Name".into(),
                label: "Name".into(),
                kind: ColumnKind::Text,
            }],
            rows: vec![DesiredRow {
                id: 7,
                fields: BTreeMap::from([("Name".into(), json!("Acme"))]),
                references: BTreeMap::new(),
            }],
            include_references: false,
        };
        assert!(verify_transition(&state(2, ""), &state(3, "Acme"), &effect).is_ok());
        assert!(verify_transition(&state(2, ""), &state(3, "Owner edit"), &effect).is_err());
        assert!(verify_transition(&state(2, ""), &state(4, "Acme"), &effect).is_err());
    }
    #[test]
    fn one_writer_and_dependency_binding_survive_restart() {
        let path = std::env::temp_dir().join(format!("uncede-journal-{}", uuid::Uuid::new_v4()));
        let journal = Journal::open(&path).unwrap();
        journal.bind("plan", &Digest::of(b"a")).unwrap();
        assert!(Journal::open(&path).is_err());
        drop(journal);
        let journal = Journal::open(&path).unwrap();
        assert!(journal.bind("plan", &Digest::of(b"b")).is_err());
        drop(journal);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn reflist_values_are_inserted_without_becoming_bulk_update_match_keys() {
        let people = table(
            "people",
            "People",
            vec![column("UncedeSourceId", ColumnKind::Text)],
            vec![DesiredRow {
                id: 25,
                fields: BTreeMap::from([("UncedeSourceId".into(), json!("person-25"))]),
                references: BTreeMap::new(),
            }],
        );
        let projects = table(
            "projects",
            "Projects",
            vec![
                column("UncedeSourceId", ColumnKind::Text),
                column(
                    "P3",
                    ColumnKind::ReferenceList {
                        table: "People".into(),
                    },
                ),
            ],
            vec![DesiredRow {
                id: 1,
                fields: BTreeMap::from([("UncedeSourceId".into(), json!("project-1"))]),
                references: BTreeMap::from([("P3".into(), json!(["L", 1, 25]))]),
            }],
        );
        let plan = reflist_plan(vec![people, projects]);
        let effects = effects(&plan).unwrap();
        let rows = inserted_rows(&plan);
        assert_eq!(
            rows.iter()
                .map(|(table, _)| table.as_str())
                .collect::<Vec<_>>(),
            ["People", "Projects"]
        );
        let project_action = &rows[1].1;
        assert_eq!(project_action[0], "BulkAddRecord");
        assert_eq!(project_action[3]["P3"], json!([["L", 1, 25]]));
        assert!(
            effects
                .iter()
                .all(|effect| !matches!(effect, Effect::PatchReferences { .. })),
            "v1 RefList values must not be used as BulkAddOrUpdateRecord match keys"
        );
    }

    #[test]
    fn reflist_row_writes_follow_target_dependencies() {
        let orders = table(
            "orders",
            "Orders",
            vec![
                column("UncedeSourceId", ColumnKind::Text),
                column(
                    "P1",
                    ColumnKind::ReferenceList {
                        table: "Lines".into(),
                    },
                ),
            ],
            vec![DesiredRow {
                id: 1,
                fields: BTreeMap::from([("UncedeSourceId".into(), json!("order-1"))]),
                references: BTreeMap::from([("P1".into(), json!(["L", 101, 102]))]),
            }],
        );
        let lines = table(
            "lines",
            "Lines",
            vec![
                column("UncedeSourceId", ColumnKind::Text),
                column(
                    "P2",
                    ColumnKind::ReferenceList {
                        table: "Products".into(),
                    },
                ),
            ],
            vec![DesiredRow {
                id: 101,
                fields: BTreeMap::from([("UncedeSourceId".into(), json!("line-101"))]),
                references: BTreeMap::from([("P2".into(), json!(["L", 201]))]),
            }],
        );
        let products = table(
            "products",
            "Products",
            vec![column("UncedeSourceId", ColumnKind::Text)],
            vec![DesiredRow {
                id: 201,
                fields: BTreeMap::from([("UncedeSourceId".into(), json!("product-201"))]),
                references: BTreeMap::new(),
            }],
        );
        let plan = reflist_plan(vec![orders, lines, products]);
        let rows = inserted_rows(&plan);
        assert_eq!(
            rows.iter()
                .map(|(table, _)| table.as_str())
                .collect::<Vec<_>>(),
            ["Products", "Lines", "Orders"]
        );
        assert_eq!(rows[1].1[3]["P2"], json!([["L", 201]]));
        assert_eq!(rows[2].1[3]["P1"], json!([["L", 101, 102]]));
    }

    #[test]
    fn cyclic_reflist_dependencies_are_blocked_instead_of_patched_without_a_guard() {
        let left = table(
            "left",
            "Left",
            vec![
                column("UncedeSourceId", ColumnKind::Text),
                column(
                    "P1",
                    ColumnKind::ReferenceList {
                        table: "Right".into(),
                    },
                ),
            ],
            vec![DesiredRow {
                id: 1,
                fields: BTreeMap::from([("UncedeSourceId".into(), json!("left-1"))]),
                references: BTreeMap::from([("P1".into(), json!(["L", 1]))]),
            }],
        );
        let right = table(
            "right",
            "Right",
            vec![
                column("UncedeSourceId", ColumnKind::Text),
                column(
                    "P2",
                    ColumnKind::ReferenceList {
                        table: "Left".into(),
                    },
                ),
            ],
            vec![DesiredRow {
                id: 1,
                fields: BTreeMap::from([("UncedeSourceId".into(), json!("right-1"))]),
                references: BTreeMap::from([("P2".into(), json!(["L", 1]))]),
            }],
        );
        let plan = reflist_plan(vec![left, right]);
        let error = effects(&plan).unwrap_err().to_string();
        assert!(error.contains("contain a cycle"), "{error}");
    }
}
