//! Configuration command behavior.
// Fixture setup and assertions intentionally fail fast.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use std::fs;

#[test]
fn init_generates_valid_configuration_and_protects_existing_contents() {
    let root = tempfile::tempdir().unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("init")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("Next: upkeep check")
    );
    let path = root.path().join("upkeep.yaml");
    let config = fs::read(&path).unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("check")
        .assert()
        .success();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("init")
        .assert()
        .code(3);
    assert_eq!(fs::read(&path).unwrap(), config);
    fs::write(&path, "invalid config").unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["init", "--force"])
        .assert()
        .success();
    assert_eq!(fs::read(path).unwrap(), config);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn check_reports_missing_invalid_and_explicit_configuration() {
    let root = tempfile::tempdir().unwrap();
    let missing = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("check")
        .assert()
        .code(3)
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8(missing).unwrap().contains("upkeep init"));
    for yaml in [
        "version: 2",
        "version: [",
        "version: 1\nmanagers: [cargo]",
        "version: 1\nunknown: true",
    ] {
        fs::write(root.path().join("upkeep.yaml"), yaml).unwrap();
        cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .arg("check")
            .assert()
            .code(3);
    }
    fs::write(
        root.path().join("custom.yaml"),
        "version: 1\nmanagers: [npm]",
    )
    .unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["check", "--config", "custom.yaml"])
        .assert()
        .success();
}

#[test]
fn group_policy_projects_only_validated_rules_for_the_selected_ecosystem() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("upkeep.yaml");
    fs::write(&config, "version: 1\nupdates:\n  defaults:\n    major: skip\n  groups:\n    backend:\n      ecosystem: python\n      packages: [widget, other]\n      manifests: [backend/pyproject.toml]\n    frontend:\n      ecosystem: npm\n      packages: [react]\nfeeds:\n  python:\n    default: private-feed\n").unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["group-policy", "--ecosystem", "python"])
        .assert()
        .success();
    let rules: serde_json::Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    assert_eq!(
        rules,
        serde_json::json!({"backend":{"ecosystem":"python","packages":["widget","other"],"exclude":[],"manifests":["backend/pyproject.toml"]}})
    );
    fs::remove_file(config).unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["group-policy", "--ecosystem", "python"])
        .assert()
        .success()
        .stdout("{}\n");
}

#[test]
fn help_version_and_invalid_arguments_have_expected_status() {
    for flag in ["--help", "--version"] {
        cargo_bin_cmd!("upkeep").arg(flag).assert().success();
    }
    for args in [
        vec![],
        vec!["unknown"],
        vec!["check", "--config"],
        vec!["init", "--config", "custom.yaml"],
    ] {
        cargo_bin_cmd!("upkeep").args(args).assert().code(2);
    }
}

#[cfg(unix)]
#[test]
fn configuration_symlinks_are_neither_read_nor_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "keep").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("upkeep.yaml")).unwrap();
    for args in [vec!["init"], vec!["init", "--force"], vec!["check"]] {
        cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .args(args)
            .assert()
            .code(3);
    }
    assert_eq!(fs::read_to_string(outside.path()).unwrap(), "keep");
}

