//! Versioned evidence and claim envelopes. Vendor interpretation belongs elsewhere.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const FORMAT_VERSION: u32 = 1;
pub const MAX_OBJECT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_REFERENCE_BYTES: u64 = 16 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ArtifactError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid artifact: {0}")]
    Invalid(String),
    #[error("object {expected} has digest {actual}")]
    Integrity { expected: String, actual: String },
}

pub type Result<T> = std::result::Result<T, ArtifactError>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digest(String);

impl Digest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Digest {
    type Error = String;
    fn try_from(value: String) -> std::result::Result<Self, String> {
        if value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            Ok(Self(value))
        } else {
            Err("digest must be 64 lowercase hexadecimal characters".into())
        }
    }
}

impl From<Digest> for String {
    fn from(value: Digest) -> Self {
        value.0
    }
}

impl std::str::FromStr for Digest {
    type Err = String;
    fn from_str(value: &str) -> std::result::Result<Self, String> {
        Self::try_from(value.to_owned())
    }
}

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn private_directory(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() || metadata.len() > limit {
        return Err(ArtifactError::Invalid(
            "artifact is not a regular file within the size bound".into(),
        ));
    }
    // The size bound was checked above, so the declared length is safe to
    // reserve. Without the hint read_to_end grows and copies the whole object.
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(ArtifactError::Invalid(
            "artifact exceeded its size bound".into(),
        ));
    }
    Ok(bytes)
}

