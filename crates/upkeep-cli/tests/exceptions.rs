//! Verify exception precedence and the release selected when a newer release is blocked.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::fs;

#[test]
fn scoped_block_preserves_eligible_fallback_and_expires_at_the_run_clock() {
    let dir = tempfile::tempdir().unwrap();
    let config = r#"
version: 1
exceptions:
  regression:
    ecosystem: npm
    package: widget
    manifest: app/package.json
    block: ">=1.0.2 <2"
    reason: Regression in our adapter
    expires: "2025-01-02T00:00:00Z"
updates:
  groups:
    tools:
      ecosystem: npm
      packages: ["*"]
"#;
    fs::write(dir.path().join("upkeep.yaml"), config).unwrap();
    for sub in ["app", "other"] {
        let project = dir.path().join(sub);
        fs::create_dir(&project).unwrap();
        let owner = json!({"dependencies":{"widget":"1.0.0"}});
        fs::write(project.join("package.json"), owner.to_string()).unwrap();
        let lock = json!({"lockfileVersion":3,"packages":{"":owner,"node_modules/widget":{"version":"1.0.0"}}});
        fs::write(project.join("package-lock.json"), lock.to_string()).unwrap();
    }
    let catalog = json!({"npm":{"widget":{"name":"widget","versions":{"1.0.1":{},"1.0.2":{},"2.0.0":{}},"time":{"1.0.1":"2024-01-01T00:00:00Z","1.0.2":"2024-01-01T00:00:00Z","2.0.0":"2024-01-01T00:00:00Z"}}}});
    let run = |at: &str| {
        let out = cargo_bin_cmd!("upkeep")
            .current_dir(dir.path())
            .args(["plan", "--stdin", "--format", "json", "--as-of", at])
            .write_stdin(catalog.to_string())
            .assert()
            .success();
        serde_json::from_slice::<Value>(&out.get_output().stdout).unwrap()
    };
    let before = run("2025-01-01T23:59:59Z");
    let rows = before["entries"].as_array().unwrap();
    let row = |path: &str, target: &str| {
        rows.iter()
            .find(|r| r["declaration"]["manifest"] == path && r["target"] == target)
            .unwrap()
    };
    let blocked = row("app/package.json", "1.0.2");
    assert_eq!(blocked["policy"], "skip");
    assert_eq!(
        blocked["exceptions"][0]["reason"],
        "Regression in our adapter"
    );
    assert_eq!(blocked["matched_groups"], json!([]));
    assert_eq!(
        row("app/package.json", "1.0.1")["matched_groups"],
        json!(["tools"])
    );
    assert_eq!(row("other/package.json", "1.0.2")["policy"], "propose");
    let at = run("2025-01-02T00:00:00Z");
    let newly_eligible = at["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["target"] == "1.0.2" && r["declaration"]["manifest"] == "app/package.json")
        .unwrap();
    assert_eq!(newly_eligible["exceptions"][0]["active"], false);
    assert_eq!(newly_eligible["matched_groups"], json!(["tools"]));
    let conflict = config.replace("  regression:", "  supported:\n    ecosystem: npm\n    package: widget\n    manifest: app/package.json\n    pin: '1.0.2'\n    reason: Only supported version\n  regression:");
    fs::write(dir.path().join("upkeep.yaml"), conflict).unwrap();
    let conflicted = run("2025-01-01T23:59:59Z");
    let scoped: Vec<_> = conflicted["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["declaration"]["manifest"] == "app/package.json")
        .collect();
    assert_eq!(scoped.len(), 3);
    assert!(
        scoped
            .iter()
            .all(|r| r["policy"] == "skip" && r["matched_groups"] == json!([]))
    );
}

#[test]
fn advisory_deferral_retains_findings_and_only_skips_exclusively_deferred_fixes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("upkeep.yaml"),
        r#"
version: 1
exceptions:
  wait:
    ecosystem: npm
    package: widget
    reason: Awaiting compatibility tests
    defer: TEST-A
    expires: "2025-01-02T00:00:00Z"
  child:
    ecosystem: npm
    package: child
    manifest: package.json
    reason: Upstream fix pending
    defer: TEST-C
"#,
    )
    .unwrap();
    let owner = json!({"dependencies":{"widget":"1.0.0"}});
    fs::write(root.join("package.json"), owner.to_string()).unwrap();
    let lock = json!({"lockfileVersion":3,"packages":{"":owner,"node_modules/widget":{"version":"1.0.0"},"node_modules/child":{"version":"1.0.0"}}});
    fs::write(root.join("package-lock.json"), lock.to_string()).unwrap();
    let report = json!({"SchemaVersion":2,"ArtifactType":"filesystem","Results":[{"Target":"package-lock.json","Class":"lang-pkgs","Type":"npm","Packages":[{"Name":"widget","Version":"1.0.0"},{"Name":"child","Version":"1.0.0"}],"Vulnerabilities":[
        {"VulnerabilityID":"TEST-A","PkgName":"widget","InstalledVersion":"1.0.0","Severity":"HIGH","FixedVersion":"1.0.1, 1.0.2"},
        {"VulnerabilityID":"TEST-B","PkgName":"widget","InstalledVersion":"1.0.0","Severity":"LOW","FixedVersion":"1.0.2"},
        {"VulnerabilityID":"TEST-C","PkgName":"child","InstalledVersion":"1.0.0","Severity":"CRITICAL"}]}]});
    fs::write(root.join("trivy.json"), report.to_string()).unwrap();
    let catalog = json!({"npm":{"widget":{"name":"widget","versions":{"1.0.1":{},"1.0.2":{}},"time":{"1.0.1":"2024-01-01T00:00:00Z","1.0.2":"2024-01-01T00:00:00Z"}}}});
    for (now, active) in [
        ("2025-01-01T00:00:00Z", true),
        ("2025-01-02T00:00:00Z", false),
    ] {
        let out = cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args(["advisories", "--report", "trivy.json", "--as-of", now])
            .assert()
            .success();
        let assessment: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        let findings = assessment["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 3);
        assert_eq!(findings[0]["match_status"], "transitive");
        assert_eq!(findings[0]["deferrals"][0]["active"], true);
        assert_eq!(findings[1]["deferrals"][0]["active"], active);
        let out = cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args([
                "plan",
                "--stdin",
                "--format",
                "json",
                "--trivy-report",
                "trivy.json",
                "--as-of",
                now,
            ])
            .write_stdin(catalog.to_string())
            .assert()
            .success();
        let plan: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        let row = |target: &str| {
            plan["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["target"] == target)
                .unwrap()
        };
        assert_eq!(
            row("1.0.1")["policy"],
            if active { "skip" } else { "propose" }
        );
        assert_eq!(row("1.0.2")["policy"], "propose");
        assert_eq!(
            row("1.0.2")["reported_fix_for"],
            if active {
                json!(["TEST-B"])
            } else {
                json!(["TEST-A", "TEST-B"])
            }
        );
    }
}

#[test]
fn npm_exceptions_validate_ranges_and_keep_exact_publication_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let owner = json!({"dependencies":{"JSONStream":"1.0.0"}});
    fs::write(root.join("package.json"), owner.to_string()).unwrap();
    fs::write(root.join("package-lock.json"), json!({"lockfileVersion":3,"packages":{"":owner,"node_modules/JSONStream":{"version":"1.0.0"}}}).to_string()).unwrap();
    let catalog = json!({"npm":{"JSONStream":{"name":"JSONStream","versions":{"1.0.1":{},"1.0.2":{},"1.0.3+07":{},"1.0.3+7":{}},"time":{"1.0.1":"2024-01-01T00:00:00Z","1.0.2":"2024-01-01T00:00:00Z","1.0.3+07":"2024-01-01T00:00:00Z","1.0.3+7":"2024-01-01T00:00:00Z"}}}});
    let run = |constraint: &str| {
        fs::write(root.join("upkeep.yaml"), format!("version: 1\nexceptions:\n  hold:\n    ecosystem: npm\n    package: JSONStream\n    reason: Compatibility\n    {constraint}\nupdates:\n  groups:\n    all:\n      ecosystem: npm\n      packages: ['*']\n")).unwrap();
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args([
                "plan",
                "--stdin",
                "--format",
                "json",
                "--as-of",
                "2025-01-01T00:00:00Z",
            ])
            .write_stdin(catalog.to_string())
            .output()
            .unwrap()
    };
    assert!(!run("block: '>=1.0.2 <2.0.zz'").status.success());
    assert!(!run("block: '1.2 - 2.3 >=2'").status.success());
    assert!(!run("block: '~1.2.3 || >= +foo >1.0.0'").status.success());
    assert!(
        !run("block: '~1.2.3 || 2.1.5 +build - 2.2'")
            .status
            .success()
    );
    assert!(!run("block: '1.x.3 - 2'").status.success());
    for range in [">=v=1.2.3", "vv1.2.3 - 2.1.5", "1.2.3 - =2.1.5"] {
        assert!(!run(&format!("block: '{range}'")).status.success());
    }
    let compact = "1.0.2||".repeat(30) + "1.0.3";
    let compact = run(&format!("block: '{compact}'"));
    assert!(compact.status.success());
    let plan: Value = serde_json::from_slice(&compact.stdout).unwrap();
    let rows = plan["entries"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["target"] == "1.0.3+7" && r["policy"] == "skip")
    );
    assert!(
        rows.iter()
            .any(|r| r["target"] == "1.0.1" && r["policy"] == "propose")
    );
    assert!(!run("block: '~=>1.2.3'").status.success());
    for range in [
        "~= >1.2.3",
        "~= >>1.2.3",
        "~= =>1.2.3",
        "~ +foo >>1.2.3",
        "~> +foo =>1.2.3",
    ] {
        assert!(!run(&format!("block: '{range}'")).status.success());
    }
    assert!(!run("block: '1.x.3\u{feff}-\u{feff}2'").status.success());
    let wildcard = run("block: '>*.x'");
    assert!(wildcard.status.success());
    let plan: Value = serde_json::from_slice(&wildcard.stdout).unwrap();
    assert!(
        plan["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["policy"] == "propose")
    );
    let wildcard = run("block: '<=*.*'");
    assert!(wildcard.status.success());
    let plan: Value = serde_json::from_slice(&wildcard.stdout).unwrap();
    assert!(
        plan["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["policy"] == "skip")
    );
    let empty = run("block: '>=2 <2'");
    assert!(empty.status.success());
    let plan: Value = serde_json::from_slice(&empty.stdout).unwrap();
    assert!(
        plan["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["policy"] == "propose")
    );
    let union = run("block: '1.0.2 - 1.0.3 || >=2'");
    assert!(union.status.success());
    let plan: Value = serde_json::from_slice(&union.stdout).unwrap();
    let rows = plan["entries"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["target"] == "1.0.3+7" && r["policy"] == "skip")
    );
    assert!(rows.iter().any(|r| r["target"] == "1.0.1"
        && r["policy"] == "propose"
        && r["matched_groups"] == json!(["all"])));
    let pin = run("pin: '1.0.3+07'");
    assert!(pin.status.success());
    let plan: Value = serde_json::from_slice(&pin.stdout).unwrap();
    let rows = plan["entries"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["target"] == "1.0.3+07"
        && r["policy"] == "propose"
        && r["matched_groups"] == json!(["all"])));
    assert!(
        rows.iter()
            .any(|r| r["target"] == "1.0.3+7" && r["policy"] == "skip")
    );
}

#[test]
fn npm_zero_lower_bound_preserves_prerelease_union_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let owner = json!({"dependencies":{"JSONStream":"0.0.0"}});
    fs::write(root.join("package.json"), owner.to_string()).unwrap();
    fs::write(root.join("package-lock.json"), json!({"lockfileVersion":3,"packages":{"":owner,"node_modules/JSONStream":{"version":"0.0.0"}}}).to_string()).unwrap();
    let catalog = json!({"npm":{"JSONStream":{"name":"JSONStream","versions":{"1.2.3-alpha":{}},"time":{"1.2.3-alpha":"2024-01-01T00:00:00Z"}}}});
    for (range, policy) in [
        (">=v0.0.0 || >=1.2.3-alpha", "skip"),
        (">=0.0.0 || >=1.2.3-alpha", "propose"),
    ] {
        fs::write(root.join("upkeep.yaml"), format!("version: 1\nexceptions:\n  hold:\n    ecosystem: npm\n    package: JSONStream\n    reason: Compatibility\n    block: '{range}'\nupdates:\n  defaults:\n    major: propose\n")).unwrap();
        let output = cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args([
                "plan",
                "--stdin",
                "--format",
                "json",
                "--as-of",
                "2025-01-01T00:00:00Z",
                "--prereleases",
            ])
            .write_stdin(catalog.to_string())
            .assert()
            .success();
        let plan: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
        assert!(
            plan["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["target"] == "1.2.3-alpha" && r["policy"] == policy),
            "{range}: {plan}"
        );
    }
}