#[test]
fn init_check_and_scan_form_a_working_local_flow() {
    let root = tempfile::tempdir().unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("init")
        .assert()
        .success();
    let generated = fs::read(root.path().join("upkeep.yaml")).unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("check")
        .assert()
        .success();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("init")
        .assert()
        .code(3);
    assert_eq!(
        fs::read(root.path().join("upkeep.yaml")).unwrap(),
        generated
    );
    fs::write(
        root.path().join("pyproject.toml"),
        "[project]\ndependencies = ['requests>=2']\n",
    )
    .unwrap();
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["scan", "--path", ".", "--format", "json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&result).unwrap();
    assert_eq!(json["dependencies"][0]["name"], "requests");
    assert_eq!(json["dependencies"][0]["manifest"], "pyproject.toml");
    assert_eq!(
        fs::read(root.path().join("upkeep.yaml")).unwrap(),
        generated
    );
}

#[test]
fn scan_uses_target_configuration_and_honors_explicit_override() {
    let root = tempfile::tempdir().unwrap();
    let caller = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        "[project]\ndependencies=['requests']",
    )
    .unwrap();
    fs::write(root.path().join("upkeep.yaml"), "version: 1\nmanagers: []").unwrap();
    fs::write(caller.path().join("custom.yaml"), "version: 1").unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(caller.path())
        .args(["scan", "--format", "json", "--path"])
        .arg(root.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(report["dependencies"], serde_json::json!([]));
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(caller.path())
        .args([
            "scan",
            "--config",
            "custom.yaml",
            "--format",
            "json",
            "--path",
        ])
        .arg(root.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(report["dependencies"][0]["name"], "requests");
    cargo_bin_cmd!("upkeep")
        .current_dir(caller.path())
        .args(["scan", "--config", "missing.yaml"])
        .assert()
        .code(3);
}

#[test]
fn json_is_repeatable_even_with_logging_and_scan_never_writes() {
    let root = tempfile::tempdir().unwrap();
    let manifest = include_str!("../../../tests/fixtures/python/pyproject.toml");
    fs::write(root.path().join("pyproject.toml"), manifest).unwrap();
    let first = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["scan", "--format", "json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let second = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["scan", "--format", "json", "-vv"])
        .assert()
        .success()
        .get_output()
        .clone();
    assert_eq!(first, second.stdout);
    assert!(!second.stderr.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(report["dependencies"].as_array().unwrap().len(), 3);
    assert_eq!(
        fs::read_to_string(root.path().join("pyproject.toml")).unwrap(),
        manifest
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn incomplete_scans_produce_json_diagnostics_and_exit_four() {
    let root = tempfile::tempdir().unwrap();
    for contents in [
        "[project",
        "[project]\ndynamic=['dependencies']",
        "[project]\ndependencies=['bad^2']",
    ] {
        fs::write(root.path().join("pyproject.toml"), contents).unwrap();
        let output = cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .args(["scan", "--format", "json"])
            .assert()
            .code(4)
            .get_output()
            .stdout
            .clone();
        let report: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(report["diagnostics"].as_array().unwrap().len(), 1);
    }
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["scan", "--path", "missing"])
        .assert()
        .code(4);
}

#[test]
fn empty_scan_and_human_output_are_useful_without_configuration() {
    let root = tempfile::tempdir().unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("scan")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("Found 0 dependencies in 0 manifests")
    );
    fs::write(
        root.path().join("pyproject.toml"),
        "[project]\ndependencies=['requests>=2']",
    )
    .unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("scan")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("pyproject.toml"));
    assert!(text.contains("requests>=2"));
}

#[test]
fn mixed_python_typescript_json_is_repeatable_and_manager_selection_is_effective() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        "[project]\ndependencies=['requests>=2']",
    )
    .unwrap();
    let package =
        r#"{"devDependencies":{"typescript":"^5"},"scripts":{"postinstall":"touch EXECUTED"}}"#;
    fs::write(root.path().join("package.json"), package).unwrap();
    let scan = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .args(["scan", "--format", "json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone()
    };
    let first = scan();
    assert_eq!(first, scan());
    let report: serde_json::Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(report["dependencies"].as_array().unwrap().len(), 2);
    assert_eq!(report["dependencies"][0]["ecosystem"], "npm");
    assert_eq!(report["dependencies"][0]["name"], "typescript");
    assert_eq!(report["dependencies"][1]["ecosystem"], "python");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    assert_eq!(
        fs::read_to_string(root.path().join("package.json")).unwrap(),
        package
    );
    for (manager, expected_name) in [("npm", "typescript"), ("python", "requests")] {
        fs::write(
            root.path().join("upkeep.yaml"),
            format!("version: 1\nmanagers: [{manager}]"),
        )
        .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&scan()).unwrap();
        assert_eq!(report["dependencies"].as_array().unwrap().len(), 1);
        assert_eq!(report["dependencies"][0]["name"], expected_name);
    }
}

#[test]
fn unsupported_npm_references_return_json_diagnostics_and_exit_four() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"local":"workspace:*"}}"#,
    )
    .unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["scan", "--format", "json"])
        .assert()
        .code(4)
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(report["diagnostics"][0]["code"], "unsupported");
    assert_eq!(report["diagnostics"][0]["manifest"], "package.json");
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["scan", "--format", "xml"])
        .assert()
        .code(2);
}

#[test]
fn inspect_replays_publication_evidence_and_rejects_package_mismatch() {
    let input = include_bytes!("../../../tests/fixtures/registry/pypi/sampleproject.json");
    let result = cargo_bin_cmd!("upkeep")
        .args([
            "inspect",
            "pypi",
            "sampleproject",
            "--stdin",
            "--as-of",
            "2024-11-07T00:00:00Z",
            "--minimum-days",
            "1",
        ])
        .write_stdin(input.as_slice())
        .assert()
        .success();
    let rows: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(rows[0]["version"], "1.2.0");
    assert_eq!(rows[0]["age"], "eligible");
    assert_eq!(rows[1]["age"], "too_recent");
    cargo_bin_cmd!("upkeep")
        .args(["inspect", "pypi", "other", "--stdin"])
        .write_stdin(input.as_slice())
        .assert()
        .code(4)
        .stdout("");
}

#[test]
fn inspect_accepts_large_public_npm_stdin_metadata() {
    let root = tempfile::tempdir().unwrap();
    let mut body = br#"{"name":"vite","versions":{"5.0.0":{},"5.0.1":{}},"time":{"5.0.0":"2024-01-01T00:00:00Z","5.0.2":"2024-01-02T00:00:00Z"},"readme":""#.to_vec();
    body.resize(40 * 1024 * 1024, b'x');
    body.extend_from_slice(br#""}"#);
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args([
            "inspect",
            "npm",
            "vite",
            "--stdin",
            "--as-of",
            "2024-01-15T00:00:00Z",
            "--minimum-days",
            "7",
        ])
        .write_stdin(body)
        .assert()
        .success();
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["version"], "5.0.0");
    assert_eq!(rows[0]["age"], "eligible");
    assert_eq!(rows[0]["availability"], "available");
    assert_eq!(rows[1]["version"], "5.0.1");
    assert_eq!(rows[1]["age"], "unknown");
}

