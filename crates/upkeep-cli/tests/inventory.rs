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
    assert_eq!(
        first["project_coverage"],
        json!({"package.json":"completed"})
    );
    assert_eq!(first["declaration_only"], json!([]));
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
    assert_eq!(
        missing["project_coverage"]["package.json"],
        "missing_lockfile"
    );
    assert_eq!(
        missing["declaration_only"],
        missing["discovery"]["dependencies"]
    );
    assert_eq!(missing["lockfiles"], json!([]));
    fs::write(root.path().join("package-lock.json"),r#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"tool":"^1"}},"node_modules/tool":{"version":"1.1.0"}}}"#).unwrap();
    let stale = inventory(root.path(), 4);
    assert_eq!(stale["project_coverage"]["package.json"], "failed");
    assert_eq!(stale["resolved"], json!([]));
    assert_eq!(stale["diagnostics"][0]["manifest"], "package-lock.json");
}

#[test]
fn disabled_manager_and_empty_repository_have_explicit_coverage() {
    let root = tempfile::tempdir().unwrap();
    let empty = inventory(root.path(), 0);
    assert_eq!(empty["project_coverage"], json!({}));
    assert_eq!(empty["complete"], true);
    assert_eq!(empty["summary"]["manifests"], 0);
    fs::write(
        root.path().join("upkeep.yaml"),
        "version: 1\nmanagers: [python]",
    )
    .unwrap();
    fs::write(root.path().join("package.json"), "{}").unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(
        report["project_coverage"],
        json!({"package.json":"excluded"})
    );
    assert_eq!(report["excluded_ecosystems"], json!(["npm"]));
    assert_eq!(report["summary"]["lockfiles"], 0);
}

#[test]
fn uv_lock_matches_root_edges_and_rejects_stale_or_ambiguous_baselines() {
    let root = tempfile::tempdir().unwrap();
    let lock = include_str!("../../../tests/fixtures/inventory/uv/uv.lock");
    let manifest = include_str!("../../../tests/fixtures/inventory/uv/pyproject.toml");
    fs::write(root.path().join("pyproject.toml"), manifest).unwrap();
    fs::write(root.path().join("uv.lock"), lock).unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(report["resolved"][0]["version"], "1.2.3");
    assert_eq!(
        report["resolved"][0]["declarations"][0]["requirement"],
        "widget>=1,<2"
    );
    fs::write(root.path().join("uv.lock"),format!("{lock}\n[[package]]\nname='widget'\nversion='1.3'\nsource={{registry='https://example.invalid/simple'}}\n")).unwrap();
    assert_eq!(inventory(root.path(), 4)["resolved"], json!([]));
    fs::write(root.path().join("uv.lock"), lock.replace("1.2.3", "2.0")).unwrap();
    assert_eq!(inventory(root.path(), 4)["resolved"], json!([]));
}

