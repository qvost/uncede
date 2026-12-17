#[cfg(not(target_os = "linux"))]
use anyhow::bail;
use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use uncede_artifact::Digest;

const JOBS_DIR: &str = ".uncede-jobs";
const CURRENT_FILE: &str = "current";
const LOCK_FILE: &str = "launch.lock";
const TRANSPORT_ENVIRONMENT: &[&str] = &[
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    // The HTTP client uses this marker to suppress HTTP_PROXY in CGI processes.
    "REQUEST_METHOD",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Queued,
    Running,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Binding {
    pub plan: Digest,
    pub destination: String,
    pub workspace: i64,
    pub token_env: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Worker {
    pub pid: u32,
    pub start_ticks: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Record {
    format_version: u32,
    pub id: String,
    pub binding: Binding,
    pub phase: Phase,
    pub worker: Worker,
    pub created_ms: u128,
    pub started_ms: Option<u128>,
    pub completed_ms: Option<u128>,
    pub exit_code: Option<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LaunchState {
    Started,
    AlreadyActive,
    AlreadyCompleted,
}

fn now_ms() -> Result<u128> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())
}

fn ensure_private_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "job path is not a regular directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "job directory permissions expose private state"
        );
    }
    Ok(())
}

fn create_private_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700).create(path)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(path)?;
    ensure_private_directory(path)
}

fn jobs_dir(run: &Path, create: bool) -> Result<Option<PathBuf>> {
    let run = run
        .canonicalize()
        .context("resolve migration run directory")?;
    ensure!(run.is_dir(), "migration run path is not a directory");
    let directory = run.join(JOBS_DIR);
    match fs::symlink_metadata(&directory) {
        Ok(_) => {
            ensure_private_directory(&directory)?;
            Ok(Some(directory))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
            create_private_directory(&directory)?;
            Ok(Some(directory))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn ensure_private_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "job state path is not a regular file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "job file permissions expose private state"
        );
    }
    Ok(())
}

