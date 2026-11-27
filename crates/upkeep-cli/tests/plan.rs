//! Public plan command with local manifests and registry recordings.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::fs;

#[test]
fn policy_uses_exact_pins_and_keeps_range_baselines_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let npm = r#"{"dependencies":{"is-number":"0.1.1"},"devDependencies":{"is-number":"^6"}}"#;
    let py = "[project]\ndependencies = [\"sampleproject==1.2.0 ; python_version >= '3.8'\"]\n";
    fs::write(dir.path().join("package.json"), npm).unwrap();
    fs::write(dir.path().join("pyproject.toml"), py).unwrap();
    fs::write(
        dir.path().join("upkeep.yaml"),
        "version: 1\nupdates:\n  npm:\n    is-number:\n      major: skip\n",
    )
    .unwrap();
    let catalog = json!({
        "npm":{"is-number":serde_json::from_slice::<Value>(include_bytes!("../../../tests/fixtures/registry/npm/is-number.json")).unwrap()},
        "pypi":{"sampleproject":serde_json::from_slice::<Value>(include_bytes!("../../../tests/fixtures/registry/pypi/sampleproject.json")).unwrap()}
    });
    let plan = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(dir.path())
            .args([
                "plan",
                "--format",
                "json",
                "--stdin",
                "--as-of",
                "2025-01-01T00:00:00Z",
            ])
            .write_stdin(catalog.to_string())
            .assert()
            .code(4)
            .get_output()
            .stdout
            .clone()
    };
    let first = plan();
    assert_eq!(first, plan());
    let report: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(report["complete"], false);
    let rows = report["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["baseline"], "0.1.1");
    assert_eq!(rows[0]["category"], "major");
    assert_eq!(rows[0]["policy"], "skip");
    assert_eq!(rows[1]["action"], "missing_baseline");
    assert_eq!(rows[1]["candidate"], "6.0.0");
    assert_eq!(rows[2]["target"], "4.0.0");
    assert_eq!(rows[2]["policy"], "report");
    assert_eq!(
        fs::read_to_string(dir.path().join("package.json")).unwrap(),
        npm
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("pyproject.toml")).unwrap(),
        py
    );
}

#[test]
fn exact_pin_lists_patch_and_major_without_newer_or_prerelease_masking_patch() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0"},"devDependencies":{"unknown":"1.0.0"}}"#,
    )
    .unwrap();
    let catalog = json!({"npm":{"tool":{
        "name":"tool","versions":{"1.0.1":{},"1.0.2":{},"2.0.0":{},"3.0.0-rc.1":{}},
        "time":{"1.0.1":"2024-01-01T00:00:00Z","1.0.2":"2025-01-01T00:00:00Z",
            "2.0.0":"2024-02-01T00:00:00Z","3.0.0-rc.1":"2024-03-01T00:00:00Z"}
    }}});
    let run = |extra: &[&str]| {
        let mut cmd = cargo_bin_cmd!("upkeep");
        cmd.current_dir(dir.path())
            .args([
                "plan",
                "--stdin",
                "--as-of",
                "2025-01-01T00:00:00Z",
                "--minimum-days",
                "7",
                "--format",
                "json",
            ])
            .args(extra)
            .write_stdin(catalog.to_string());
        cmd
    };
    let full = run(&[]).assert().code(4);
    let report: Value = serde_json::from_slice(&full.get_output().stdout).unwrap();
    assert_eq!(report["entries"][2]["action"], "incomplete");
    let filtered = run(&["--group", "dependencies"]).assert().success();
    let report: Value = serde_json::from_slice(&filtered.get_output().stdout).unwrap();
    assert_eq!(report["complete"], true);
    assert_eq!(report["entries"][0]["policy"], "report");
    assert_eq!(report["entries"][0]["target"], "2.0.0");
    assert_eq!(report["entries"][1]["target"], "1.0.1");
    assert_eq!(report["entries"][1]["policy"], "propose");
    let preview = run(&["--group", "dependencies", "--prereleases"])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&preview.get_output().stdout).unwrap();
    assert_eq!(report["entries"][0]["target"], "3.0.0-rc.1");
}

#[test]
fn unknown_publication_time_marks_the_plan_incomplete() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0"}}"#,
    )
    .unwrap();
    let replay = json!({"npm":{"tool":{"name":"tool","versions":{"1.1.0":{}},"time":{}}}});
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(dir.path())
        .args(["plan", "--stdin", "--minimum-days", "1", "--format", "json"])
        .write_stdin(replay.to_string())
        .assert()
        .code(4);
    let report: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    assert_eq!(report["complete"], false);
    assert!(
        report["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["action"] == "incomplete")
    );
}

#[test]
fn unresolved_range_is_incomplete_even_when_every_candidate_is_too_young() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"tool":"^1"}}"#,
    )
    .unwrap();
    let replay = json!({"npm":{"tool":{"name":"tool","versions":{"1.2.0":{}},"time":{"1.2.0":"2025-01-01T00:00:00Z"}}}});
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args([
            "plan",
            "--stdin",
            "--format",
            "json",
            "--minimum-days",
            "7",
            "--as-of",
            "2025-01-02T00:00:00Z",
        ])
        .write_stdin(replay.to_string())
        .assert()
        .code(4);
    let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(report["complete"], false);
    assert_eq!(report["entries"][0]["action"], "missing_baseline");
    assert!(report["entries"][0]["candidate"].is_null());
}

#[cfg(unix)]
#[test]
fn human_plan_escapes_multiline_manifest_paths_in_entries_and_diagnostics() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("test\nproject");
    fs::create_dir(&nested).unwrap();
    fs::write(
        nested.join("package.json"),
        r#"{"dependencies":{"pkg":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(nested.join("pyproject.toml"), "[").unwrap();
    let replay = json!({"npm":{"pkg":{"name":"pkg","versions":{"1.0.1":{}},"time":{"1.0.1":"2023-01-01T00:00:00Z"}}}});
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["plan", "--stdin"])
        .write_stdin(replay.to_string())
        .assert()
        .code(4);
    let human = std::str::from_utf8(&output.get_output().stdout).unwrap();
    assert!(!human.contains("test\nproject"));
    assert!(human.contains(r"test\nproject/package.json"));
    assert!(human.contains(r"test\nproject/pyproject.toml"));
}
