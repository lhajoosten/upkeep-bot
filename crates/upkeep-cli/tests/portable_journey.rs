//! Offline public CLI journey on each supported host platform.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn tree_paths(root: &Path) -> Vec<(PathBuf, bool, bool)> {
    fn visit(root: &Path, directory: &Path, entries: &mut Vec<(PathBuf, bool, bool)>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            let path = entry.path();
            entries.push((
                path.strip_prefix(root).unwrap().to_owned(),
                kind.is_dir(),
                kind.is_symlink(),
            ));
            if kind.is_dir() {
                visit(root, &path, entries);
            }
        }
    }
    let mut entries = Vec::new();
    visit(root, root, &mut entries);
    entries.sort();
    entries
}

#[test]
fn nested_mixed_repository_has_stable_relative_paths_and_stays_read_only() {
    let root = tempfile::tempdir().unwrap();
    let npm = root.path().join("apps/web");
    let python = root.path().join("services/api");
    fs::create_dir_all(&npm).unwrap();
    fs::create_dir_all(&python).unwrap();
    let inputs = [
        ("apps/web/package.json", r#"{"dependencies":{"js":"^1"}}"#.as_bytes()),
        ("apps/web/package-lock.json", r#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"js":"^1"}},"node_modules/js":{"version":"1.0.0"}}}"#.as_bytes()),
        ("services/api/pyproject.toml", include_bytes!("../../../tests/fixtures/inventory/uv/pyproject.toml").as_slice()),
        ("services/api/uv.lock", include_bytes!("../../../tests/fixtures/inventory/uv/uv.lock").as_slice()),
    ];
    for (path, bytes) in inputs {
        fs::write(root.path().join(path), bytes).unwrap();
    }
    let initial_tree = tree_paths(root.path());
    let catalog = json!({"npm":{"js":{"name":"js","versions":{"1.2.0":{}},"time":{"1.2.0":"2023-01-01T00:00:00Z"}}},
        "pypi":{"widget":{"info":{"name":"widget"},"releases":{"1.2.4":[{"yanked":false,"upload_time_iso_8601":"2023-01-01T00:00:00Z"}]}}}});
    for (limit, code, status) in [("1", 4, "partial"), ("2", 0, "updates_available")] {
        let output = cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .args([
                "monitor",
                "--stdin",
                "--as-of",
                "2025-01-01T00:00:00Z",
                "--target",
                "fixture/mixed",
                "--max-registry-packages",
                limit,
            ])
            .write_stdin(catalog.to_string())
            .assert()
            .code(code);
        let report: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
        assert_eq!(report["mode"], "report_only");
        assert_eq!(report["status"], status);
        assert_eq!(tree_paths(root.path()), initial_tree);
    }
    for command in ["scan", "inventory", "plan"] {
        let run = || {
            let mut cmd = cargo_bin_cmd!("upkeep");
            cmd.current_dir(root.path()).arg(command);
            if command == "scan" {
                cmd.args(["--format", "json"]);
            }
            if command == "plan" {
                cmd.args([
                    "--format",
                    "json",
                    "--stdin",
                    "--as-of",
                    "2025-01-01T00:00:00Z",
                ])
                .write_stdin(catalog.to_string());
            }
            cmd.assert().success().get_output().stdout.clone()
        };
        let output = run();
        assert_eq!(output, run());
        let report: Value = serde_json::from_slice(&output).unwrap();
        match command {
            "scan" => assert_eq!(
                report["manifests"],
                json!(["apps/web/package.json", "services/api/pyproject.toml"])
            ),
            "inventory" => {
                assert_eq!(
                    report["project_coverage"],
                    json!({
                        "apps/web/package.json": "completed",
                        "services/api/pyproject.toml": "completed"
                    })
                );
                assert_eq!(report["declaration_only"], json!([]));
                assert_eq!(report["excluded_manifests_omitted"], 0);
                assert_eq!(
                    report["lockfiles"],
                    json!(["apps/web/package-lock.json", "services/api/uv.lock"])
                );
                assert_eq!(
                    report["resolved"][0]["declarations"][0]["manifest"],
                    "apps/web/package.json"
                );
            }
            _ => {
                assert_eq!(
                    report["entries"][0]["resolution"]["lockfile"],
                    "apps/web/package-lock.json"
                );
                assert!(report["input_sha256"].get("services/api/uv.lock").is_some());
            }
        }
    }
    assert_eq!(tree_paths(root.path()), initial_tree);
    for (path, bytes) in inputs {
        assert_eq!(fs::read(root.path().join(path)).unwrap(), bytes);
    }
}

#[test]
fn nested_inventory_and_standalone_advisories_keep_portable_paths() {
    let root = tempfile::tempdir().unwrap();
    for directory in ["apps/web", "apps/missing", "apps/broken"] {
        fs::create_dir_all(root.path().join(directory)).unwrap();
    }
    fs::write(
        root.path().join("apps/web/package.json"),
        r#"{"dependencies":{"tool":"^1"}}"#,
    )
    .unwrap();
    fs::write(root.path().join("apps/web/package-lock.json"), r#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"tool":"^1"}},"node_modules/tool":{"version":"1.2.0"}}}"#).unwrap();
    fs::write(
        root.path().join("apps/missing/package.json"),
        r#"{"dependencies":{"dep":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(root.path().join("apps/broken/package.json"), "{").unwrap();
    let scanner = json!({"SchemaVersion":2,"ArtifactType":"filesystem","Results":[{
        "Target":"apps/web/package-lock.json","Class":"lang-pkgs","Type":"npm",
        "Packages":[{"Name":"tool","Version":"1.2.0"}],
        "Vulnerabilities":[{"VulnerabilityID":"TEST-1","PkgName":"tool","InstalledVersion":"1.2.0","Severity":"HIGH"}]
    }]});
    fs::write(root.path().join("report.json"), scanner.to_string()).unwrap();
    let inventory = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("inventory")
        .assert()
        .code(4);
    let inventory: Value = serde_json::from_slice(&inventory.get_output().stdout).unwrap();
    assert_eq!(
        inventory["project_coverage"]["apps/missing/package.json"],
        "missing_lockfile"
    );
    assert_eq!(
        inventory["declaration_only"][0]["manifest"],
        "apps/missing/package.json"
    );
    assert_eq!(inventory["excluded_manifests_omitted"], 0);
    let advisory = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["advisories", "--report", "report.json"])
        .assert()
        .code(4);
    let advisory: Value = serde_json::from_slice(&advisory.get_output().stdout).unwrap();
    assert_eq!(
        advisory["findings"][0]["lockfile"],
        "apps/web/package-lock.json"
    );
    assert!(
        advisory["inputs"]
            .get("apps/web/package-lock.json")
            .is_some()
    );
    assert_eq!(
        advisory["discovery_diagnostics"][0]["manifest"],
        "apps/broken/package.json"
    );
    assert!(
        advisory["inventory_diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |diagnostic| diagnostic["owner"] == "apps/missing/package.json"
                    && diagnostic["code"] == "missing_lockfile"
            )
    );
}

#[cfg(unix)]
#[test]
fn unix_literal_backslash_remains_part_of_the_filename() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("literal\\name");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("package.json"), "{}").unwrap();
    fs::write(
        directory.join("package-lock.json"),
        r#"{"lockfileVersion":3,"packages":{"":{}}}"#,
    )
    .unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args([
            "plan",
            "--format",
            "json",
            "--stdin",
            "--as-of",
            "2025-01-01T00:00:00Z",
        ])
        .write_stdin("{}")
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    assert!(
        report["input_sha256"]
            .get("literal\\name/package.json")
            .is_some()
    );
    assert!(
        report["input_sha256"]
            .get("literal\\name/package-lock.json")
            .is_some()
    );
}

#[test]
fn nested_unscanned_lockfile_in_plan_uses_portable_path() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("apps/web");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("package.json"), "{}").unwrap();
    fs::write(
        nested.join("package-lock.json"),
        r#"{"lockfileVersion":3,"packages":{"":{}}}"#,
    )
    .unwrap();
    let report_path = root.path().join("report.json");
    fs::write(
        &report_path,
        r#"{"SchemaVersion":2,"ArtifactType":"filesystem","Results":[]}"#,
    )
    .unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args([
            "plan",
            "--format",
            "json",
            "--stdin",
            "--as-of",
            "2025-01-01T00:00:00Z",
            "--trivy-report",
        ])
        .arg(report_path)
        .write_stdin("{}")
        .assert()
        .code(4);
    let report: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    assert_eq!(
        report["advisory_assessment"]["diagnostics"][0],
        json!({"code":"unscanned_lockfile", "lockfile":"apps/web/package-lock.json"})
    );
}

