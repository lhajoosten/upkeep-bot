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
            .args(["plan", "--stdin", "--as-of", "2025-01-01T00:00:00Z"])
            .write_stdin(catalog.to_string())
            .assert()
            .success()
            .get_output()
            .stdout
            .clone()
    };
    let first = plan();
    assert_eq!(first, plan());
    let rows: Vec<Value> = serde_json::from_slice(&first).unwrap();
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