#[test]
fn mixed_nested_coverage_retains_valid_resolution_and_reports_competing_lockfiles() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("frontend");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("package.json"), "{}").unwrap();
    fs::write(
        nested.join("package-lock.json"),
        r#"{"lockfileVersion":3,"packages":{"":{}}}"#,
    )
    .unwrap();
    fs::write(nested.join("npm-shrinkwrap.json"), "{}").unwrap();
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
    let report = inventory(root.path(), 4);
    assert_eq!(
        report["project_coverage"],
        json!({"frontend/package.json":"unsupported","pyproject.toml":"completed"})
    );
    assert_eq!(report["summary"]["manifests"], 2);
    assert_eq!(report["resolved"][0]["name"], "widget");
    assert_eq!(
        report["diagnostics"][0]["manifest"],
        "frontend/npm-shrinkwrap.json"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_lockfile_is_reported_without_reading_its_target() {
    let root = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    fs::write(root.path().join("package.json"), "{}").unwrap();
    let lock = external.path().join("outside");
    fs::write(&lock, r#"{"lockfileVersion":3,"packages":{"":{}}}"#).unwrap();
    std::os::unix::fs::symlink(&lock, root.path().join("package-lock.json")).unwrap();
    let report = inventory(root.path(), 4);
    assert_eq!(report["project_coverage"]["package.json"], "failed");
    assert_eq!(report["diagnostics"][0]["code"], "filesystem");
    assert_eq!(report["resolved"], json!([]));
}

#[test]
fn uv_partitions_follow_matching_markers_and_verify_requested_extras() {
    let root = tempfile::tempdir().unwrap();
    let manifest = include_str!("../../../tests/fixtures/inventory/uv-partitions/pyproject.toml");
    fs::write(root.path().join("pyproject.toml"), manifest).unwrap();
    fs::write(
        root.path().join("uv.lock"),
        include_bytes!("../../../tests/fixtures/inventory/uv-partitions/uv.lock"),
    )
    .unwrap();
    let report = inventory(root.path(), 0);
    let rows = report["resolved"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0]["declarations"][0]["requirement"],
        "widget<2; python_version < '3.12'"
    );
    assert_eq!(
        rows[1]["declarations"][0]["requirement"],
        "widget[security]>=2; python_version >= '3.12'"
    );
    fs::write(
        root.path().join("pyproject.toml"),
        manifest.replace("[security]", "[unknown]"),
    )
    .unwrap();
    assert_eq!(inventory(root.path(), 4)["resolved"], json!([]));
}

#[test]
fn npm_optional_override_owns_the_resolution() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"widget":"^1"},"optionalDependencies":{"widget":"^2"}}"#,
    )
    .unwrap();
    fs::write(root.path().join("package-lock.json"),r#"{"lockfileVersion":3,"packages":{"":{"optionalDependencies":{"widget":"^2"}},"node_modules/widget":{"version":"2.1.0","optional":true}}}"#).unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(report["summary"]["declarations"], 2);
    assert_eq!(
        report["resolved"][0]["declarations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        report["resolved"][0]["declarations"][0]["group"],
        "optionalDependencies"
    );
}

#[test]
fn uv_optional_group_spelling_and_inactive_environment_are_preserved() {
    let root = tempfile::tempdir().unwrap();
    let manifest = include_str!("fixtures/uv-optional/pyproject.toml");
    fs::write(root.path().join("pyproject.toml"), manifest).unwrap();
    fs::write(
        root.path().join("uv.lock"),
        include_bytes!("fixtures/uv-optional/uv.lock"),
    )
    .unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(report["summary"]["declarations"], 2);
    assert_eq!(
        report["resolved"][0]["declarations"][0]["group"],
        "optional:Test_Tools"
    );
    fs::write(
        root.path().join("pyproject.toml"),
        manifest.replace(
            "missing-when-inactive; python_version < '3.12'",
            "widget; python_version < '3.12'",
        ),
    )
    .unwrap();
    assert_eq!(inventory(root.path(), 4)["resolved"], json!([]));
}

#[test]
fn removing_one_partition_invalidates_locked_metadata() {
    let root = tempfile::tempdir().unwrap();
    let manifest = include_str!("../../../tests/fixtures/inventory/uv-partitions/pyproject.toml");
    fs::write(
        root.path().join("pyproject.toml"),
        manifest.replace(", \"widget[security]>=2; python_version >= '3.12'\"", ""),
    )
    .unwrap();
    fs::write(
        root.path().join("uv.lock"),
        include_bytes!("../../../tests/fixtures/inventory/uv-partitions/uv.lock"),
    )
    .unwrap();
    assert_eq!(inventory(root.path(), 4)["resolved"], json!([]));
}

#[test]
fn optional_peer_can_be_absent_but_git_sources_are_unsupported() {
    let root = tempfile::tempdir().unwrap();
    let owner =
        json!({"peerDependencies":{"peer":"^1"},"peerDependenciesMeta":{"peer":{"optional":true}}});
    fs::write(root.path().join("package.json"), owner.to_string()).unwrap();
    let mut lock = json!({"lockfileVersion":3,"packages":{"":owner}});
    fs::write(root.path().join("package-lock.json"), lock.to_string()).unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(report["resolved"], json!([]));
    assert_eq!(report["summary"]["declarations"], 1);
    lock["packages"]["node_modules/child"] =
        json!({"version":"1.0.0","resolved":"git+https://example.invalid/child.git"});
    fs::write(root.path().join("package-lock.json"), lock.to_string()).unwrap();
    assert_eq!(
        inventory(root.path(), 4)["diagnostics"][0]["code"],
        "unsupported"
    );
}

#[test]
fn old_npm_lock_format_is_reported_as_unsupported() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("package.json"), "{}").unwrap();
    fs::write(
        root.path().join("package-lock.json"),
        r#"{"lockfileVersion":1,"dependencies":{}}"#,
    )
    .unwrap();
    let report = inventory(root.path(), 4);
    assert_eq!(report["project_coverage"]["package.json"], "unsupported");
    assert_eq!(report["diagnostics"][0]["manifest"], "package-lock.json");
}

#[test]
fn many_excluded_manifests_preserve_enabled_coverage_and_stable_path_limit() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("upkeep.yaml"),
        "version: 1\nmanagers: [npm]",
    )
    .unwrap();
    for n in (0..1001).rev() {
        let project = root.path().join(format!("project-{n:04}"));
        fs::create_dir(&project).unwrap();
        fs::write(project.join("pyproject.toml"), "[").unwrap();
    }
    fs::write(root.path().join("package.json"), "{}").unwrap();
    fs::write(
        root.path().join("package-lock.json"),
        r#"{"lockfileVersion":3,"packages":{"":{}}}"#,
    )
    .unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(report["excluded_manifests_omitted"], 1);
    assert_eq!(report["project_coverage"].as_object().unwrap().len(), 1001);
    assert_eq!(report["project_coverage"]["package.json"], "completed");
    assert_eq!(
        report["project_coverage"]["project-0999/pyproject.toml"],
        "excluded"
    );
    assert!(
        report["project_coverage"]
            .get("project-1000/pyproject.toml")
            .is_none()
    );
}