#[test]
fn inspect_crate_reports_yanks_missing_time_and_sanitized_source() {
    let body = br#"{"crate":{"id":"example-lib"},"versions":[
        {"crate":"example-lib","num":"1.10.0","created_at":"2023-07-15T11:00:00Z","yanked":true,"repository":"https://user:secret@example.org/lib"},
        {"crate":"example-lib","num":"1.9.0","yanked":false,"repository":"https://example.org/lib"}]}"#;
    let result = cargo_bin_cmd!("upkeep")
        .args([
            "inspect",
            "crates-io",
            "Example_Lib",
            "--stdin",
            "--as-of",
            "2024-07-15T11:00:00Z",
            "--minimum-days",
            "3",
        ])
        .write_stdin(body.as_slice())
        .assert()
        .success();
    let rows: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(rows[0]["version"], "1.9.0");
    assert_eq!(rows[0]["source"], "https://example.org/lib");
    assert_eq!(rows[0]["age"], "unknown");
    assert_eq!(rows[1]["availability"], "yanked");
    assert!(rows[1]["source"].is_null());
    cargo_bin_cmd!("upkeep")
        .args(["inspect", "crates-io", "wrong", "--stdin"])
        .write_stdin(body.as_slice())
        .assert()
        .code(4)
        .stdout("");
}

#[test]
fn inspect_distinguishes_fileless_and_yanked_python_releases() {
    let body = br#"{"info":{"name":"example","project_urls":{"Source":"https://example.org/project"}},"releases":{
        "1":[],"2":[{"yanked":true}],"3":[{"yanked":false},{"yanked":true}]}}"#;
    let result = cargo_bin_cmd!("upkeep")
        .args(["inspect", "pypi", "example", "--stdin"])
        .write_stdin(body.as_slice())
        .assert()
        .success();
    let rows: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(rows[0]["availability"], "no_files");
    assert_eq!(rows[1]["availability"], "yanked");
    assert_eq!(rows[2]["availability"], "available");
    assert_eq!(rows[2]["source"], "https://example.org/project");
}

#[test]
fn cli_replays_the_three_registry_http_contracts() {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };
    let cases: &[(&str, &str, &str, &[u8], usize)] = &[
        (
            "npm",
            "is-number",
            "/is-number",
            include_bytes!("../../../tests/fixtures/registry/npm/is-number.json"),
            3,
        ),
        (
            "pypi",
            "SampleProject",
            "/pypi/sampleproject/json",
            include_bytes!("../../../tests/fixtures/registry/pypi/sampleproject.json"),
            2,
        ),
        (
            "crates-io",
            "foo_show",
            "/api/v1/crates/foo_show",
            include_bytes!("../../../tests/fixtures/registry/cargo/foo_show.json"),
            3,
        ),
    ];
    for &(registry, name, path, body, count) in cases {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = server.local_addr().unwrap().port().to_string();
        thread::scope(|scope| {
            scope.spawn(move || {
                let (mut socket, _) = server.accept().unwrap();
                let mut lines = BufReader::new(&socket).lines();
                assert_eq!(
                    lines.next().unwrap().unwrap(),
                    format!("GET {path} HTTP/1.1")
                );
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                socket.write_all(body).unwrap();
            });
            let result = cargo_bin_cmd!("upkeep")
                .args(["inspect", registry, name, "--replay-port", &port])
                .assert()
                .success();
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(&result.get_output().stdout).unwrap();
            assert_eq!(rows.len(), count);
        });
    }
}

#[test]
fn azure_publish_rejects_an_inspection_request_during_argument_parsing() {
    let result = cargo_bin_cmd!("upkeep")
        .args([
            "azure-publish",
            "--inspect",
            "--patch",
            "patch",
            "--report",
            "report",
        ])
        .assert()
        .code(2);
    assert!(String::from_utf8_lossy(&result.get_output().stderr).contains("--inspect"));
}

#[test]
fn public_inspection_preserves_valid_timestamp_spelling_and_hides_invalid_values() {
    let body = r#"{"name":"widget","versions":{"1.0.1":{},"1.0.2":{}},"time":{"1.0.1":"2020-01-01T12:00:00.123400+02:00","1.0.2":"invalid-private-text"}}"#;
    let result = cargo_bin_cmd!("upkeep")
        .args([
            "inspect",
            "npm",
            "widget",
            "--stdin",
            "--as-of",
            "2021-01-01T00:00:00Z",
        ])
        .write_stdin(body)
        .assert()
        .success();
    let rows: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(
        rows[0]["publication_times"][0],
        "2020-01-01T12:00:00.123400+02:00"
    );
    assert_eq!(rows[0]["age"], "eligible");
    assert!(rows[1]["publication_times"][0].is_null());
    assert_eq!(rows[1]["age"], "unknown");
    assert!(!String::from_utf8_lossy(&result.get_output().stdout).contains("invalid-private-text"));
}