fn lock(directory: &Path) -> Result<File> {
    ensure_private_directory(directory)?;
    let path = directory.join(LOCK_FILE);
    match fs::symlink_metadata(&path) {
        Ok(_) => ensure_private_file(&path)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let file = private_open(&path)?;
    ensure_private_file(&path)?;
    file.lock_exclusive()
        .context("another job operation owns this run")?;
    Ok(file)
}

fn private_open(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

fn private_create_new(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

fn record_path(directory: &Path, id: &str) -> Result<PathBuf> {
    let parsed = uuid::Uuid::parse_str(id).context("invalid job identifier")?;
    ensure!(parsed.to_string() == id, "job identifier is not canonical");
    Ok(directory.join(id).join("status.json"))
}

fn ensure_regular_or_missing(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.is_file() && !metadata.file_type().is_symlink(),
                "job state path is not a regular file"
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("job state has no parent directory")?;
    ensure_private_directory(parent)?;
    ensure_regular_or_missing(path)?;
    let temporary = parent.join(format!(".tmp-{}", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut file = private_create_new(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn write_atomic(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    write_bytes_atomic(path, &bytes)
}

fn read_record(directory: &Path, id: &str) -> Result<Record> {
    let path = record_path(directory, id)?;
    ensure_private_file(&path)?;
    let record: Record = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(
        record.format_version == 1 && record.id == id,
        "job status binding is invalid"
    );
    Ok(record)
}

fn current_id(directory: &Path) -> Result<Option<String>> {
    let path = directory.join(CURRENT_FILE);
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            ensure_private_file(&path)?;
            let id = fs::read_to_string(path)?.trim().to_owned();
            record_path(directory, &id)?;
            Ok(Some(id))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn process_identity(pid: u32) -> Result<(String, u64)> {
    #[cfg(target_os = "linux")]
    {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
        let close = stat.rfind(')').context("malformed process stat")?;
        let fields: Vec<_> = stat[close + 1..].split_whitespace().collect();
        ensure!(fields.len() > 19, "process stat is incomplete");
        Ok((fields[0].to_owned(), fields[19].parse()?))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        bail!("background jobs require Linux process identity checks")
    }
}

fn process_start_ticks(pid: u32) -> Result<u64> {
    process_identity(pid).map(|(_, start_ticks)| start_ticks)
}

fn worker_alive(record: &Record) -> bool {
    process_identity(record.worker.pid).is_ok_and(|(state, start_ticks)| {
        !matches!(state.as_str(), "Z" | "X") && start_ticks == record.worker.start_ticks
    })
}

fn write_current(directory: &Path, id: &str) -> Result<()> {
    write_bytes_atomic(&directory.join(CURRENT_FILE), format!("{id}\n").as_bytes())
}

fn configure_worker_environment(
    command: &mut Command,
    token_env: &str,
    mut lookup: impl FnMut(&str) -> Option<OsString>,
) {
    command.env_clear();
    for name in TRANSPORT_ENVIRONMENT
        .iter()
        .copied()
        .chain(std::iter::once(token_env))
    {
        if let Some(value) = lookup(name) {
            command.env(name, value);
        }
    }
}

pub(crate) fn launch(
    run: &Path,
    binding: Binding,
    executable: &Path,
    worker_args: &[OsString],
) -> Result<(Record, LaunchState)> {
    #[cfg(not(target_os = "linux"))]
    bail!("background migration jobs require Linux process identity checks");

    let directory = jobs_dir(run, true)?.context("job directory was not created")?;
    let guard = lock(&directory)?;
    if let Some(id) = current_id(&directory)? {
        let previous = read_record(&directory, &id)?;
        ensure!(
            previous.binding == binding,
            "another background job is bound to this migration run"
        );
        match previous.phase {
            Phase::Queued | Phase::Running if worker_alive(&previous) => {
                FileExt::unlock(&guard)?;
                return Ok((previous, LaunchState::AlreadyActive));
            }
            Phase::Completed => {
                FileExt::unlock(&guard)?;
                return Ok((previous, LaunchState::AlreadyCompleted));
            }
            Phase::Failed | Phase::Queued | Phase::Running => {}
        }
    }

    let id = uuid::Uuid::new_v4().to_string();
    let job_directory = directory.join(&id);
    create_private_directory(&job_directory)?;
    let stdout = private_create_new(&job_directory.join("result.json"))?;
    let stderr = private_create_new(&job_directory.join("error.log"))?;
    let mut command = Command::new(executable);
    configure_worker_environment(&mut command, &binding.token_env, |name| {
        std::env::var_os(name)
    });
    command
        .args(worker_args)
        .arg("--job-id")
        .arg(&id)
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .stdin(Stdio::piped());
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // Make the worker a session leader before exec so its PID remains the
        // identity tracked in the durable job record.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_dir_all(&job_directory);
            return Err(error).context("start detached migration worker");
        }
    };

    let setup = (|| -> Result<Record> {
        let worker = Worker {
            pid: child.id(),
            start_ticks: process_start_ticks(child.id())?,
        };
        let record = Record {
            format_version: 1,
            id: id.clone(),
            binding,
            phase: Phase::Queued,
            worker,
            created_ms: now_ms()?,
            started_ms: None,
            completed_ms: None,
            exit_code: None,
        };
        write_atomic(&job_directory.join("status.json"), &record)?;
        write_current(&directory, &id)?;
        Ok(record)
    })();

    let record = match setup {
        Ok(record) => record,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            if current_id(&directory).ok().flatten().as_deref() != Some(&id) {
                let _ = fs::remove_dir_all(&job_directory);
            }
            return Err(error);
        }
    };
    child
        .stdin
        .take()
        .context("detached migration worker has no launch handshake")?
        .write_all(&[1])?;
    FileExt::unlock(&guard)?;
    Ok((record, LaunchState::Started))
}

pub(crate) fn worker_start(run: &Path, id: &str) -> Result<Record> {
    let directory = jobs_dir(run, false)?.context("background job directory does not exist")?;
    let _guard = lock(&directory)?;
    let mut record = read_record(&directory, id)?;
    let current = Worker {
        pid: std::process::id(),
        start_ticks: process_start_ticks(std::process::id())?,
    };
    ensure!(
        record.phase == Phase::Queued && record.worker == current,
        "worker identity differs from queued job"
    );
    record.phase = Phase::Running;
    record.started_ms = Some(now_ms()?);
    write_atomic(&record_path(&directory, id)?, &record)?;
    Ok(record)
}

pub(crate) fn worker_finish(run: &Path, id: &str, exit_code: u8) -> Result<Record> {
    let directory = jobs_dir(run, false)?.context("background job directory does not exist")?;
    let _guard = lock(&directory)?;
    let mut record = read_record(&directory, id)?;
    ensure!(
        record.phase == Phase::Running && worker_alive(&record),
        "job worker identity changed before completion"
    );
    let successful = exit_code == 0 || exit_code == 2;
    let result_sync = if successful {
        let path = directory.join(id).join("result.json");
        (|| -> Result<()> {
            ensure_private_file(&path)?;
            OpenOptions::new().write(true).open(path)?.sync_all()?;
            Ok(())
        })()
        .context("sync background migration result")
    } else {
        Ok(())
    };
    record.phase = if successful && result_sync.is_ok() {
        Phase::Completed
    } else {
        Phase::Failed
    };
    record.exit_code = Some(if result_sync.is_ok() { exit_code } else { 1 });
    record.completed_ms = Some(now_ms()?);
    write_atomic(&record_path(&directory, id)?, &record)?;
    result_sync?;
    Ok(record)
}

pub(crate) fn status(run: &Path) -> Result<Option<(Record, bool)>> {
    let Some(directory) = jobs_dir(run, false)? else {
        return Ok(None);
    };
    let _guard = lock(&directory)?;
    let Some(id) = current_id(&directory)? else {
        return Ok(None);
    };
    let record = read_record(&directory, &id)?;
    let alive = worker_alive(&record);
    Ok(Some((record, alive)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_run() -> PathBuf {
        let run = std::env::temp_dir().join(format!("uncede-jobs-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&run).unwrap();
        run
    }

    fn queued_job() -> (PathBuf, String, PathBuf) {
        let run = temporary_run();
        let directory = jobs_dir(&run, true).unwrap().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let job_directory = directory.join(&id);
        create_private_directory(&job_directory).unwrap();
        let record = Record {
            format_version: 1,
            id: id.clone(),
            binding: Binding {
                plan: Digest::of(b"plan"),
                destination: "http://127.0.0.1:8484/".into(),
                workspace: 1,
                token_env: "GRIST_API_KEY".into(),
            },
            phase: Phase::Queued,
            worker: Worker {
                pid: std::process::id(),
                start_ticks: process_start_ticks(std::process::id()).unwrap(),
            },
            created_ms: now_ms().unwrap(),
            started_ms: None,
            completed_ms: None,
            exit_code: None,
        };
        write_atomic(&job_directory.join("status.json"), &record).unwrap();
        write_current(&directory, &id).unwrap();
        (run, id, job_directory)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn worker_receives_only_its_selected_credential_and_transport_settings() {
        let environment: std::collections::BTreeMap<_, OsString> = [
            ("SELECTED_TOKEN", "dummy-selected-token"),
            ("UNRELATED_CANARY", "dummy-unrelated-secret"),
            ("HTTPS_PROXY", "http://proxy.invalid:8080"),
            ("NO_PROXY", "localhost,127.0.0.1"),
            ("SSL_CERT_FILE", "/tmp/dummy-ca.pem"),
            ("REQUEST_METHOD", "GET"),
            ("SSL_CERT_OTHER_SECRET", "dummy-unrelated-secret"),
        ]
        .into_iter()
        .map(|(key, value)| (key, OsString::from(value)))
        .collect();
        let mut command = Command::new("/bin/sh");
        command.env("UNRELATED_CANARY", "dummy-inherited-secret");
        configure_worker_environment(&mut command, "SELECTED_TOKEN", |name| {
            environment.get(name).cloned()
        });
        assert_eq!(command.get_envs().count(), 5);
        assert!(command.get_args().next().is_none());
        let status = command
            .args([
                "-c",
                r#"test "$SELECTED_TOKEN" = dummy-selected-token &&
                   test "$HTTPS_PROXY" = http://proxy.invalid:8080 &&
                   test "$NO_PROXY" = localhost,127.0.0.1 &&
                   test "$SSL_CERT_FILE" = /tmp/dummy-ca.pem &&
                   test "$REQUEST_METHOD" = GET &&
                   test -z "${UNRELATED_CANARY+x}" &&
                   test -z "${SSL_CERT_OTHER_SECRET+x}""#,
            ])
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn process_identity_detects_current_process() {
        assert!(process_start_ticks(std::process::id()).is_ok());
        assert!(process_start_ticks(u32::MAX).is_err());
    }

    #[test]
    fn status_without_jobs_does_not_create_job_state() {
        let run = temporary_run();
        assert!(status(&run).unwrap().is_none());
        assert!(!run.join(JOBS_DIR).exists());
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn status_files_contain_only_credential_references() {
        let record = Record {
            format_version: 1,
            id: "a17f9538-91fb-4683-8570-e418313f650d".into(),
            binding: Binding {
                plan: Digest::of(b"plan"),
                destination: "http://127.0.0.1:8484/".into(),
                workspace: 1,
                token_env: "GRIST_API_KEY".into(),
            },
            phase: Phase::Queued,
            worker: Worker {
                pid: 42,
                start_ticks: 73,
            },
            created_ms: 10,
            started_ms: None,
            completed_ms: None,
            exit_code: None,
        };
        let json = serde_json::to_value(record).unwrap().to_string();
        assert!(json.contains("GRIST_API_KEY"));
        assert!(!json.contains("secret"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn launch_detaches_one_worker_and_deduplicates_active_jobs() {
        struct Reap(u32);

        impl Drop for Reap {
            fn drop(&mut self) {
                unsafe {
                    libc::kill(self.0 as i32, libc::SIGTERM);
                    libc::waitpid(self.0 as i32, std::ptr::null_mut(), 0);
                }
            }
        }

        let run = temporary_run();
        let binding = Binding {
            plan: Digest::of(b"plan"),
            destination: "http://127.0.0.1:8484/".into(),
            workspace: 1,
            token_env: "GRIST_API_KEY".into(),
        };
        let worker_args = vec!["-c".into(), "exec sleep 30".into()];
        let executable = Path::new("/bin/sh");
        let (first, state) = launch(&run, binding.clone(), executable, &worker_args).unwrap();
        assert_eq!(state, LaunchState::Started);
        let reap = Reap(first.worker.pid);
        assert!(worker_alive(&first));

        let (second, state) = launch(&run, binding, executable, &worker_args).unwrap();
        assert_eq!(state, LaunchState::AlreadyActive);
        assert_eq!(second.id, first.id);
        assert_eq!(second.worker, first.worker);
        drop(reap);
        assert!(!worker_alive(&first));
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn job_state_transitions_are_atomic_and_bound_to_the_worker() {
        let (run, id, job_directory) = queued_job();
        let mut result = private_create_new(&job_directory.join("result.json")).unwrap();
        result.write_all(b"{\"verdict\":\"partial\"}\n").unwrap();

        assert_eq!(worker_start(&run, &id).unwrap().phase, Phase::Running);
        let finished = worker_finish(&run, &id, 2).unwrap();
        assert_eq!(finished.phase, Phase::Completed);
        assert_eq!(finished.exit_code, Some(2));
        assert!(
            status(&run)
                .unwrap()
                .is_some_and(|(record, alive)| { record.phase == Phase::Completed && alive })
        );
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn a_result_publication_failure_cannot_complete_a_successful_job() {
        for exit_code in [0, 2] {
            let (run, id, _) = queued_job();
            worker_start(&run, &id).unwrap();
            assert!(worker_finish(&run, &id, exit_code).is_err());
            let (record, _) = status(&run).unwrap().unwrap();
            assert_eq!(record.phase, Phase::Failed);
            assert_eq!(record.exit_code, Some(1));
            assert!(record.completed_ms.is_some());
            fs::remove_dir_all(run).unwrap();
        }
    }
}
