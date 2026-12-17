use crate::{
    grist::{
        GristConnection, Head, MAX_JSON_REQUEST_BYTES, PreparedApply, RemoteColumn, RemoteState,
        RemoteTable,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Batch {
    id: Digest,
    start: usize,
    end: usize,
}

impl Batch {
    fn new(expected: &[Effect], start: usize, end: usize) -> Result<Self> {
        ensure!(
            start < end && end <= expected.len(),
            "invalid batch membership"
        );
        Ok(Self {
            id: Digest::of(&serde_json::to_vec(&(
                1,
                start,
                end,
                &expected[start..end],
            ))?),
            start,
            end,
        })
    }

    fn actions(&self, expected: &[Effect], before: &RemoteState) -> Result<Value> {
        let actions = expected[self.start..self.end]
            .iter()
            .map(|effect| effect.action(before))
            .collect::<Result<Vec<_>>>()?;
        let request = Value::Array(actions);
        ensure!(
            serde_json::to_vec(&request)?.len() <= MAX_JSON_REQUEST_BYTES,
            "destination action batch exceeds the 1 MiB request bound"
        );
        Ok(request)
    }
}

// Conditional patches need the actual fields (including native formula and
// manualSort values), so they always begin and end an observation boundary.
fn batches(expected: &[Effect]) -> Result<Vec<Batch>> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut bytes = 2;
    for (index, effect) in expected.iter().enumerate() {
        if matches!(effect, Effect::PatchReferences { .. }) {
            if start < index {
                result.push(Batch::new(expected, start, index)?);
            }
            result.push(Batch::new(expected, index, index + 1)?);
            start = index + 1;
            bytes = 2;
            continue;
        }
        let action_bytes = serde_json::to_vec(&effect.action(&empty_state())?)?.len();
        ensure!(
            action_bytes + 2 <= MAX_JSON_REQUEST_BYTES,
            "destination action exceeds the 1 MiB request bound"
        );
        let separator = usize::from(start < index);
        if bytes + separator + action_bytes > MAX_JSON_REQUEST_BYTES {
            result.push(Batch::new(expected, start, index)?);
            start = index;
            bytes = 2;
        }
        bytes += usize::from(start < index) + action_bytes;
    }
    if start < expected.len() {
        result.push(Batch::new(expected, start, expected.len())?);
    }
    Ok(result)
}

pub(crate) struct Journal {
    _lock: File,
    db: Connection,
}

struct BatchRecord {
    complete: bool,
    before: Option<String>,
    after: Option<String>,
    receipt: Option<String>,
    request_digest: Option<String>,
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
                before_state TEXT, after_state TEXT, receipt TEXT, completed INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS batches (seq INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE,
                body TEXT NOT NULL, request_digest TEXT, before_state TEXT, after_state TEXT,
                receipt TEXT, completed INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS batch_members (effect_seq INTEGER PRIMARY KEY REFERENCES effects(seq),
                batch_seq INTEGER NOT NULL REFERENCES batches(seq));")?;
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
        self.prepare_batches(expected)?;
        Ok(())
    }

    fn prepare_batches(&mut self, expected: &[Effect]) -> Result<Vec<Batch>> {
        // An existing effect journal has already committed its recovery units.
        // Import those units as singleton batches instead of regrouping writes.
        let single = if let Some(single) = self.get::<bool>("batch_single_effects_v1")? {
            single
        } else {
            self.db.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM batches) AND EXISTS(SELECT 1 FROM effects WHERE before_state IS NOT NULL OR completed=1)",
                [], |row| row.get(0),
            )?
        };
        let batches = if single {
            (0..expected.len())
                .map(|index| Batch::new(expected, index, index + 1))
                .collect::<Result<Vec<_>>>()?
        } else {
            batches(expected)?
        };
        let transaction = self.db.transaction()?;
        transaction.execute(
            "INSERT OR IGNORE INTO metadata(key,value) VALUES('batch_single_effects_v1',?)",
            [serde_json::to_string(&single)?],
        )?;
        for (index, batch) in batches.iter().enumerate() {
            let body = serde_json::to_string(batch)?;
            let previous: Option<(String, String)> = transaction
                .query_row("SELECT id,body FROM batches WHERE seq=?", [index], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            if let Some((id, previous)) = previous {
                ensure!(
                    id == batch.id.as_str() && previous == body,
                    "journal batch differs from immutable plan"
                );
            } else {
                transaction.execute(
                    "INSERT INTO batches(seq,id,body) VALUES(?,?,?)",
                    params![index, batch.id.as_str(), body],
                )?;
                if single {
                    let record = transaction.query_row(
                        "SELECT completed,before_state,after_state,receipt FROM effects WHERE seq=?",
                        [batch.start], |row| Ok(BatchRecord {
                            complete: row.get(0)?, before: row.get(1)?, after: row.get(2)?,
                            receipt: row.get(3)?, request_digest: None,
                        }),
                    )?;
                    let digest = record
                        .before
                        .as_ref()
                        .map(|before| -> Result<_> {
                            let request =
                                batch.actions(expected, &serde_json::from_str(before)?)?;
                            Ok(Digest::of(&serde_json::to_vec(&request)?).to_string())
                        })
                        .transpose()?;
                    transaction.execute(
                        "UPDATE batches SET before_state=?,after_state=?,receipt=?,completed=?,request_digest=? WHERE seq=?",
                        params![record.before, record.after, record.receipt, record.complete, digest, index],
                    )?;
                }
            }
            for member in batch.start..batch.end {
                transaction.execute(
                    "INSERT OR IGNORE INTO batch_members(effect_seq,batch_seq) VALUES(?,?)",
                    params![member, index],
                )?;
                let stored: usize = transaction.query_row(
                    "SELECT batch_seq FROM batch_members WHERE effect_seq=?",
                    [member],
                    |row| row.get(0),
                )?;
                ensure!(stored == index, "journal batch membership changed");
            }
        }
        let count: usize =
            transaction.query_row("SELECT count(*) FROM batches", [], |row| row.get(0))?;
        let members: usize =
            transaction.query_row("SELECT count(*) FROM batch_members", [], |row| row.get(0))?;
        ensure!(
            count == batches.len() && members == expected.len(),
            "journal contains batches outside immutable plan"
        );
        transaction.commit()?;
        Ok(batches)
    }

    fn begin_batch(
        &mut self,
        index: usize,
        batch: &Batch,
        expected: &[Effect],
        before: &RemoteState,
    ) -> Result<PreparedApply> {
        let request = PreparedApply::new(&batch.actions(expected, before)?)?;
        let digest = Digest::of(request.bytes());
        let before = serde_json::to_string(before)?;
        let transaction = self.db.transaction()?;
        let changed = transaction.execute(
            "UPDATE batches SET request_digest=?,before_state=? WHERE seq=? AND id=? AND body=? AND completed=0 AND before_state IS NULL AND request_digest IS NULL",
            params![digest.as_str(), before, index, batch.id.as_str(), serde_json::to_string(batch)?],
        )?;
        ensure!(
            changed == 1,
            "batch intent already exists or batch is absent"
        );
        let changed = transaction.execute(
            "UPDATE effects SET before_state=? WHERE seq IN (SELECT effect_seq FROM batch_members WHERE batch_seq=?) AND completed=0 AND before_state IS NULL",
            params![before, index],
        )?;
        ensure!(
            changed == batch.end - batch.start,
            "batch member intent conflict"
        );
        transaction.commit()?;
        Ok(request)
    }

    fn record_receipt(&self, index: usize, batch: &Batch, receipt: &Value) -> Result<()> {
        ensure!(self.db.execute(
            "UPDATE batches SET receipt=? WHERE seq=? AND id=? AND completed=0 AND before_state IS NOT NULL AND request_digest IS NOT NULL AND receipt IS NULL",
            params![serde_json::to_string(receipt)?, index, batch.id.as_str()],
        )? == 1, "write receipt has no pending batch intent");
        Ok(())
    }

    fn complete_batch(
        &mut self,
        index: usize,
        batch: &Batch,
        after: &RemoteState,
        receipt: Option<&Value>,
    ) -> Result<()> {
        let transaction = self.db.transaction()?;
        let state = serde_json::to_string(after)?;
        let receipt = receipt.map(serde_json::to_string).transpose()?;
        let changed = transaction.execute(
            "UPDATE batches SET completed=1,after_state=?,receipt=? WHERE seq=? AND id=? AND before_state IS NOT NULL AND request_digest IS NOT NULL AND completed=0",
            params![state, receipt, index, batch.id.as_str()],
        )?;
        ensure!(changed == 1, "batch has no pending durable intent");
        let changed = transaction.execute(
            "UPDATE effects SET completed=1,after_state=?,receipt=? WHERE seq IN (SELECT effect_seq FROM batch_members WHERE batch_seq=?) AND completed=0",
            params![state, receipt, index],
        )?;
        ensure!(
            changed == batch.end - batch.start,
            "batch members are partially complete"
        );
        transaction.execute("INSERT INTO metadata(key,value) VALUES('expected_destination_state',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [state])?;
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
        let admitted_pristine = previous
            .as_ref()
            .map(|state| crate::create::admitted_pristine_matches(self, document, state))
            .transpose()?
            .unwrap_or(false);
        let mut verified_in_process = false;
        for (index, batch) in self.prepare_batches(expected)?.iter().enumerate() {
            let record = self.db.query_row(
                "SELECT completed,before_state,after_state,receipt,request_digest FROM batches WHERE seq=?",
                [index], |row| Ok(BatchRecord {
                    complete: row.get(0)?, before: row.get(1)?, after: row.get(2)?,
                    receipt: row.get(3)?, request_digest: row.get(4)?,
                }),
            )?;
            ensure!(
                record.before.is_some() == record.request_digest.is_some(),
                "batch request intent is incomplete"
            );
            let members: usize = self.db.query_row(
                "SELECT count(*) FROM effects WHERE seq IN (SELECT effect_seq FROM batch_members WHERE batch_seq=?) AND completed=? AND before_state IS ? AND after_state IS ? AND (completed=0 OR receipt IS ?)",
                params![index, record.complete, record.before, record.after, record.receipt], |row| row.get(0),
            )?;
            ensure!(
                members == batch.end - batch.start,
                "batch members are partially complete or differ from intent"
            );
            if record.complete {
                ensure!(
                    record.before.is_some(),
                    "completed batch has no durable intent"
                );
                verified_in_process = false;
                previous = Some(serde_json::from_str(
                    &record
                        .after
                        .context("completed journal batch has no observed state")?,
                )?);
                continue;
            }
            connection.private_document(document, owner)?;
            let receipt = record
                .receipt
                .as_ref()
                .map(|value| serde_json::from_str::<Value>(value))
                .transpose()?;
            let stored_before = record
                .before
                .as_ref()
                .map(|value| serde_json::from_str::<RemoteState>(value))
                .transpose()?;
            let stored_request = if let Some(stored) = &stored_before {
                let request = PreparedApply::new(&batch.actions(expected, stored)?)?;
                ensure!(
                    record.request_digest.as_deref() == Some(Digest::of(request.bytes()).as_str()),
                    "batch request differs from durable intent"
                );
                if let Some(previous) = &previous {
                    ensure!(
                        previous == stored,
                        "batch before state breaks journal continuity"
                    );
                }
                Some(request)
            } else {
                ensure!(receipt.is_none(), "batch receipt has no durable intent");
                None
            };
            let current = if stored_before.is_none()
                && (verified_in_process || (index == 0 && admitted_pristine))
            {
                // Creation admission is already a full observation. Its exact
                // pristine state can share the same fresh-head guard as a batch.
                let verified = previous
                    .as_ref()
                    .context("verified destination state is missing")?;
                ensure!(
                    connection.head(document)? == verified.head,
                    "candidate changed outside migration; preserve edits and replan"
                );
                verified.clone()
            } else if let Some(stored) = &stored_before {
                // A matching head preserves the existing no-action recovery path.
                // Any history advance or received receipt requires a full scan.
                if connection.head(document)? == stored.head && receipt.is_none() {
                    stored.clone()
                } else {
                    connection.observe(document)?
                }
            } else {
                connection.observe(document)?
            };
            let (before, request) = if let Some(stored) = stored_before {
                if reconcile_batch(
                    &stored,
                    &current,
                    &expected[batch.start..batch.end],
                    receipt.as_ref(),
                )? == Reconciliation::Applied
                {
                    self.complete_batch(index, batch, &current, receipt.as_ref())?;
                    previous = Some(current);
                    verified_in_process = true;
                    continue;
                }
                (stored, stored_request.context("batch request is missing")?)
            } else {
                if let Some(previous) = &previous {
                    ensure!(
                        previous == &current,
                        "candidate changed outside migration; preserve edits and replan"
                    );
                }
                let request = self.begin_batch(index, batch, expected, &current)?;
                (current, request)
            };
            let receipt = connection.apply_prepared(document, request)?;
            // Persist a received receipt before observation. A restart must not
            // reclassify a known mismatched receipt as an unreceived response.
            self.record_receipt(index, batch, &receipt)?;
            let after = connection.observe(document)?;
            verify_batch_transition(
                &before,
                &after,
                &expected[batch.start..batch.end],
                Some(&receipt),
            )
            .context("destination changed outside the intended batch; candidate is stale")?;
            self.complete_batch(index, batch, &after, Some(&receipt))?;
            previous = Some(after);
            verified_in_process = true;
        }
        if let Some(expected) = previous {
            connection.private_document(document, owner)?;
            if verified_in_process {
                // The last batch was observed and verified in this process.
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
}

fn column_matches(remote: &RemoteColumn, column: &Column) -> bool {
    let wanted = column.grist_definition();
    remote.kind == wanted["type"].as_str().unwrap_or_default()
        && remote.is_formula == wanted["isFormula"].as_bool().unwrap_or(false)
        && remote.formula == wanted["formula"].as_str().unwrap_or_default()
        && remote.label == column.label
}

fn verify_transition(before: &RemoteState, after: &RemoteState, effect: &Effect) -> Result<()> {
    verify_head_transition(&before.head, &after.head)?;
    verify_effect_state(before, after, effect)
}

fn verify_head_transition(before: &Head, after: &Head) -> Result<()> {
    ensure!(
        before.number.checked_add(1) == Some(after.number),
        "unexpected number of destination actions"
    );
    ensure!(
        !after.hash.is_empty() && after.hash != before.hash,
        "destination history did not advance"
    );
    Ok(())
}

pub(crate) fn verify_batch_transition(
    before: &RemoteState,
    after: &RemoteState,
    effects: &[Effect],
    receipt: Option<&Value>,
) -> Result<()> {
    ensure!(!effects.is_empty(), "empty action batch");
    if effects.len() == 1 {
        verify_transition(before, after, &effects[0])?;
    } else {
        verify_head_transition(&before.head, &after.head)?;
        ensure!(
            effects
                .iter()
                .all(|effect| !matches!(effect, Effect::PatchReferences { .. })),
            "conditional reference patches require an observation boundary"
        );
        // Project only the fields each ordered effect may introduce. The existing
        // verifier checks each projection; equality at the end checks everything
        // the bundle was not allowed to change. No intermediate heads are assumed.
        let mut projected = before.clone();
        for effect in effects {
            let table = effect.table();
            let observed = after
                .tables
                .get(table)
                .context("intended destination table is absent")?;
            let mut next = projected.clone();
            match effect {
                Effect::CreateTable { columns, .. } => {
                    let columns = observed
                        .columns
                        .iter()
                        .filter(|(id, _)| {
                            id.as_str() == "manualSort"
                                || columns.iter().any(|column| &column.id == *id)
                        })
                        .map(|(id, definition)| (id.clone(), definition.clone()))
                        .collect();
                    next.tables.insert(
                        table.into(),
                        RemoteTable {
                            columns,
                            rows: BTreeMap::new(),
                        },
                    );
                }
                Effect::AddColumn { column, .. } => {
                    next.tables
                        .get_mut(table)
                        .context("column target table is absent")?
                        .columns
                        .insert(
                            column.id.clone(),
                            observed
                                .columns
                                .get(&column.id)
                                .context("intended reference column is absent")?
                                .clone(),
                        );
                }
                Effect::InsertRows { rows, .. } => {
                    let destination = next
                        .tables
                        .get_mut(table)
                        .context("row target table is absent")?;
                    for row in rows {
                        destination.rows.insert(
                            row.id,
                            observed
                                .rows
                                .get(&row.id)
                                .context("intended row is missing")?
                                .clone(),
                        );
                    }
                }
                Effect::PatchReferences { .. } => {
                    anyhow::bail!("conditional reference batch is invalid")
                }
            }
            verify_effect_state(&projected, &next, effect)?;
            projected = next;
        }
        ensure!(
            projected.tables == after.tables,
            "aggregate destination state differs from batch intent"
        );
    }
    if let Some(receipt) = receipt {
        ensure!(
            receipt.get("actionNum").and_then(Value::as_u64) == Some(after.head.number),
            "write receipt does not bind observed action number"
        );
        ensure!(
            receipt.get("actionHash").and_then(Value::as_str) == Some(after.head.hash.as_str()),
            "write receipt does not bind observed action hash"
        );
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Reconciliation {
    Unchanged,
    Applied,
}

fn reconcile_batch(
    before: &RemoteState,
    current: &RemoteState,
    effects: &[Effect],
    receipt: Option<&Value>,
) -> Result<Reconciliation> {
    if before == current {
        ensure!(
            receipt.is_none(),
            "received write receipt has no observed transition"
        );
        return Ok(Reconciliation::Unchanged);
    }
    verify_batch_transition(before, current, effects, receipt)
        .context("ambiguous write does not reconcile; candidate is stale")?;
    Ok(Reconciliation::Applied)
}

fn verify_effect_state(before: &RemoteState, after: &RemoteState, effect: &Effect) -> Result<()> {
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

    fn aggregate_example() -> (RemoteState, RemoteState, Vec<Effect>) {
        let columns = vec![
            column("Name", ColumnKind::Text),
            column(
                "Parent",
                ColumnKind::Reference {
                    table: "People".into(),
                },
            ),
        ];
        let effects = vec![
            Effect::CreateTable {
                table: "People".into(),
                columns: vec![columns[0].clone()],
            },
            Effect::AddColumn {
                table: "People".into(),
                column: columns[1].clone(),
            },
            Effect::InsertRows {
                table: "People".into(),
                columns: columns.clone(),
                rows: vec![DesiredRow {
                    id: 1,
                    fields: BTreeMap::from([("Name".into(), json!("Acme"))]),
                    references: BTreeMap::new(),
                }],
                include_references: false,
            },
        ];
        let before = state(2, "existing owner value");
        let mut after = before.clone();
        after.head = state(3, "").head;
        after.tables.insert(
            "People".into(),
            RemoteTable {
                columns: columns
                    .iter()
                    .map(|column| {
                        let definition = column.grist_definition();
                        (
                            column.id.clone(),
                            RemoteColumn {
                                kind: definition["type"].as_str().unwrap().into(),
                                formula: definition["formula"].as_str().unwrap().into(),
                                is_formula: definition["isFormula"].as_bool().unwrap(),
                                label: column.label.clone(),
                            },
                        )
                    })
                    .collect(),
                rows: BTreeMap::from([(
                    1,
                    BTreeMap::from([("Name".into(), json!("Acme")), ("Parent".into(), json!(0))]),
                )]),
            },
        );
        (before, after, effects)
    }

    #[test]
    fn aggregate_verification_requires_complete_intent_and_unchanged_unrelated_state() {
        let (before, after, effects) = aggregate_example();
        let receipt = json!({"actionNum":3,"actionHash":"hash3"});
        verify_batch_transition(&before, &after, &effects, Some(&receipt)).unwrap();
        type Mutation = fn(&mut RemoteState);
        let invalid: [Mutation; 11] = [
            |s| s.head.number += 1,
            |s| s.head.hash = "hash2".into(),
            |s| {
                s.tables.get_mut("People").unwrap().rows.clear();
            },
            |s| {
                s.tables
                    .get_mut("People")
                    .unwrap()
                    .rows
                    .insert(2, BTreeMap::new());
            },
            |s| {
                s.tables.get_mut("People").unwrap().columns.remove("Parent");
            },
            |s| {
                s.tables
                    .get_mut("People")
                    .unwrap()
                    .columns
                    .get_mut("Name")
                    .unwrap()
                    .kind = "Numeric".into();
            },
            |s| {
                s.tables
                    .get_mut("People")
                    .unwrap()
                    .rows
                    .get_mut(&1)
                    .unwrap()
                    .insert("Name".into(), json!("conflict"));
            },
            |s| {
                s.tables
                    .get_mut("People")
                    .unwrap()
                    .rows
                    .get_mut(&1)
                    .unwrap()
                    .insert("Parent".into(), json!(99));
            },
            |s| {
                s.tables
                    .get_mut("Customers")
                    .unwrap()
                    .rows
                    .get_mut(&7)
                    .unwrap()
                    .insert("Name".into(), json!("owner edit"));
            },
            |s| {
                s.tables
                    .get_mut("Customers")
                    .unwrap()
                    .rows
                    .get_mut(&7)
                    .unwrap()
                    .insert("Extra".into(), json!(1));
            },
            |s| {
                s.tables.insert(
                    "Unrelated".into(),
                    RemoteTable {
                        columns: BTreeMap::new(),
                        rows: BTreeMap::new(),
                    },
                );
            },
        ];
        for mutate in invalid {
            let mut changed = after.clone();
            mutate(&mut changed);
            assert!(verify_batch_transition(&before, &changed, &effects, Some(&receipt)).is_err());
        }
        for receipt in [
            json!({"actionNum":4,"actionHash":"hash3"}),
            json!({"actionNum":3,"actionHash":"other"}),
        ] {
            assert!(verify_batch_transition(&before, &after, &effects, Some(&receipt)).is_err());
        }
    }

    #[test]
    fn batch_recovery_distinguishes_unchanged_complete_and_partial_results() {
        let (before, after, effects) = aggregate_example();
        assert_eq!(
            reconcile_batch(&before, &before, &effects, None).unwrap(),
            Reconciliation::Unchanged
        );
        assert_eq!(
            reconcile_batch(&before, &after, &effects, None).unwrap(),
            Reconciliation::Applied
        );
        let receipt = json!({"actionNum":3,"actionHash":"hash3"});
        assert_eq!(
            reconcile_batch(&before, &after, &effects, Some(&receipt)).unwrap(),
            Reconciliation::Applied
        );
        assert!(reconcile_batch(&before, &before, &effects, Some(&receipt)).is_err());
        let mut partial = after.clone();
        partial.tables.get_mut("People").unwrap().rows.clear();
        assert!(reconcile_batch(&before, &partial, &effects, None).is_err());
        partial.head = before.head.clone();
        assert!(reconcile_batch(&before, &partial, &effects, None).is_err());
        let mut external = after;
        external.head.number += 1;
        assert!(reconcile_batch(&before, &external, &effects, None).is_err());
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

    #[test]
    fn batch_partition_preserves_order_and_stable_membership_ids() {
        let effects = vec![
            Effect::CreateTable {
                table: "People".into(),
                columns: vec![],
            },
            Effect::AddColumn {
                table: "People".into(),
                column: column("Name", ColumnKind::Text),
            },
            Effect::PatchReferences {
                table: "People".into(),
                rows: vec![],
            },
            Effect::CreateTable {
                table: "Projects".into(),
                columns: vec![],
            },
        ];
        let first = batches(&effects).unwrap();
        assert_eq!(first, batches(&effects).unwrap());
        assert_eq!(
            first
                .iter()
                .map(|batch| (batch.start, batch.end))
                .collect::<Vec<_>>(),
            [(0, 2), (2, 3), (3, 4)]
        );
        assert_eq!(
            first
                .iter()
                .flat_map(|batch| batch.start..batch.end)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        assert_eq!(
            first[0].actions(&effects, &empty_state()).unwrap(),
            json!([
                effects[0].action(&empty_state()).unwrap(),
                effects[1].action(&empty_state()).unwrap()
            ])
        );
        let mut changed = effects.clone();
        changed[0] = Effect::CreateTable {
            table: "Other".into(),
            columns: vec![],
        };
        assert_ne!(first[0].id, batches(&changed).unwrap()[0].id);
        assert!(batches(&[]).unwrap().is_empty());
    }

    #[test]
    fn batch_partition_counts_serialized_envelopes_at_the_byte_limit() {
        let effect = |width| Effect::CreateTable {
            table: "People".into(),
            columns: vec![Column {
                id: "Name".into(),
                label: "x".repeat(width),
                kind: ColumnKind::Text,
            }],
        };
        let overhead = apply_request_size(&effect(0).action(&empty_state()).unwrap()).unwrap();
        let effects = vec![effect(MAX_JSON_REQUEST_BYTES - overhead), effect(1)];
        let partition = batches(&effects).unwrap();
        assert_eq!(partition.len(), 2);
        assert_eq!(
            serde_json::to_vec(&partition[0].actions(&effects, &empty_state()).unwrap())
                .unwrap()
                .len(),
            MAX_JSON_REQUEST_BYTES
        );
        assert!(partition.iter().all(|batch| {
            serde_json::to_vec(&batch.actions(&effects, &empty_state()).unwrap())
                .unwrap()
                .len()
                <= MAX_JSON_REQUEST_BYTES
        }));
        assert!(batches(&[effect(MAX_JSON_REQUEST_BYTES - overhead + 1)]).is_err());
        let effects = vec![effect(350_000), effect(350_000), effect(350_000)];
        let partition = batches(&effects).unwrap();
        assert_eq!(
            partition
                .iter()
                .map(|batch| (batch.start, batch.end))
                .collect::<Vec<_>>(),
            [(0, 2), (2, 3)]
        );
        assert_eq!(partition, batches(&effects).unwrap());
    }

    #[test]
    fn batch_intent_and_completion_are_durable_and_all_members_commit_together() {
        let path = std::env::temp_dir().join(format!("uncede-batch-{}", uuid::Uuid::new_v4()));
        let expected = vec![
            Effect::CreateTable {
                table: "People".into(),
                columns: vec![],
            },
            Effect::CreateTable {
                table: "Projects".into(),
                columns: vec![],
            },
        ];
        let mut journal = Journal::open(&path).unwrap();
        journal
            .prepare(&Digest::of(b"plan"), "http://localhost/", 1, 7, &expected)
            .unwrap();
        let batch = batches(&expected).unwrap().remove(0);
        let before = empty_state();
        let request = journal.begin_batch(0, &batch, &expected, &before).unwrap();
        drop(journal);
        let mut journal = Journal::open(&path).unwrap();
        let (body, digest, stored, completed): (String, String, String, bool) = journal
            .db
            .query_row(
                "SELECT body,request_digest,before_state,completed FROM batches WHERE seq=0",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(serde_json::from_str::<Batch>(&body).unwrap(), batch);
        assert_eq!(digest, Digest::of(request.bytes()).as_str());
        assert_eq!(
            serde_json::from_str::<RemoteState>(&stored).unwrap(),
            before
        );
        assert!(!completed);
        journal.db.execute_batch("CREATE TRIGGER fail_second_member BEFORE UPDATE OF completed ON effects WHEN NEW.seq=1 AND NEW.completed=1 BEGIN SELECT RAISE(ABORT, 'authored interrupted local completion'); END;").unwrap();
        let after = state(1, "");
        let receipt = json!({"actionNum":after.head.number,"actionHash":after.head.hash});
        assert!(
            journal
                .complete_batch(0, &batch, &after, Some(&receipt))
                .is_err()
        );
        let count: usize = journal
            .db
            .query_row(
                "SELECT count(*) FROM effects WHERE completed=1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        let complete: bool = journal
            .db
            .query_row("SELECT completed FROM batches WHERE seq=0", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(!complete);
        assert!(
            journal
                .get::<RemoteState>("expected_destination_state")
                .unwrap()
                .is_none()
        );
        journal
            .db
            .execute_batch("DROP TRIGGER fail_second_member;")
            .unwrap();
        journal
            .complete_batch(0, &batch, &after, Some(&receipt))
            .unwrap();
        drop(journal);
        let journal = Journal::open(&path).unwrap();
        let count: usize = journal
            .db
            .query_row(
                "SELECT count(*) FROM effects WHERE completed=1 AND after_state=? AND receipt=?",
                params![
                    serde_json::to_string(&after).unwrap(),
                    serde_json::to_string(&receipt).unwrap()
                ],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
        let complete: bool = journal
            .db
            .query_row("SELECT completed FROM batches WHERE seq=0", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(complete);
        assert_eq!(
            journal
                .get::<RemoteState>("expected_destination_state")
                .unwrap(),
            Some(after)
        );
        drop(journal);
        fs::remove_dir_all(path).unwrap();
    }
}