#[test]
fn directory_named_like_disabled_manifest_is_a_traversal_gap_not_a_project() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("upkeep.yaml"),
        "version: 1\nmanagers: [python]",
    )
    .unwrap();
    let mut deep = root.path().to_owned();
    for _ in 0..63 {
        deep.push("d");
        fs::create_dir(&deep).unwrap();
    }
    fs::create_dir(deep.join("package.json")).unwrap();
    let report = inventory(root.path(), 4);
    assert_eq!(report["project_coverage"], json!({}));
    assert_eq!(report["discovery"]["diagnostics"][0]["code"], "limit");
}

#[test]
fn npm_lock_version_is_classified_before_supported_shape() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("package.json"), "{}").unwrap();
    for (body, expected) in [
        (r#"{"lockfileVersion":4,"packages":[]}"#, "unsupported"),
        (r#"{"lockfileVersion":1,"packages":[]}"#, "unsupported"),
        (r#"{"lockfileVersion":3,"packages":[]}"#, "invalid_manifest"),
        (r#"{"lockfileVersion":4,"packages":[}"#, "invalid_manifest"),
    ] {
        fs::write(root.path().join("package-lock.json"), body).unwrap();
        let report = inventory(root.path(), 4);
        assert_eq!(report["diagnostics"][0]["code"], expected, "{body}");
    }
}

#[test]
fn nested_project_coverage_uses_forward_slashes() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("package.json"), "{}").unwrap();
    let report = inventory(root.path(), 4);
    assert_eq!(
        report["project_coverage"]["nested/package.json"],
        "missing_lockfile"
    );
}

#[cfg(unix)]
#[test]
fn project_coverage_preserves_literal_backslashes() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join(r"with\backslash");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("package.json"), "{}").unwrap();
    let report = inventory(root.path(), 4);
    assert_eq!(
        report["project_coverage"][r"with\backslash/package.json"],
        "missing_lockfile"
    );
}

#[test]
fn oversized_manifest_remains_an_attributed_failure() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        vec![b' '; 1024 * 1024 + 1],
    )
    .unwrap();
    let report = inventory(root.path(), 4);
    assert_eq!(report["project_coverage"]["package.json"], "failed");
    assert_eq!(report["discovery"]["diagnostics"][0]["code"], "limit");
}

#[cfg(unix)]
#[test]
fn symlinked_manifest_remains_an_attributed_unsupported_project() {
    let root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("absent", root.path().join("package.json")).unwrap();
    let report = inventory(root.path(), 4);
    assert_eq!(report["project_coverage"]["package.json"], "unsupported");
}

