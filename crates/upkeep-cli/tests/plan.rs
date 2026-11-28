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
    assert!(rows.iter().all(|row| row["feed"] == "public"));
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

#[test]
fn plans_lockfile_only_updates_for_verified_python_and_npm_ranges() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        include_bytes!("../../../tests/fixtures/inventory/uv/pyproject.toml"),
    )
    .unwrap();
    fs::write(
        root.path().join("uv.lock"),
        include_bytes!("../../../tests/fixtures/inventory/uv/uv.lock"),
    )
    .unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"js":"^1"}}"#,
    )
    .unwrap();
    fs::write(root.path().join("package-lock.json"),r#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"js":"^1"}},"node_modules/js":{"version":"1.0.0"}}}"#).unwrap();
    let replay = json!({"npm":{"js":{"name":"js","versions":{"1.2.0":{},"2.0.0":{}},"time":{"1.2.0":"2023-01-01T00:00:00Z","2.0.0":"2024-01-01T00:00:00Z"}}},
        "pypi":{"widget":{"info":{"name":"widget"},"releases":{"1.2.4":[{"yanked":false,"upload_time_iso_8601":"2023-01-01T00:00:00Z"}]}}}});
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args([
            "plan",
            "--format",
            "json",
            "--stdin",
            "--as-of",
            "2025-01-01T00:00:00Z",
        ])
        .write_stdin(replay.to_string())
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(report["complete"], true);
    let rows = report["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["footprint"], "lockfile_only");
    }
    assert_eq!(rows[0]["resolution"]["lockfile"], "package-lock.json");
    assert_eq!(rows[0]["baseline"], "1.0.0");
    assert_eq!(rows[0]["target"], "1.2.0");
    assert_eq!(rows[1]["resolution"]["lockfile"], "uv.lock");
    assert_eq!(rows[1]["baseline"], "1.2.3");
    assert_eq!(rows[1]["target"], "1.2.4");
}

#[test]
fn plan_binds_the_checkout_revision_and_actual_input_bytes() {
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(root.path())
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=unused-hooks",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "--quiet"]);
    fs::write(root.path().join("package.json"), "{}").unwrap();
    git(&["add", "package.json"]);
    git(&["commit", "--quiet", "-m", "fixture"]);
    let plan = || {
        let result = cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .args(["plan", "--stdin", "--format", "json"])
            .write_stdin("{}")
            .assert()
            .success();
        serde_json::from_slice::<Value>(&result.get_output().stdout).unwrap()
    };
    let before = plan();
    assert_eq!(before["base_revision"], git(&["rev-parse", "HEAD"]).trim());
    assert_eq!(
        before["input_sha256"]["package.json"],
        "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
    );
    fs::write(root.path().join("package.json"), "{}\n").unwrap();
    let after = plan();
    assert_eq!(before["base_revision"], after["base_revision"]);
    assert_ne!(before["input_sha256"], after["input_sha256"]);
}

#[test]
fn update_groups_select_proposals_after_policy_and_report_overlaps() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("packages/app");
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("package.json"),
        r#"{"dependencies":{"lib-a":"1.0.0","lib-b":"1.0.0"}}"#,
    )
    .unwrap();
    let mut cfg = String::from(
        "version: 1\nupdates:\n  groups:\n    libraries:\n      ecosystem: npm\n      packages: ['lib-*']\n      exclude: ['lib-b']\n      manifests: ['packages/*/package.json']\n",
    );
    let mut packages = serde_json::Map::new();
    for name in ["lib-b", "lib-a"] {
        packages.insert(
            name.into(),
            json!({"name":name,"versions":{"1.0.1":{},"2.0.0":{}},
        "time":{"1.0.1":"2024-01-01T00:00:00Z","2.0.0":"2024-02-01T00:00:00Z"}}),
        );
    }
    let run = |cfg: &str, code: i32| {
        fs::write(root.path().join("upkeep.yaml"), cfg).unwrap();
        let result = cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .args([
                "plan",
                "--stdin",
                "--format",
                "json",
                "--as-of",
                "2025-01-01T00:00:00Z",
            ])
            .write_stdin(json!({"npm":packages}).to_string())
            .assert()
            .code(code);
        serde_json::from_slice::<Value>(&result.get_output().stdout).unwrap()
    };
    let first = run(&cfg, 0);
    assert_eq!(first["entries"][0]["matched_groups"], json!([]));
    assert_eq!(first["entries"][1]["matched_groups"], json!(["libraries"]));
    assert_eq!(first["entries"][3]["matched_groups"], json!([]));
    cfg.push_str("    overlapping:\n      ecosystem: npm\n      packages: ['lib-a']\n");
    let ambiguous = run(&cfg, 4);
    assert_eq!(
        ambiguous["entries"][1]["matched_groups"],
        json!(["libraries", "overlapping"])
    );
    assert_eq!(ambiguous["complete"], false);
}

