//! Exercise the scheduled monitoring entry point with a recorded registry.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn run(root: &Path, catalog: &str, limit: &str, code: i32) -> Value {
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args([
            "monitor",
            "--path",
            ".",
            "--target",
            "org/project",
            "--stdin",
            "--as-of",
            "2025-01-01T00:00:00Z",
            "--max-registry-packages",
            limit,
        ])
        .write_stdin(catalog)
        .assert()
        .code(code);
    serde_json::from_slice(&result.get_output().stdout).unwrap()
}

#[test]
fn deterministic_read_only_monitoring_and_partial_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(run(root, "{}", "2", 0)["status"], "no_updates");
    let owner = json!({"dependencies":{"tool":"1.0.0","widget":"1.0.0"}});
    fs::write(root.join("package.json"), owner.to_string()).unwrap();
    let lock=json!({"lockfileVersion":3,"packages":{"":owner,"node_modules/tool":{"version":"1.0.0"},"node_modules/widget":{"version":"1.0.0"}}}).to_string();
    fs::write(root.join("package-lock.json"), &lock).unwrap();
    let mut npm = json!({});
    for name in ["tool", "widget"] {
        npm[name] =
            json!({"name":name,"versions":{"1.0.1":{}},"time":{"1.0.1":"2024-12-01T00:00:00Z"}});
    }
    let catalog = json!({"npm":npm}).to_string();
    let report = run(root, &catalog, "2", 0);
    assert_eq!(report, run(root, &catalog, "2", 0));
    assert_eq!(report["target"], "org/project");
    assert_eq!(report["mode"], "report_only");
    assert_eq!(report["status"], "updates_available");
    assert_eq!(report["registry_packages"], 2);
    assert_eq!(report["proposals"], 2);
    assert_eq!(report["plan"]["entries"].as_array().unwrap().len(), 2);
    let partial = run(root, &catalog, "1", 4);
    assert_eq!(partial["registry_packages"], 1);
    assert_eq!(partial["status"], "partial");
    assert_eq!(
        partial["plan"]["entries"][1]["reason"],
        "monitoring registry package limit reached"
    );
    assert_eq!(
        fs::read_to_string(root.join("package-lock.json")).unwrap(),
        lock
    );
    fs::remove_file(root.join("package-lock.json")).unwrap();
    let missing = run(root, &catalog, "2", 4);
    assert_eq!(missing["status"], "partial");
    assert_eq!(
        missing["plan"]["inventory_diagnostics"][0]["code"],
        "missing_lockfile"
    );
    fs::write(root.join("upkeep.yaml"), "version: 1\nmanagers: [python]").unwrap();
    let excluded = run(root, "{}", "1", 0);
    assert_eq!(excluded["status"], "no_updates");
    assert_eq!(excluded["registry_packages"], 0);
    assert_eq!(excluded["excluded_ecosystems"], json!(["npm"]));
}

#[test]
fn fatal_inputs_emit_a_failed_run_with_the_original_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(run(dir.path(), "{", "1", 4)["status"], "failed");
    fs::write(dir.path().join("upkeep.yaml"), "broken").unwrap();
    let failed = run(dir.path(), "{}", "1", 3);
    assert_eq!(failed["exit_code"], 3);
    assert_eq!(failed["status"], "failed");
    assert!(failed.get("plan").is_none());
}

#[test]
fn monitor_applies_package_exceptions_before_selecting_proposals() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let owner = json!({"dependencies":{"widget":"1.0.0"}});
    fs::write(root.join("package.json"), owner.to_string()).unwrap();
    let lock = json!({"lockfileVersion":3,"packages":{"":owner,"node_modules/widget":{"version":"1.0.0"}}}).to_string();
    fs::write(root.join("package-lock.json"), &lock).unwrap();
    fs::write(root.join("upkeep.yaml"), "version: 1\nexceptions:\n  regression:\n    ecosystem: npm\n    package: widget\n    block: '>=1.0.2 <2'\n    reason: Regression\n").unwrap();
    let catalog = json!({"npm":{"widget":{"name":"widget","versions":{"1.0.1":{},"1.0.2":{}},"time":{"1.0.1":"2024-01-01T00:00:00Z","1.0.2":"2024-01-01T00:00:00Z"}}}}).to_string();
    let report = run(root, &catalog, "1", 0);
    assert_eq!(report["mode"], "report_only");
    assert_eq!(report["status"], "updates_available");
    assert_eq!(report["proposals"], 1);
    let entries = report["plan"]["entries"].as_array().unwrap();
    let blocked = entries.iter().find(|e| e["target"] == "1.0.2").unwrap();
    assert_eq!(blocked["policy"], "skip");
    assert_eq!(blocked["exceptions"][0]["reason"], "Regression");
    let fallback = entries.iter().find(|e| e["target"] == "1.0.1").unwrap();
    assert_eq!(fallback["policy"], "propose");
    assert_eq!(
        fs::read_to_string(root.join("package-lock.json")).unwrap(),
        lock
    );
}

#[test]
fn checks_lock_coverage_before_spending_budget_and_shares_package_lookups() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (project, name) in [
        ("broken", "alpha"),
        ("first", "widget"),
        ("second", "widget"),
    ] {
        let path = root.join(project);
        fs::create_dir(&path).unwrap();
        let owner = json!({"dependencies": {name: "1.0.0"}});
        fs::write(path.join("package.json"), owner.to_string()).unwrap();
        let lockfile = if name == "alpha" {
            "{".to_owned()
        } else {
            json!({"lockfileVersion":3, "packages":{"":owner, "node_modules/widget":{"version":"1.0.0"}}}).to_string()
        };
        fs::write(path.join("package-lock.json"), lockfile).unwrap();
    }
    let catalog = json!({"npm":{"widget":{"name":"widget","versions":{"1.0.1":{}},
        "time":{"1.0.1":"2024-01-01T00:00:00Z"}}}})
    .to_string();
    let summary = run(root, &catalog, "1", 4);
    assert_eq!(summary["status"], "partial");
    assert_eq!(summary["registry_packages"], 1);
    assert_eq!(summary["proposals"], 2);
    let entries = summary["plan"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["action"], "incomplete");
    assert!(
        entries[0]["reason"]
            .as_str()
            .unwrap()
            .contains("invalid npm lockfile")
    );
    for entry in &entries[1..] {
        assert_eq!(entry["target"], "1.0.1");
    }

    let missing = run(root, "{}", "1", 4);
    assert_eq!(missing["registry_packages"], 1);
    for entry in &missing["plan"]["entries"].as_array().unwrap()[1..] {
        assert_eq!(entry["reason"], "registry catalog lacks npm package widget");
    }
}
