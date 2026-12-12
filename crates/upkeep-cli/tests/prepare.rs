//! Stale plan rejection through the public planning and preparation commands.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn changed_lockfile_rejects_the_saved_plan_and_preserves_the_checkout() {
    let checkout = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let manifest = r#"{"name":"demo","dependencies":{"widget":"1.0.0"}}"#;
    let lock = json!({
        "lockfileVersion": 3,
        "packages": {
            "": {"name":"demo","dependencies":{"widget":"1.0.0"}},
            "node_modules/widget": {"version":"1.0.0"}
        }
    })
    .to_string();
    let root = checkout.path();
    fs::write(root.join("package.json"), manifest).unwrap();
    fs::write(root.join("package-lock.json"), &lock).unwrap();
    for args in [
        &["init", "--quiet"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "seed",
        ],
    ] {
        assert!(
            Command::new("git")
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let catalog = json!({"npm":{"widget":{
        "name":"widget","versions":{"1.0.1":{}},
        "time":{"1.0.1":"2024-01-01T00:00:00Z"}
    }}});
    let plan = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args(["plan", "--stdin", "--format", "json"])
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&plan.get_output().stdout).unwrap();
    assert_eq!(report["entries"][0]["target"], "1.0.1");
    let saved = operator.path().join("plan.json");
    let patch = operator.path().join("widget.patch");
    fs::write(&saved, &plan.get_output().stdout).unwrap();
    let changed = format!("{lock}\n");
    fs::write(root.join("package-lock.json"), &changed).unwrap();
    let reject = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args([
                "prepare",
                "--manifest",
                "package.json",
                "--group",
                "dependencies",
                "--package",
                "widget",
                "--target",
                "1.0.1",
                "--resolver-image",
                "unneeded",
                "--resolver-cache",
            ])
            .arg(operator.path())
            .arg("--plan")
            .arg(&saved)
            .arg("--output")
            .arg(&patch)
            .assert()
            .code(5)
    };
    assert!(String::from_utf8_lossy(&reject().get_output().stderr).contains("plan input changed"));
    assert!(!patch.exists());
    assert_eq!(
        fs::read_to_string(root.join("package.json")).unwrap(),
        manifest
    );
    assert_eq!(
        fs::read_to_string(root.join("package-lock.json")).unwrap(),
        changed
    );
    fs::write(root.join("package-lock.json"), &lock).unwrap();
    let mut security_plan = report.clone();
    security_plan["entries"][0]["reported_fix_for"] = json!(["TEST-1"]);
    fs::write(&saved, security_plan.to_string()).unwrap();
    assert!(
        String::from_utf8_lossy(&reject().get_output().stderr)
            .contains("advisory evidence disagree")
    );
    security_plan["advisory_assessment"] = json!({"complete":true,"report_sha256":"1".repeat(64)});
    fs::write(&saved, security_plan.to_string()).unwrap();
    assert!(
        String::from_utf8_lossy(&reject().get_output().stderr).contains("requires --scanner-image")
    );
    assert!(!patch.exists());
    fs::write(&saved, report.to_string()).unwrap();
    fs::write(
        root.join("upkeep.yaml"),
        "version: 1\nupdates:\n  defaults:\n    patch: skip\n",
    )
    .unwrap();
    assert!(
        String::from_utf8_lossy(&reject().get_output().stderr)
            .contains("plan configuration changed")
    );
    assert!(!patch.exists());
}

#[test]
fn npm_build_identity_survives_planning_and_preparation() {
    run_fixture("npm_build_identity.py");
}

#[test]
#[cfg(unix)]
fn npm_transitive_advisory_requires_a_trusted_publication_and_rescan() {
    run_fixture("npm_leaf.py");
}

fn run_fixture(name: &str) {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let output = Command::new("python3")
        .arg(fixture)
        .arg(env!("CARGO_BIN_EXE_upkeep"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
