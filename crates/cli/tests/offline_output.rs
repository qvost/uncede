use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "uncede-cli-output-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_uncede"))
        .args(args)
        .output()
        .unwrap()
}

fn success(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.ends_with(b"\n"));
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn offline_import_inspect_and_assess_preserve_complete_output() {
    let scratch = Scratch::new();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../capture/tests/fixtures/customers-tasks/capture.json");
    let capture = scratch.0.join("capture");
    let imported = run(&["capture", "import", path(&fixture), "--out", path(&capture)]);
    let sealed = uncede_capture::open_capture(&capture).unwrap();
    let expected_import = json!({
        "capture": sealed.root,
        "origin": sealed.manifest.origin,
        "store": capture,
        "observations": sealed.manifest.observations.len(),
        "limits": sealed.manifest.limits,
        "assumptions": sealed.manifest.assumptions,
    });
    assert_eq!(success(&imported), expected_import);
    assert_eq!(
        imported
            .stdout
            .iter()
            .filter(|byte| **byte == b'\n')
            .count(),
        1
    );

    let compact = run(&["inspect", "--capture", path(&capture)]);
    let pretty = run(&["--pretty", "inspect", "--capture", path(&capture)]);
    let expected_inspect = json!({
        "capture": sealed.root,
        "manifest": sealed.manifest,
        "integrity": "verified",
        "behavior": "not evaluated",
    });
    assert_eq!(success(&compact), expected_inspect);
    assert_eq!(success(&pretty), expected_inspect);
    assert!(pretty.stdout.len() > compact.stdout.len());

    let run_dir = scratch.0.join("run");
    let args = [
        "assess",
        "--capture",
        path(&capture),
        "--out",
        path(&run_dir),
    ];
    let assessment = success(&run(&args));
    assert_eq!(assessment.as_object().unwrap().len(), 2);
    assert_eq!(assessment["run"], json!(run_dir));
    let plan = uncede_artifact::read_reference(&run_dir.join("plan.ref"), "plan").unwrap();
    let contract =
        uncede_artifact::read_reference(&run_dir.join("contract.ref"), "contract").unwrap();
    let sealed_plan: uncede_migrate::Plan = uncede_artifact::ObjectStore::new(&run_dir)
        .read_json(&plan)
        .unwrap();
    assert!(!sealed_plan.disclosures.is_empty());
    assert_eq!(
        assessment["assessment"],
        json!({"plan": plan, "contract": contract, "ready": true, "blockers": [], "disclosures": sealed_plan.disclosures})
    );
    assert_eq!(
        success(&run(&[
            "assess",
            "--capture",
            path(&capture),
            "--out",
            path(&run_dir),
            "--pretty",
        ])),
        assessment
    );

    let reference = capture.join("capture.ref");
    fs::write(reference, b"not a valid capture reference").unwrap();
    let rejected = run(&["inspect", "--capture", path(&capture)]);
    assert_eq!(rejected.status.code(), Some(1));
    assert!(rejected.stdout.is_empty());
    assert!(!rejected.stderr.is_empty());
}
