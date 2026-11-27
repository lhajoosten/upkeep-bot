//! Exercise lockfile coverage and resolved versions through the public CLI.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn inventory(root: &Path, code: i32) -> Value {
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .arg("inventory")
        .assert()
        .code(code);
    serde_json::from_slice(&result.get_output().stdout).unwrap()
}

#[test]
fn lockfile_locations_preserve_duplicate_versions_and_direct_declarations() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"tool":"^1"}}"#,
    )
    .unwrap();
    let lock = json!({"lockfileVersion":3,"packages":{"":{"dependencies":{"tool":"^1"}},
        "node_modules/tool":{"version":"1.9.0"},"node_modules/tool/node_modules/child":{"version":"2.0.0"},
        "node_modules/child":{"version":"3.0.0"}}});
    fs::write(root.path().join("package-lock.json"), lock.to_string()).unwrap();
    let first = inventory(root.path(), 0);
    assert_eq!(inventory(root.path(), 0), first);
    assert_eq!(first["resolved"][0]["version"], "3.0.0");
    assert_eq!(
        first["resolved"][1]["declarations"][0]["group"],
        "dependencies"
    );
    assert_eq!(first["resolved"][2]["version"], "2.0.0");
    assert_eq!(first["resolved"][2]["declarations"], json!([]));
    assert_eq!(
        fs::read_to_string(root.path().join("package-lock.json")).unwrap(),
        lock.to_string()
    );
}

#[test]
fn missing_and_stale_lockfiles_keep_declarations_visible() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"tool":"^2"}}"#,
    )
    .unwrap();
    let missing = inventory(root.path(), 4);
    assert_eq!(missing["discovery"]["dependencies"][0]["name"], "tool");
    assert_eq!(missing["lockfiles"], json!([]));
    fs::write(root.path().join("package-lock.json"),r#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"tool":"^1"}},"node_modules/tool":{"version":"1.1.0"}}}"#).unwrap();
    let stale = inventory(root.path(), 4);
    assert_eq!(stale["resolved"], json!([]));
    assert_eq!(stale["diagnostics"][0]["manifest"], "package-lock.json");
}

#[test]
fn disabled_manager_and_empty_repository_have_explicit_coverage() {
    let root = tempfile::tempdir().unwrap();
    let empty = inventory(root.path(), 0);
    assert_eq!(empty["complete"], true);
    assert_eq!(empty["summary"]["manifests"], 0);
    fs::write(
        root.path().join("upkeep.yaml"),
        "version: 1\nmanagers: [python]",
    )
    .unwrap();
    fs::write(root.path().join("package.json"), "{}").unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(report["excluded_ecosystems"], json!(["npm"]));
    assert_eq!(report["summary"]["lockfiles"], 0);
}