#[test]
fn absent_optional_peer_has_no_update_even_with_an_exact_requirement() {
    let root = tempfile::tempdir().unwrap();
    let manifest = json!({"peerDependencies":{"peer":"1.0.0"},"peerDependenciesMeta":{"peer":{"optional":true}}});
    fs::write(root.path().join("package.json"), manifest.to_string()).unwrap();
    fs::write(
        root.path().join("package-lock.json"),
        json!({"lockfileVersion":3,"packages":{"":manifest}}).to_string(),
    )
    .unwrap();
    let plan = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["plan", "--format", "json", "--stdin"])
        .write_stdin("{}")
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&plan.get_output().stdout).unwrap();
    assert_eq!(report["entries"][0]["action"], "not_installed");
    assert!(report["entries"][0].get("target").is_none());
}

#[test]
fn broken_lockfile_in_empty_project_marks_preview_incomplete() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("package.json"), "{}").unwrap();
    fs::write(root.path().join("package-lock.json"), "{").unwrap();
    let run = |format| {
        cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .args(["plan", "--stdin", "--format", format])
            .write_stdin("{}")
            .assert()
            .code(4)
    };
    let json = run("json");
    let report: Value = serde_json::from_slice(&json.get_output().stdout).unwrap();
    assert_eq!(report["complete"], false);
    assert_eq!(report["entries"], json!([]));
    let human = run("human");
    assert!(String::from_utf8_lossy(&human.get_output().stdout).contains("invalid npm lockfile"));
}

#[test]
fn plans_carry_only_explicit_safe_release_note_links() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("pyproject.toml"),
        "[project]\ndependencies=['widget==1.0.0']\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0"}}"#,
    )
    .unwrap();
    let catalog = json!({
        "pypi":{"widget":{"info":{"name":"widget","project_urls":{"Changelog":"https://docs.example.org/changes/"}},
            "releases":{"1.0.1":[{"yanked":false,"upload_time_iso_8601":"2024-01-01T00:00:00Z"}]}}},
        "npm":{"tool":{"name":"tool","versions":{"1.0.1":{"changelog":"https://user:secret@example.org/history","repository":"https://example.org/src"}},
            "time":{"1.0.1":"2024-01-01T00:00:00Z"}}}
    });
    let plan = cargo_bin_cmd!("upkeep")
        .current_dir(dir.path())
        .args(["plan", "--stdin", "--format", "json"])
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&plan.get_output().stdout).unwrap();
    assert_eq!(report["entries"][0]["release_notes"], Value::Null);
    assert_eq!(
        report["entries"][1]["release_notes"],
        "https://docs.example.org/changes/"
    );
    assert!(!String::from_utf8_lossy(&plan.get_output().stdout).contains("secret"));
}

#[test]
fn npm_exact_pin_without_lock_keeps_build_metadata_spelling() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0+07"}}"#,
    )
    .unwrap();
    let catalog = json!({"npm":{"tool":{"name":"tool","versions":{"1.0.1+07":{}},"time":{"1.0.1+07":"2024-01-01T00:00:00Z"}}}});
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(dir.path())
        .args(["plan", "--stdin", "--format", "json"])
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let plan: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(plan["entries"][0]["baseline"], "1.0.0+07");
}
