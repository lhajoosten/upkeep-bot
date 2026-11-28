//! Offline Trivy matching through the public command.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn inspect(root: &Path, result: Value, exit: i32) -> Value {
    let input = json!({"SchemaVersion":2,"ArtifactType":"filesystem","Results":[result]});
    fs::write(root.join("trivy.json"), input.to_string()).unwrap();
    let run = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args(["advisories", "--report", "trivy.json"])
        .assert()
        .code(exit);
    serde_json::from_slice(&run.get_output().stdout).unwrap()
}

#[test]
fn matches_direct_and_transitive_findings_and_reports_stale_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let owner = json!({"dependencies":{"tool":"^1"}});
    fs::write(dir.path().join("package.json"), owner.to_string()).unwrap();
    let lock = json!({"lockfileVersion":3,"packages":{"":owner,"node_modules/tool":{"version":"1.2.0"},"node_modules/child":{"version":"2.0.0"}}});
    fs::write(dir.path().join("package-lock.json"), lock.to_string()).unwrap();
    let mut result = json!({"Target":"package-lock.json","Class":"lang-pkgs","Type":"npm","Packages":[{"Name":"child","Version":"2.0.0"},{"Name":"tool","Version":"1.2.0"}],"Vulnerabilities":[
        {"VulnerabilityID":"TEST-2","PkgName":"tool","InstalledVersion":"1.2.0","Severity":"LOW","FixedVersion":"1.3.0, 2.1.0"},
        {"VulnerabilityID":"TEST-1","PkgName":"child","InstalledVersion":"2.0.0","Severity":"CRITICAL"}
    ]});
    let report = inspect(dir.path(), result.clone(), 0);
    assert_eq!(report["complete"], true);
    assert_eq!(report["findings"][0]["match_status"], "transitive");
    assert_eq!(report["findings"][0]["reported_fixes"], json!([]));
    assert_eq!(report["findings"][1]["match_status"], "direct");
    assert_eq!(
        report["findings"][1]["reported_fixes"],
        json!(["1.3.0", "2.1.0"])
    );
    result["Vulnerabilities"][0]["FixedVersion"] =
        json!("1.3.0, https://example.invalid/raw-value");
    let incomplete = inspect(dir.path(), result.clone(), 4);
    assert_eq!(incomplete["findings"][1]["fix_evidence"], "incomplete");
    assert_eq!(
        incomplete["findings"][1]["reported_fixes"],
        json!(["1.3.0"])
    );
    assert!(!incomplete.to_string().contains("raw-value"));
    result["Vulnerabilities"] = json!([]);
    assert_eq!(
        inspect(dir.path(), result.clone(), 0)["findings"],
        json!([])
    );
    let nested = dir.path().join("extra");
    fs::create_dir(&nested).unwrap();
    fs::write(
        nested.join("package.json"),
        r#"{"dependencies":{"dep":"1.0.0"}}"#,
    )
    .unwrap();
    let incomplete_inventory = inspect(dir.path(), result.clone(), 4);
    assert_eq!(
        incomplete_inventory["inventory_diagnostics"][0]["owner"],
        "extra/package.json"
    );
    assert_eq!(
        incomplete_inventory["inventory_diagnostics"][0]["code"],
        "missing_lockfile"
    );
    fs::write(nested.join("package.json"), "{").unwrap();
    let malformed_manifest = inspect(dir.path(), result.clone(), 4);
    assert_eq!(
        malformed_manifest["discovery_diagnostics"][0]["manifest"],
        "extra/package.json"
    );
    assert_eq!(
        malformed_manifest["discovery_diagnostics"][0]["code"],
        "invalid_manifest"
    );
    result["Packages"] = json!([]);
    let stale = inspect(dir.path(), result.clone(), 4);
    assert_eq!(
        stale["diagnostics"][0]["code"],
        "installed_package_missing_from_report"
    );
    result["Target"] = json!("https://example.invalid/private");
    let unknown = inspect(dir.path(), result, 4);
    assert!(!unknown.to_string().contains("example.invalid"));
    assert_eq!(unknown["complete"], false);
}

#[test]
fn python_versions_match_by_pep440_across_lockfile_partitions() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("pyproject.toml"),
        include_bytes!("../../../tests/fixtures/inventory/uv-partitions/pyproject.toml"),
    )
    .unwrap();
    fs::write(
        dir.path().join("uv.lock"),
        include_bytes!("../../../tests/fixtures/inventory/uv-partitions/uv.lock"),
    )
    .unwrap();
    let mut result = json!({"Target":"uv.lock","Class":"lang-pkgs","Type":"uv","Packages":[{"Name":"Widget","Version":"1.2.3.0"},{"Name":"widget","Version":"2.1.0"}],"Vulnerabilities":[{"VulnerabilityID":"TEST-1","PkgName":"WIDGET","InstalledVersion":"01.2.3","Severity":"HIGH","FixedVersion":"1!2.0.post1"}]});
    let report = inspect(dir.path(), result.clone(), 0);
    assert_eq!(report["findings"][0]["location"], "widget==1.2.3");
    result["Vulnerabilities"][0]["InstalledVersion"] = json!("1.2.4");
    assert_eq!(
        inspect(dir.path(), result, 4)["findings"][0]["match_status"],
        "unmatched"
    );
}

#[test]
fn a_truncated_report_cannot_indicate_a_clean_scan() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("trivy.json"), "{").unwrap();
    let run = cargo_bin_cmd!("upkeep")
        .current_dir(dir.path())
        .args(["advisories", "--report", "trivy.json"])
        .assert()
        .code(4);
    assert!(run.get_output().stdout.is_empty());
}

#[test]
fn duplicate_installations_do_not_guess_a_remediation_location() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0"}}"#,
    )
    .unwrap();
    let lock = json!({"lockfileVersion":3,"packages":{"":{"dependencies":{"tool":"1.0.0"}},
      "node_modules/tool":{"version":"1.0.0"},"node_modules/child":{"version":"2.0.0"},
      "node_modules/tool/node_modules/child":{"version":"2.0.0"}}});
    fs::write(dir.path().join("package-lock.json"), lock.to_string()).unwrap();
    let result = json!({"Target":"package-lock.json","Class":"lang-pkgs","Type":"npm",
      "Packages":[{"Name":"child","Version":"2.0.0"},{"Name":"tool","Version":"1.0.0"}],
      "Vulnerabilities":[{"VulnerabilityID":"TEST-1","PkgName":"child","InstalledVersion":"2.0.0","Severity":"HIGH"}]});
    let out = inspect(dir.path(), result, 4);
    assert_eq!(out["findings"][0]["match_status"], "ambiguous");
    assert!(out["findings"][0]["location"].is_null());
}