#[test]
fn plan_input_keys_keep_path_component_order() {
    let root = tempfile::tempdir().unwrap();
    for directory in ["a", "a-b"] {
        let path = root.path().join(directory);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("package.json"), "{}").unwrap();
        fs::write(
            path.join("package-lock.json"),
            r#"{"lockfileVersion":3,"packages":{"":{}}}"#,
        )
        .unwrap();
    }
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args([
            "plan",
            "--format",
            "json",
            "--stdin",
            "--as-of",
            "2025-01-01T00:00:00Z",
        ])
        .write_stdin("{}")
        .assert()
        .success();
    let text = std::str::from_utf8(&output.get_output().stdout).unwrap();
    assert!(text.find("a/package.json").unwrap() < text.find("a-b/package.json").unwrap());
}

#[test]
fn branch_handoff_checks_platform_before_accessing_inputs() {
    let dir = tempfile::tempdir().unwrap();
    for provider in ["github", "gitlab"] {
        for option in ["--stage-branch", "--resume-branch"] {
            let command = if cfg!(unix) { "preview" } else { "publish" };
            let output = cargo_bin_cmd!("upkeep")
                .current_dir(dir.path())
                .args([
                    &format!("{provider}-{command}"),
                    option,
                    "receipt",
                    "--report",
                    "missing-report",
                    "--patch",
                    "missing-patch",
                ])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(5));
            let expected = if cfg!(unix) {
                "branch handoff requires publication"
            } else {
                "branch handoff requires Unix directory synchronization"
            };
            assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
        }
    }
    assert!(tree_paths(dir.path()).is_empty());
}