#[test]
fn configured_exclusion_skips_fixture_subtrees_without_hiding_neighboring_projects() {
    let root = tempfile::tempdir().unwrap();
    let fixture = root.path().join("tests/fixtures");
    let neighbor = root.path().join("tests/fixtures-neighbor");
    fs::create_dir_all(&fixture).unwrap();
    fs::create_dir_all(&neighbor).unwrap();
    fs::write(fixture.join("package.json"), "invalid fixture JSON").unwrap();
    fs::write(
        neighbor.join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        neighbor.join("package-lock.json"),
        json!({"lockfileVersion":3,"packages":{"":{"dependencies":{"tool":"1.0.0"}},
            "node_modules/tool":{"version":"1.0.0"}}})
        .to_string(),
    )
    .unwrap();
    assert_eq!(inventory(root.path(), 4)["complete"], false);
    fs::write(
        root.path().join("upkeep.yaml"),
        "version: 1\nexclude_paths: [tests/fixtures]\n",
    )
    .unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(report["exclude_paths"], json!(["tests/fixtures"]));
    assert_eq!(
        report["discovery"]["manifests"],
        json!(["tests/fixtures-neighbor/package.json"])
    );
    assert_eq!(report["resolved"][0]["name"], "tool");
    let scan = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["scan", "--format", "json"])
        .assert()
        .success();
    let scan: Value = serde_json::from_slice(&scan.get_output().stdout).unwrap();
    assert_eq!(scan["exclude_paths"], json!(["tests/fixtures"]));
    assert_eq!(scan["manifests"], report["discovery"]["manifests"]);
    for arguments in [
        vec!["init", "--quiet", "--template="],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "base",
        ],
    ] {
        let git = std::process::Command::new("git")
            .current_dir(root.path())
            .args(arguments)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(git.status.success());
    }
    let catalog = json!({"npm":{"tool":{"name":"tool","versions":{"1.0.1":{}},
        "time":{"1.0.1":"2024-01-01T00:00:00Z"}}}});
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args([
            "monitor",
            "--target",
            "fixture",
            "--stdin",
            "--as-of",
            "2025-01-01T00:00:00Z",
        ])
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let monitor: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(monitor["plan"]["exclude_paths"], json!(["tests/fixtures"]));
    let hashes = monitor["plan"]["input_sha256"].as_object().unwrap();
    assert_eq!(hashes.len(), 2);
    assert!(hashes.contains_key("tests/fixtures-neighbor/package.json"));
    assert!(hashes.contains_key("tests/fixtures-neighbor/package-lock.json"));

    let evidence = tempfile::tempdir().unwrap();
    let plan = evidence.path().join("plan.json");
    fs::write(&plan, monitor["plan"].to_string()).unwrap();
    fs::write(
        root.path().join("upkeep.yaml"),
        "version: 1\nexclude_paths: [tests]\n",
    )
    .unwrap();
    let rejected = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("prepare")
        .arg("--plan")
        .arg(&plan)
        .args([
            "--manifest",
            "tests/fixtures-neighbor/package.json",
            "--group",
            "dependencies",
            "--package",
            "tool",
            "--target",
            "1.0.1",
            "--resolver-image",
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ])
        .arg("--resolver-cache")
        .arg(evidence.path())
        .arg("--output")
        .arg(evidence.path().join("change.patch"))
        .assert()
        .code(5);
    assert!(
        String::from_utf8_lossy(&rejected.get_output().stderr)
            .contains("plan configuration changed")
    );
}

#[test]
fn excluding_an_adjacent_lockfile_never_resolves_or_fingerprints_it() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"tool":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        root.path().join("package-lock.json"),
        "invalid lockfile must not be read",
    )
    .unwrap();
    fs::write(
        root.path().join("upkeep.yaml"),
        "version: 1\nexclude_paths: [package-lock.json]\n",
    )
    .unwrap();
    let result = inventory(root.path(), 4);
    assert_eq!(result["lockfiles"], json!([]));
    assert_eq!(result["resolved"], json!([]));
    assert_eq!(result["diagnostics"][0]["code"], "missing_lockfile");
    assert!(
        result["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("excluded by configuration")
    );
    let monitor = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["monitor", "--target", "fixture", "--stdin"])
        .write_stdin(r#"{"npm":{"tool":{"name":"tool","versions":{"1.0.1":{}}, "time":{}}}}"#)
        .assert()
        .code(4);
    let monitor: Value = serde_json::from_slice(&monitor.get_output().stdout).unwrap();
    assert!(
        monitor["plan"]["input_sha256"]
            .get("package-lock.json")
            .is_none()
    );
    assert_eq!(monitor["status"], "partial");
}

#[test]
fn uv_dependency_group_includes_associate_only_source_declarations() {
    let root = tempfile::tempdir().unwrap();
    let manifest = "[project]\nname='example'\nversion='0.1.0'\nrequires-python='>=3.12'\n[dependency-groups]\nTest_Tools=['idna==3.10']\nall=[{include-group='test-tools'}]\n";
    let lock = "version=1\nrevision=5\nrequires-python='>=3.12'\n[[package]]\nname='example'\nversion='0.1.0'\nsource={virtual='.'}\n[package.dev-dependencies]\nall=[{name='idna'}]\ntest-tools=[{name='idna'}]\n[package.metadata.requires-dev]\nall=[{name='idna',specifier='==3.10'}]\ntest-tools=[{name='idna',specifier='==3.10'}]\n[[package]]\nname='idna'\nversion='3.10'\nsource={registry='https://pypi.org/simple'}\n";
    fs::write(root.path().join("pyproject.toml"), manifest).unwrap();
    fs::write(root.path().join("uv.lock"), lock).unwrap();
    let report = inventory(root.path(), 0);
    assert_eq!(report["summary"]["declarations"], 1);
    assert_eq!(
        report["resolved"][0]["declarations"][0]["group"],
        "dependency-group:Test_Tools"
    );
    assert_eq!(
        report["resolved"][0]["declarations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    for stale in [
        lock.replacen("all=[{name='idna'}]", "all=[]", 1),
        lock.replacen(
            "all=[{name='idna',specifier='==3.10'}]",
            "all=[{name='idna',specifier='==3.9'}]",
            1,
        ),
    ] {
        fs::write(root.path().join("uv.lock"), stale).unwrap();
        assert_eq!(inventory(root.path(), 4)["resolved"], json!([]));
    }
}
