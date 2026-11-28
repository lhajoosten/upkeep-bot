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

#[test]
fn plan_matches_reported_fixes_to_eligible_registry_versions_and_policy() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0","other":"1.0.0"}}"#,
    )
    .unwrap();
    let lock = json!({"lockfileVersion":3,"packages":{"":{"dependencies":{"tool":"1.0.0","other":"1.0.0"}},"node_modules/tool":{"version":"1.0.0"},"node_modules/other":{"version":"1.0.0"}}});
    fs::write(dir.path().join("package-lock.json"), lock.to_string()).unwrap();
    let finding = |id: &str, fix: &str| json!({"VulnerabilityID":id,"PkgName":"tool","InstalledVersion":"1.0.0","Severity":"HIGH","FixedVersion":fix});
    let mut report = json!({"ArtifactType":"filesystem","SchemaVersion":2,"Results":[{"Target":"package-lock.json","Class":"lang-pkgs","Type":"npm","Packages":[{"Name":"tool","Version":"1.0.0"},{"Name":"other","Version":"1.0.0"}],"Vulnerabilities":[finding("A-1","1.0.1, 1.0.2, 2.0.0"),finding("B-1","1.0.1, 1.0.4"),finding("C-1",""),finding("D-1","1.0.3+patched")]}]});
    let versions = ["1.0.1", "1.0.2", "1.0.3", "1.0.4", "2.0.0"];
    let mut metadata = json!({"name":"tool","versions":{},"time":{}});
    for v in versions {
        metadata["versions"][v] = json!({"version":v});
        metadata["time"][v] = json!(if v == "1.0.4" {
            "2025-01-01T00:00:00Z"
        } else {
            "2024-01-01T00:00:00Z"
        });
    }
    let catalog = json!({"npm":{"tool":metadata}});
    let run = |report: &Value, code: i32| {
        fs::write(dir.path().join("report.json"), report.to_string()).unwrap();
        let reply = cargo_bin_cmd!("upkeep")
            .current_dir(dir.path())
            .args([
                "plan",
                "--trivy-report",
                "report.json",
                "--stdin",
                "--format",
                "json",
                "--as-of",
                "2025-01-01T00:00:00Z",
                "--minimum-days",
                "1",
            ])
            .write_stdin(catalog.to_string())
            .assert()
            .code(code);
        serde_json::from_slice::<Value>(&reply.get_output().stdout).unwrap()
    };
    let plan = run(&report, 0);
    let rows = plan["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2]["policy"], "report");
    assert_eq!(rows[1]["target"], "1.0.2");
    assert_eq!(rows[0]["target"], "1.0.1");
    assert_eq!(rows[0]["reported_fix_for"], json!(["A-1", "B-1"]));
    assert_eq!(
        plan["advisory_assessment"]["findings"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    report["Results"][0]["Packages"] = json!([]);
    let stale = run(&report, 4);
    assert_eq!(stale["entries"], json!([]));
    assert_eq!(stale["advisory_assessment"]["complete"], false);
}

#[test]
fn advisory_plan_preserves_python_constraints_and_published_version_spelling() {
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
    let input = json!({"ArtifactType":"repository","SchemaVersion":2,"Results":[{"Target":"uv.lock","Class":"lang-pkgs","Type":"uv","Packages":[{"Name":"widget","Version":"1.2.3"},{"Name":"widget","Version":"2.1.0"}],"Vulnerabilities":[{"VulnerabilityID":"TEST-1","PkgName":"Widget","InstalledVersion":"1.2.3","Severity":"HIGH","FixedVersion":"1.2.4, 3.0"}]}]});
    fs::write(dir.path().join("trivy.json"), input.to_string()).unwrap();
    let upload = json!([{"yanked":false,"upload_time_iso_8601":"2020-01-01T00:00:00Z"}]);
    let catalog = json!({"pypi":{"widget":{"info":{"name":"widget"},"releases":{"01.2.4":upload,"1.2.5":upload,"3.0":upload}}}});
    let run = cargo_bin_cmd!("upkeep")
        .current_dir(dir.path())
        .args([
            "plan",
            "--trivy-report",
            "trivy.json",
            "--stdin",
            "--format",
            "json",
        ])
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let plan: Value = serde_json::from_slice(&run.get_output().stdout).unwrap();
    let entries = plan["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["target"], "01.2.4");
    assert_eq!(entries[0]["footprint"], "lockfile_only");
    assert_eq!(entries[0]["reported_fix_for"], json!(["TEST-1"]));
}

#[test]
fn affected_second_installation_keeps_multi_version_declaration_incomplete() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("pyproject.toml"),
        "[project]\nname='partition-test'\nversion='0.1.0'\ndependencies=['widget>=1']\n",
    )
    .unwrap();
    let original = include_str!("../../../tests/fixtures/inventory/uv-partitions/uv.lock");
    let (prefix, rest) = original.split_once("requires-dist = [").unwrap();
    let (_, suffix) = rest.split_once("\n]").unwrap();
    fs::write(
        dir.path().join("uv.lock"),
        format!("{prefix}requires-dist = [{{ name='widget', specifier='>=1' }}]{suffix}"),
    )
    .unwrap();
    let report = json!({"ArtifactType":"filesystem","SchemaVersion":2,"Results":[{"Class":"lang-pkgs","Type":"uv","Target":"uv.lock","Packages":[{"Name":"widget","Version":"1.2.3"},{"Name":"widget","Version":"2.1.0"}],"Vulnerabilities":[{"VulnerabilityID":"TEST-2","PkgName":"widget","InstalledVersion":"2.1.0","Severity":"HIGH","FixedVersion":"2.1.1"}]}]});
    fs::write(dir.path().join("trivy.json"), report.to_string()).unwrap();
    let run = cargo_bin_cmd!("upkeep")
        .current_dir(dir.path())
        .args([
            "plan",
            "--trivy-report",
            "trivy.json",
            "--stdin",
            "--format",
            "json",
        ])
        .write_stdin("{}")
        .assert()
        .code(4);
    let plan: Value = serde_json::from_slice(&run.get_output().stdout).unwrap();
    assert_eq!(plan["advisory_assessment"]["complete"], true);
    assert_eq!(plan["complete"], false);
    assert_eq!(plan["entries"][0]["action"], "incomplete");
    assert!(
        plan["entries"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("multiple locked installations")
    );
}

#[test]
fn npm_advisory_fixes_keep_numeric_build_metadata_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(root.join("package-lock.json"), json!({"lockfileVersion":3,"packages":{"":{"dependencies":{"tool":"1.0.0"}},"node_modules/tool":{"version":"1.0.0"}}}).to_string()).unwrap();
    fs::write(root.join("report.json"), json!({"ArtifactType":"filesystem","SchemaVersion":2,"Results":[{"Target":"package-lock.json","Class":"lang-pkgs","Type":"npm","Packages":[{"Name":"tool","Version":"1.0.0"}],"Vulnerabilities":[{"VulnerabilityID":"TEST-1","PkgName":"tool","InstalledVersion":"1.0.0","Severity":"HIGH","FixedVersion":"1.0.1+07"}]}]}).to_string()).unwrap();
    let catalog = json!({"npm":{"tool":{"name":"tool","versions":{"1.0.1+07":{},"1.0.1+7":{}},"time":{"1.0.1+07":"2024-01-01T00:00:00Z","1.0.1+7":"2024-01-01T00:00:00Z"}}}});
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args([
            "plan",
            "--trivy-report",
            "report.json",
            "--stdin",
            "--format",
            "json",
        ])
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let plan: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    let targets: Vec<_> = plan["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["target"].as_str())
        .collect();
    assert_eq!(targets, ["1.0.1+07"]);
}