#[test]
fn delivery_entry_points_keep_explicit_prepared_inputs() {
    for provider in ["azure", "source", "github", "gitlab"] {
        let cmd = format!("{provider}-preview");
        let result = cargo_bin_cmd!("upkeep")
            .args([&cmd, "--help"])
            .assert()
            .success();
        let help = String::from_utf8_lossy(&result.get_output().stdout);
        for flag in ["--report", "--patch", "--path", "--review-note"] {
            assert!(help.contains(flag), "{cmd}: {flag}");
        }
        cargo_bin_cmd!("upkeep").arg(cmd).assert().code(2);
    }
}

#[test]
fn workspace_selection_is_stable_public_and_bounded() {
    let select = |versions: &[&str]| {
        let mut body = json!({"name":"demo","time":{},"versions":{}});
        for version in versions {
            body["versions"][version] = json!({});
            body["time"][version] = json!(if *version == "1.3.1" {
                "2024-12-31T00:00:00Z"
            } else {
                "2024-12-01T00:00:00Z"
            });
        }
        let out = cargo_bin_cmd!("upkeep")
            .args([
                "inspect",
                "npm",
                "demo",
                "--stdin",
                "--as-of",
                "2025-01-01T00:00:00Z",
                "--workspace-baseline",
                "1.2.3",
                "--workspace-baseline",
                "0.2.3",
            ])
            .write_stdin(body.to_string())
            .assert()
            .success();
        serde_json::from_slice::<Value>(&out.get_output().stdout).unwrap()
    };
    let mut versions = [
        "1.2.4",
        "1.3.0",
        "1.3.1",
        "2.0.0",
        "0.2.4",
        "0.3.0",
        "1.4.0-alpha.1",
        "1.5.0+build",
    ];
    let expected = json!({"1.2.3":["1.3.0","1.2.4"],"0.2.3":["0.2.4"]});
    assert_eq!(select(&versions), expected);
    versions.reverse();
    assert_eq!(select(&versions), expected);
    for (registry, value, count) in [
        ("npm", "1.2.3-beta", 1),
        ("pypi", "1.2.3", 1),
        ("npm", "1.2.3", 33),
    ] {
        let mut cmd = cargo_bin_cmd!("upkeep");
        cmd.args(["inspect", registry, "demo", "--stdin"]);
        for _ in 0..count {
            cmd.args(["--workspace-baseline", value]);
        }
        cmd.assert().code(4);
    }
}