// Publish only after the bytes are durable. A crash cannot leave a partial object
// at its final digest path, and a competing writer cannot replace an existing one.
fn publish_new(path: &Path, bytes: &[u8]) -> Result<bool> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    private_directory(parent)?;
    let mut temporary = None;
    for _ in 0..32 {
        let name = format!(
            ".uncede-{}-{}.tmp",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let temp = parent.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temp) {
            Ok(file) => {
                temporary = Some((temp, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    let (temp, mut file) = temporary
        .ok_or_else(|| ArtifactError::Invalid("cannot allocate an artifact staging file".into()))?;
    let result = (|| -> Result<bool> {
        file.write_all(bytes)?;
        file.sync_all()?;
        match fs::hard_link(&temp, path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error.into()),
        }
    })();
    drop(file);
    let cleanup = fs::remove_file(&temp);
    let created = result?;
    cleanup?;
    fs::File::open(parent)?.sync_all()?;
    Ok(created)
}

/// Immutable objects are written once. Reads always verify their content digest.
#[derive(Clone, Debug)]
pub struct ObjectStore {
    root: PathBuf,
}

impl ObjectStore {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_owned(),
        }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn put(&self, bytes: &[u8]) -> Result<Digest> {
        if bytes.len() as u64 > MAX_OBJECT_BYTES {
            return Err(ArtifactError::Invalid("object exceeds size bound".into()));
        }
        let digest = Digest::of(bytes);
        let dir = self.root.join("objects");
        let path = dir.join(digest.as_str());
        match self.read(&digest) {
            Ok(_) => {
                // A concurrent publisher may have linked the durable file but
                // not yet synced its directory entry.
                fs::File::open(&dir)?.sync_all()?;
                return Ok(digest);
            }
            Err(ArtifactError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if !publish_new(&path, bytes)? {
            self.read(&digest)?;
        }
        Ok(digest)
    }

    pub fn read(&self, digest: &Digest) -> Result<Vec<u8>> {
        let path = self.root.join("objects").join(digest.as_str());
        let bytes = read_bounded(&path, MAX_OBJECT_BYTES)?;
        let actual = Digest::of(&bytes);
        if actual != *digest {
            return Err(ArtifactError::Integrity {
                expected: digest.to_string(),
                actual: actual.to_string(),
            });
        }
        Ok(bytes)
    }

    pub fn put_json<T: Serialize>(&self, value: &T) -> Result<Digest> {
        self.put(&serde_json::to_vec(value)?)
    }

    pub fn read_json<T: serde::de::DeserializeOwned>(&self, digest: &Digest) -> Result<T> {
        Ok(serde_json::from_slice(&self.read(digest)?)?)
    }

    pub fn copy_object_from(&self, source: &ObjectStore, digest: &Digest) -> Result<()> {
        self.put(&source.read(digest)?)?;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactReference {
    pub format_version: u32,
    pub kind: String,
    pub digest: Digest,
}

pub fn write_reference(path: &Path, kind: &str, digest: Digest) -> Result<()> {
    let reference = ArtifactReference {
        format_version: FORMAT_VERSION,
        kind: kind.into(),
        digest,
    };
    let bytes = serde_json::to_vec_pretty(&reference)?;
    if !publish_new(path, &bytes)? && fs::read(path)? != bytes {
        return Err(ArtifactError::Invalid(format!(
            "immutable reference already exists: {}",
            path.display()
        )));
    }
    Ok(())
}

pub fn read_reference(path: &Path, kind: &str) -> Result<Digest> {
    let reference: ArtifactReference =
        serde_json::from_slice(&read_bounded(path, MAX_REFERENCE_BYTES)?)?;
    if reference.format_version != FORMAT_VERSION || reference.kind != kind {
        return Err(ArtifactError::Invalid(format!(
            "expected version {FORMAT_VERSION} {kind} reference"
        )));
    }
    Ok(reference.digest)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceOrigin {
    Native,
    Synthetic,
    Imported,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceScope {
    pub instance: String,
    pub data_sources: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObservationInterval {
    pub started_ms: u64,
    pub finished_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureLimit {
    pub code: String,
    pub detail: String,
    #[serde(default)]
    pub observations: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureManifest {
    pub format_version: u32,
    pub origin: EvidenceOrigin,
    pub api_version: String,
    pub scope: SourceScope,
    pub interval: ObservationInterval,
    pub observations: Vec<ObservationReceipt>,
    #[serde(default)]
    pub limits: Vec<CaptureLimit>,
    #[serde(default)]
    pub assumptions: Vec<String>,
    pub parent: Option<Digest>,
}

impl CaptureManifest {
    pub fn validate(&self, store: &ObjectStore) -> Result<()> {
        self.validate_with_body(|digest| store.read(digest).map(|_| ()))
    }

    /// Validate the envelope while the caller verifies each referenced body.
    /// A caller may retain those verified bytes for the rest of the operation.
    /// The callback must read and verify each digest, or reuse a body verified
    /// earlier in the same operation. Use `validate` for store-backed validation.
    pub fn validate_with_body(
        &self,
        mut verify_body: impl FnMut(&Digest) -> Result<()>,
    ) -> Result<()> {
        if self.format_version != FORMAT_VERSION
            || self.scope.instance.is_empty()
            || self.scope.data_sources.is_empty()
        {
            return Err(ArtifactError::Invalid(
                "unsupported capture version or empty scope".into(),
            ));
        }
        if self.interval.started_ms > self.interval.finished_ms {
            return Err(ArtifactError::Invalid(
                "capture interval is reversed".into(),
            ));
        }
        let mut ids = std::collections::BTreeSet::new();
        for receipt in &self.observations {
            if receipt.id.is_empty() || !ids.insert(&receipt.id) {
                return Err(ArtifactError::Invalid(
                    "empty or duplicate observation identity".into(),
                ));
            }
            if !(100..=599).contains(&receipt.response.status) {
                return Err(ArtifactError::Invalid("invalid HTTP status".into()));
            }
            verify_body(&receipt.response.body)?;
            for header in receipt
                .request
                .headers
                .keys()
                .chain(receipt.response.headers.keys())
            {
                if matches!(
                    header.to_ascii_lowercase().as_str(),
                    "authorization" | "cookie" | "set-cookie" | "proxy-authorization"
                ) {
                    return Err(ArtifactError::Invalid(
                        "credential-bearing header in saved observation".into(),
                    ));
                }
            }
        }
        for receipt in &self.observations {
            if let Some(next) = receipt
                .enumeration
                .as_ref()
                .and_then(|e| e.next_receipt.as_ref())
                && !ids.contains(next)
            {
                return Err(ArtifactError::Invalid(
                    "unresolved pagination receipt link".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ObservationKind {
    Schema {
        data_source: String,
        phase: String,
    },
    Rows {
        data_source: String,
    },
    Property {
        data_source: String,
        page: String,
        property: String,
    },
    Access {
        data_source: String,
    },
    SourceTrace {
        trace: String,
        step: usize,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObservationReceipt {
    pub id: String,
    pub kind: ObservationKind,
    pub observed_ms: u64,
    pub request: RequestReceipt,
    pub response: ResponseReceipt,
    pub enumeration: Option<EnumerationReceipt>,
    #[serde(default)]
    pub transformations: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RequestReceipt {
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub query: BTreeMap<String, Vec<String>>,
    pub body: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResponseReceipt {
    pub status: u16,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub body: Digest,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EnumerationReceipt {
    pub series: String,
    pub ordinal: u32,
    pub has_more: bool,
    pub next_receipt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RecordRef {
    pub data_source: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Query {
    RecordExists { record: RecordRef },
    Field { record: RecordRef, property: String },
    Reference { record: RecordRef, property: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Edit {
    SetField {
        record: RecordRef,
        property: String,
        value: Value,
    },
    SetReference {
        record: RecordRef,
        property: String,
        target: Option<RecordRef>,
    },
    SetReferences {
        record: RecordRef,
        property: String,
        targets: Vec<RecordRef>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TraceStep {
    Query { query: Query },
    Edit { edit: Edit },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Scenario {
    Snapshot {
        query: Query,
    },
    EditTrace {
        steps: Vec<TraceStep>,
    },
    Capability {
        feature: String,
        data_source: Option<String>,
        property: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceRequirement {
    CapturedReads,
    NativeTrace,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Obligation {
    pub id: String,
    pub required: bool,
    pub scenario: Scenario,
    pub evidence: EvidenceRequirement,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FeatureInventoryItem {
    pub data_source: String,
    pub property: Option<String>,
    pub feature: String,
    pub observations: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BehaviorContract {
    pub format_version: u32,
    pub capture: Digest,
    #[serde(default, skip_serializing_if = "BehaviorProfile::is_legacy")]
    pub behavior_profile: BehaviorProfile,
    pub obligations: Vec<Obligation>,
    pub inventory: Vec<FeatureInventoryItem>,
    #[serde(default, skip_serializing_if = "ContractInputs::is_default")]
    pub inputs: ContractInputs,
}

/// Closed declarations of supported behavior, without vendor interpretation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BehaviorProfile {
    #[default]
    #[serde(rename = "v0-single-ref-int32-double")]
    LegacyV0,
    #[serde(rename = "v1-reflist-int32-double")]
    RefListV1,
}

impl BehaviorProfile {
    pub fn is_legacy(&self) -> bool {
        *self == Self::LegacyV0
    }
}

impl std::str::FromStr for BehaviorProfile {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "v0-single-ref-int32-double" => Ok(Self::LegacyV0),
            "v1-reflist-int32-double" => Ok(Self::RefListV1),
            _ => Err(format!("unsupported behavior profile: {value}")),
        }
    }
}

impl std::fmt::Display for BehaviorProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::LegacyV0 => "v0-single-ref-int32-double",
            Self::RefListV1 => "v1-reflist-int32-double",
        })
    }
}

/// Literal edit inputs select a bounded scenario, never its expected answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractInputs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_rename: Option<String>,
}

impl ContractInputs {
    pub fn is_default(&self) -> bool {
        self.reference_rename.is_none()
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(value) = &self.reference_rename
            && (value.trim().is_empty()
                || value.len() > 1024
                || value.chars().count() > 256
                || value.chars().any(char::is_control))
        {
            return Err(ArtifactError::Invalid(
                "reference rename must contain 1..=256 characters, at most 1024 bytes, and no control characters".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DestinationIdentity {
    pub base_url: String,
    pub document_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PropertyMapping {
    pub source_property: String,
    pub destination_column: String,
    pub disposition: Disposition,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Disposition {
    Native,
    Materialized { reason: String },
    Archived { blob: Digest },
    Omitted { reason: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RowMapping {
    pub source_record: String,
    pub destination_row: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TableMapping {
    pub source_data_source: String,
    pub destination_table: String,
    pub properties: Vec<PropertyMapping>,
    pub rows: Vec<RowMapping>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CandidateManifest {
    pub format_version: u32,
    pub capture: Digest,
    pub contract: Digest,
    pub plan: Digest,
    pub run_id: String,
    pub destination: DestinationIdentity,
    pub tables: Vec<TableMapping>,
    pub created_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceTraceEvidence {
    pub format_version: u32,
    pub capture: Digest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<Digest>,
    pub origin: EvidenceOrigin,
    pub obligation: String,
    pub steps: Vec<TraceStep>,
    pub observations: Vec<ObservationReceipt>,
    pub assumptions: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub candidate: Digest,
    pub document_blob: Digest,
    pub destination_profile: String,
    pub created_ms: u64,
    pub evidence_roots: Vec<Digest>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_profile_is_omitted_and_declared_profiles_are_closed() {
        let legacy = format!(
            "{{\"format_version\":1,\"capture\":\"{}\",\"obligations\":[],\"inventory\":[]}}",
            Digest::of(b"legacy")
        );
        let contract: BehaviorContract = serde_json::from_str(&legacy).unwrap();
        assert_eq!(contract.behavior_profile, BehaviorProfile::LegacyV0);
        assert_eq!(serde_json::to_string(&contract).unwrap(), legacy);
        let mut value: Value = serde_json::from_str(&legacy).unwrap();
        value["behavior_profile"] = Value::from("v0-single-ref-int32-double");
        let explicit: BehaviorContract = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_string(&explicit).unwrap(), legacy);
        value["behavior_profile"] = Value::from("v1-reflist-int32-double");
        let expanded: BehaviorContract = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(expanded.behavior_profile, BehaviorProfile::RefListV1);
        assert_eq!(serde_json::to_value(&expanded).unwrap(), value);
        for unknown in [Value::Null, Value::from("v2"), Value::from(1)] {
            value["behavior_profile"] = unknown;
            assert!(serde_json::from_value::<BehaviorContract>(value.clone()).is_err());
        }
    }

    #[test]
    fn malformed_digests_cannot_be_deserialized_into_paths() {
        assert!(serde_json::from_str::<Digest>("\"../../secret\"").is_err());
        assert!(serde_json::from_str::<Digest>(&format!("\"{}\"", "A".repeat(64))).is_err());
    }

    #[test]
    fn object_reads_detect_modified_evidence() {
        let root = std::env::temp_dir().join(format!(
            "uncede-artifact-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let store = ObjectStore::new(&root);
        let digest = store.put(b"original observation").unwrap();
        assert_eq!(store.read(&digest).unwrap(), b"original observation");
        fs::write(
            root.join("objects").join(digest.as_str()),
            b"changed observation",
        )
        .unwrap();
        assert!(matches!(
            store.read(&digest),
            Err(ArtifactError::Integrity { .. })
        ));
        assert!(matches!(
            store.put(b"original observation"),
            Err(ArtifactError::Integrity { .. })
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_duplicate_publication_keeps_one_verified_object() {
        let root = std::env::temp_dir().join(format!(
            "uncede-artifact-concurrent-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let root = root.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    ObjectStore::new(root)
                        .put(b"shared immutable body")
                        .unwrap()
                })
            })
            .collect();
        let digests: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(digests.windows(2).all(|pair| pair[0] == pair[1]));
        let store = ObjectStore::new(&root);
        assert_eq!(store.read(&digests[0]).unwrap(), b"shared immutable body");
        assert_eq!(fs::read_dir(root.join("objects")).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_untrusted_objects_are_refused_before_reading() {
        let root = std::env::temp_dir().join(format!(
            "uncede-artifact-bound-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let store = ObjectStore::new(&root);
        let digest = store.put(b"small").unwrap();
        let file = OpenOptions::new()
            .write(true)
            .open(root.join("objects").join(digest.as_str()))
            .unwrap();
        file.set_len(MAX_OBJECT_BYTES + 1).unwrap();
        assert!(matches!(
            store.read(&digest),
            Err(ArtifactError::Invalid(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }
}
