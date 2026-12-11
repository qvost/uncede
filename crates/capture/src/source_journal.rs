use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File, OpenOptions},
    path::Path,
};
use uncede_artifact::{Digest, now_ms};

pub(crate) struct SourceJournal {
    db: Connection,
    _lock: File,
}

impl SourceJournal {
    pub(crate) fn open(directory: &Path) -> Result<Self> {
        if directory.exists() {
            ensure!(
                fs::symlink_metadata(directory)?.file_type().is_dir(),
                "source output is not a regular directory"
            );
        } else {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(directory)?;
        }
        let lock = private_file(&directory.join("source-write.lock"))?;
        lock.try_lock_exclusive()
            .context("another source fixture operation owns this directory")?;
        let path = directory.join("source-write.sqlite");
        drop(private_file(&path)?);
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS state(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS receipts(sequence INTEGER PRIMARY KEY, tag TEXT NOT NULL,
                digest TEXT NOT NULL, recorded_ms INTEGER NOT NULL);",
        )?;
        File::open(directory)?.sync_all()?;
        Ok(Self { db, _lock: lock })
    }

    pub(crate) fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let value: Option<String> = self
            .db
            .query_row("SELECT value FROM state WHERE key=?", [key], |row| {
                row.get(0)
            })
            .optional()?;
        value
            .map(|value| serde_json::from_str(&value).map_err(Into::into))
            .transpose()
    }

    pub(crate) fn set(&self, key: &str, value: &impl Serialize) -> Result<()> {
        self.db.execute("INSERT INTO state(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        params![key, serde_json::to_string(value)?])?;
        Ok(())
    }

    pub(crate) fn bind(&self, key: &str, value: &impl Serialize) -> Result<()> {
        let wanted = serde_json::to_value(value)?;
        if let Some(previous) = self.get::<serde_json::Value>(key)? {
            ensure!(
                previous == wanted,
                "source journal dependency mismatch for {key}"
            );
        } else {
            self.set(key, &wanted)?;
        }
        Ok(())
    }

    pub(crate) fn receipt(&self, tag: &str, digest: &Digest) -> Result<()> {
        self.db.execute(
            "INSERT INTO receipts(tag,digest,recorded_ms) VALUES(?,?,?)",
            params![tag, digest.as_str(), now_ms()],
        )?;
        Ok(())
    }

    pub(crate) fn count(&self) -> Result<u64> {
        Ok(self
            .db
            .query_row("SELECT COUNT(*) FROM receipts", [], |row| row.get(0))?)
    }

    pub(crate) fn receipts_since(&self, count: u64) -> Result<Vec<Digest>> {
        let mut statement = self
            .db
            .prepare("SELECT digest FROM receipts ORDER BY sequence LIMIT -1 OFFSET ?")?;
        let rows = statement.query_map([count], |row| row.get::<_, String>(0))?;
        rows.map(|row| row?.parse().map_err(anyhow::Error::msg))
            .collect()
    }
}

fn private_file(path: &Path) -> Result<File> {
    if path.exists() {
        ensure!(
            fs::symlink_metadata(path)?.file_type().is_file(),
            "source journal path is not a regular file"
        );
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}
