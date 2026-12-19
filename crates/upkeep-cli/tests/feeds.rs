//! CLI feed routing with local metadata services.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
};

fn run_fixture(ecosystem: &str, status: &str) {
    let repo = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (name, registry, expected, manifest, body) = if ecosystem == "npm" {
        (
            "@Team/Widget",
            "npm",
            "/feed/@Team%2FWidget",
            (
                "package.json",
                r#"{"dependencies":{"@Team/Widget":"1.0.0"}}"#,
            ),
            r#"{"name":"@Team/Widget","versions":{"1.0.1":{"changelog":"https://example.test/changes"}},"time":{"1.0.1":"2020-01-01T00:00:00Z"}}"#,
        )
    } else {
        (
            "widget",
            "python",
            "/feed/pypi/widget/json",
            (
                "pyproject.toml",
                "[project]\ndependencies = ['widget==1.0.0']\n",
            ),
            r#"{"info":{"name":"widget"},"releases":{"1.0.1":[{"yanked":false,"upload_time_iso_8601":"2020-01-01T00:00:00Z"}]}}"#,
        )
    };
    fs::write(repo.path().join(manifest.0), manifest.1).unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        if registry == "npm" {
            "version: 1\nfeeds:\n  npm:\n    packages:\n      '@Team/*': internal\n".to_owned()
        } else {
            format!("version: 1\nfeeds:\n  {registry}:\n    default: internal\n")
        },
    )
    .unwrap();
    let policy = operator.path().join("feeds.json");
    fs::write(&policy, json!({"feeds":{"internal":{"ecosystem":registry,"endpoint":format!("http://127.0.0.1:{port}/feed"),"authorization_env":"FIXTURE_FEED_TOKEN"}}}).to_string()).unwrap();
    let success = status == "200 OK";
    let status = status.to_owned();
    let expected = expected.to_owned();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let lines: Vec<String> = BufReader::new(&stream)
            .lines()
            .map(Result::unwrap)
            .take_while(|s| !s.is_empty())
            .collect();
        assert_eq!(lines[0], format!("GET {expected} HTTP/1.1"));
        assert!(
            lines
                .iter()
                .any(|s| s.eq_ignore_ascii_case("authorization: Bearer fixture-secret"))
        );
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .env("FIXTURE_FEED_TOKEN", "Bearer fixture-secret")
        .args(["plan", "--format", "json", "--feed-policy"])
        .arg(&policy)
        .assert();
    handle.join().unwrap();
    let output = result.get_output();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["entries"][0]["feed"], "internal");
    assert_eq!(report["entries"][0]["declaration"]["name"], name);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("fixture-secret"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("fixture-secret"));
    if success {
        assert_eq!(report["entries"][0]["target"], "1.0.1");
    } else {
        assert_eq!(report["entries"][0]["action"], "incomplete");
        assert_eq!(output.status.code(), Some(4));
    }
}
#[test]
fn private_feeds_are_scoped_and_fail_closed() {
    run_fixture("npm", "200 OK");
    run_fixture("python", "200 OK");
    run_fixture("npm", "401 Unauthorized");
}
#[test]
fn ambiguous_and_unknown_routes_fail_without_lookup() {
    let repo = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("package.json"),
        r#"{"dependencies":{"@Team/Widget":"1.0.0"}}"#,
    )
    .unwrap();
    for config in [
        "version: 1\nfeeds:\n  npm:\n    default: missing\n",
        "version: 1\nfeeds:\n  npm:\n    packages:\n      '@Team/*': internal\n      '@Team/Widget': internal\n",
    ] {
        fs::write(repo.path().join("upkeep.yaml"), config).unwrap();
        let result = cargo_bin_cmd!("upkeep")
            .current_dir(repo.path())
            .args(["plan", "--format", "json"])
            .assert()
            .code(4);
        let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        assert_eq!(report["entries"][0]["action"], "incomplete");
    }
}

#[test]
fn preparation_rejects_private_feed_plan_from_untrusted_catalog() {
    let repo = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("package.json"),
        r#"{"name":"demo","dependencies":{"widget":"1.0.0"},"devDependencies":{"secret":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(repo.path().join("package-lock.json"), json!({"lockfileVersion":3,"packages":{"":{"name":"demo","dependencies":{"widget":"1.0.0"},"devDependencies":{"secret":"1.0.0"}},"node_modules/widget":{"version":"1.0.0"},"node_modules/secret":{"version":"1.0.0"}}}).to_string()).unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  npm:\n    packages:\n      secret: internal\n",
    )
    .unwrap();
    for args in [
        &["init", "--quiet"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "seed",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(repo.path())
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let catalog = json!({"npm":{"widget":{"name":"widget","versions":{"1.0.1":{}},"time":{"1.0.1":"2020-01-01T00:00:00Z"}}}});
    let plan = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args([
            "plan",
            "--stdin",
            "--format",
            "json",
            "--group",
            "dependencies",
        ])
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let saved = operator.path().join("plan.json");
    fs::write(&saved, &plan.get_output().stdout).unwrap();
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args([
            "prepare",
            "--manifest",
            "package.json",
            "--group",
            "dependencies",
            "--package",
            "widget",
            "--target",
            "1.0.1",
            "--resolver-image",
            "unused",
            "--resolver-cache",
        ])
        .arg(operator.path())
        .arg("--plan")
        .arg(saved)
        .arg("--output")
        .arg(operator.path().join("change.patch"))
        .assert()
        .code(5);
    assert!(
        String::from_utf8_lossy(&result.get_output().stderr)
            .contains("plan lacks trusted npm feed evidence")
    );
}

#[test]
fn private_npm_stdin_retains_the_default_metadata_bound() {
    let repo = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  npm:\n    default: private\n",
    )
    .unwrap();
    let mut body = br#"{"name":"widget","versions":{"1.0.0":{}},"time":{}}"#.to_vec();
    body.resize(upkeep_registry::MAX_METADATA_BYTES + 1, b' ');
    cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args(["inspect", "npm", "widget", "--stdin"])
        .write_stdin(body)
        .assert()
        .code(4)
        .stdout("");
}

#[test]
fn private_metadata_does_not_reflect_credentials_in_inspection_or_plan() {
    let repo = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("package.json"),
        r#"{"dependencies":{"widget":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  npm:\n    default: private\n",
    )
    .unwrap();
    let body = json!({"name":"widget","versions":{"1.0.1":{"repository":"https://example.test/fixture-secret","changelog":"https://example.test/fixture-secret"}},"time":{"1.0.1":"fixture-secret"}});
    let inspected = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args(["inspect", "npm", "widget", "--stdin"])
        .write_stdin(body.to_string())
        .assert()
        .success();
    let rows: Value = serde_json::from_slice(&inspected.get_output().stdout).unwrap();
    assert_eq!(rows[0]["publication_times"][0], Value::Null);
    assert_eq!(rows[0]["age"], "unknown");
    assert!(rows[0]["source"].is_null());
    assert!(!String::from_utf8_lossy(&inspected.get_output().stdout).contains("fixture-secret"));
    let mut eligible = body.clone();
    eligible["time"]["1.0.1"] = json!("2020-01-01T00:00:00Z");
    let plan = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args(["plan", "--stdin", "--format", "json"])
        .write_stdin(json!({"private:npm":{"widget":eligible}}).to_string())
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&plan.get_output().stdout).unwrap();
    assert!(report["entries"][0]["release_notes"].is_null());
    assert!(!String::from_utf8_lossy(&plan.get_output().stdout).contains("fixture-secret"));
}

#[test]
fn duplicate_credential_references_are_rejected_before_requests() {
    let repo = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("package.json"),
        r#"{"dependencies":{"widget":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  npm:\n    default: first\n",
    )
    .unwrap();
    let policy = operator.path().join("feeds.json");
    fs::write(&policy, json!({"feeds":{"first":{"ecosystem":"npm","endpoint":"https://one.example","authorization_env":"FIXTURE_TOKEN"},"second":{"ecosystem":"npm","endpoint":"https://two.example","authorization_env":"FIXTURE_TOKEN"}}}).to_string()).unwrap();
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args(["plan", "--feed-policy"])
        .arg(policy)
        .assert()
        .code(4);
    assert!(
        String::from_utf8_lossy(&result.get_output().stderr)
            .contains("reuses a credential reference")
    );
}

#[cfg(unix)]
#[test]
fn runner_policy_rejects_checkout_symlinks_and_nonregular_files() {
    let repo = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let policy = operator.path().join("feeds.json");
    fs::write(&policy, r#"{"feeds":{}}"#).unwrap();
    let link = repo.path().join("policy-link");
    std::os::unix::fs::symlink(&policy, &link).unwrap();
    let fifo = operator.path().join("pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    for path in [&link, &fifo, &operator.path().to_path_buf()] {
        let result = cargo_bin_cmd!("upkeep")
            .current_dir(repo.path())
            .args(["inspect", "npm", "widget", "--stdin", "--feed-policy"])
            .arg(path)
            .write_stdin("{}")
            .assert()
            .code(4);
        assert!(
            String::from_utf8_lossy(&result.get_output().stderr).contains("runner feed policy")
        );
    }
}

#[test]
fn cargo_inspection_ignores_unrelated_invalid_repository_configuration() {
    let repo = tempfile::tempdir().unwrap();
    fs::write(repo.path().join("upkeep.yaml"), "not: [valid").unwrap();
    let body = r#"{"crate":{"id":"widget"},"versions":[{"crate":"widget","num":"1.0.0","created_at":"2020-01-01T00:00:00Z","yanked":false}]}"#;
    cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args(["inspect", "crates-io", "widget", "--stdin"])
        .write_stdin(body)
        .assert()
        .success();
}

#[test]
fn private_python_inspection_suppresses_links_and_invalid_timestamps() {
    let repo = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  python:\n    default: private\n",
    )
    .unwrap();
    let body = json!({"info":{"name":"widget","project_urls":{"Source":"https://example.test/fixture-secret"}},"releases":{"1.0.1":[{"yanked":false,"upload_time_iso_8601":"fixture-secret"}]}});
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args(["inspect", "pypi", "widget", "--stdin"])
        .write_stdin(body.to_string())
        .assert()
        .success();
    let rows: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert!(rows[0]["publication_times"][0].is_null());
    assert!(rows[0]["source"].is_null());
    assert_eq!(rows[0]["age"], "unknown");
    assert!(!String::from_utf8_lossy(&result.get_output().stdout).contains("fixture-secret"));
}

#[test]
fn authenticated_responses_reject_credential_material_before_metadata_is_used() {
    let cases = [
        (
            "npm",
            "inspect",
            r#"{"name":"widget","versions":{"1.0.1+leak123":{}},"time":{}}"#,
        ),
        (
            "npm",
            "json",
            r#"{"name":"widget","versions":{"1.0.1+le\u0061k123":{}},"time":{}}"#,
        ),
        (
            "npm",
            "human",
            r#"{"name":"widget-leak123","versions":{"1.0.1":{}},"time":{}}"#,
        ),
        (
            "npm",
            "json",
            r#"{"name":"widget","versions":{"1.0.1":{}},"time":{},"extra":"Bearer leak123"}"#,
        ),
        (
            "python",
            "inspect",
            r#"{"info":{"name":"widget"},"releases":{"1.0.1+leak123":[{"yanked":false}]}}"#,
        ),
        (
            "python",
            "human",
            r#"{"info":{"name":"widget"},"releases":{"1.0.1+le\u0061k123":[{"yanked":false}]}}"#,
        ),
    ];
    for (ecosystem, mode, body) in cases {
        let repo = tempfile::tempdir().unwrap();
        let operator = tempfile::tempdir().unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let policy = operator.path().join("feeds.json");
        fs::write(&policy, json!({"feeds":{"private":{"ecosystem":ecosystem,"endpoint":format!("http://{address}"),"authorization_env":"FIXTURE_REFLECTION_TOKEN"}}}).to_string()).unwrap();
        fs::write(
            repo.path().join("upkeep.yaml"),
            format!("version: 1\nfeeds:\n  {ecosystem}:\n    default: private\n"),
        )
        .unwrap();
        if ecosystem == "npm" {
            fs::write(
                repo.path().join("package.json"),
                r#"{"dependencies":{"widget":"1.0.0"}}"#,
            )
            .unwrap();
        } else {
            fs::write(
                repo.path().join("pyproject.toml"),
                "[project]\ndependencies = ['widget==1.0.0']\n",
            )
            .unwrap();
        }
        let body = body.to_owned();
        let server_thread = thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let lines: Vec<String> = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|s| !s.is_empty())
                .collect();
            assert!(
                lines
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("authorization: Bearer leak123"))
            );
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let mut command = cargo_bin_cmd!("upkeep");
        command
            .current_dir(repo.path())
            .env("FIXTURE_REFLECTION_TOKEN", "Bearer leak123");
        if mode == "inspect" {
            command.args([
                "inspect",
                if ecosystem == "npm" { "npm" } else { "pypi" },
                "widget",
            ]);
        } else {
            command.args(["plan", "--format", mode]);
        }
        let result = command.arg("--feed-policy").arg(policy).assert().code(4);
        server_thread.join().unwrap();
        let stdout = String::from_utf8_lossy(&result.get_output().stdout);
        let stderr = String::from_utf8_lossy(&result.get_output().stderr);
        assert!(!stdout.contains("leak123") && !stderr.contains("leak123"));
        assert!(
            stdout.contains("registry metadata contains credential material")
                || stderr.contains("registry metadata contains credential material")
        );
        assert!(!stdout.contains("1.0.1+"));
    }
}

#[cfg(unix)]
#[test]
fn policy_symlink_parent_traversal_is_rejected_before_lookup() {
    let repo = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("package.json"),
        r#"{"dependencies":{"widget":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  npm:\n    default: private\n",
    )
    .unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let policy = operator.path().join("policy.json");
    fs::write(&policy, json!({"feeds":{"private":{"ecosystem":"npm","endpoint":format!("http://{}",server.local_addr().unwrap())}}}).to_string()).unwrap();
    let nested = operator.path().join("nested");
    fs::create_dir(&nested).unwrap();
    let link = operator.path().join("link");
    std::os::unix::fs::symlink(nested, &link).unwrap();
    let traversal = link.join("..").join("policy.json");
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args(["plan", "--feed-policy"])
        .arg(traversal)
        .assert()
        .code(4);
    assert!(String::from_utf8_lossy(&result.get_output().stderr).contains("parent traversal"));
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn simple_python_feed_fetch_inspect_and_catalog_replay() {
    let repo = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("pyproject.toml"),
        "[project]\nname='demo'\nversion='1.0'\ndependencies=['my-pkg==1.0']\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  python:\n    default: internal\n",
    )
    .unwrap();
    let body = r#"{"meta":{"api-version":"1.0"},"name":"my-pkg","files":[{"filename":"my_pkg-1.1-py3-none-any.whl","url":"https://example.invalid/file","hashes":{},"upload-time":"2020-01-01T00:00:00Z"}]}"#;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let policy = operator.path().join("feeds.json");
    fs::write(&policy, json!({"feeds":{"internal":{"ecosystem":"python","protocol":"simple-json","endpoint":format!("http://127.0.0.1:{port}/simple"),"authorization_env":"FIXTURE_TOKEN"}}}).to_string()).unwrap();
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let lines: Vec<_> = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|s| !s.is_empty())
                .collect();
            assert_eq!(lines[0], "GET /simple/my-pkg/ HTTP/1.1");
            assert!(
                lines
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("accept: application/vnd.pypi.simple.v1+json"))
            );
            assert!(
                lines
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("authorization: Bearer secret"))
            );
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.pypi.simple.v1+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let inspect = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .env("FIXTURE_TOKEN", "Bearer secret")
        .args(["inspect", "pypi", "My_Pkg", "--feed-policy"])
        .arg(&policy)
        .assert()
        .success();
    let rows: Value = serde_json::from_slice(&inspect.get_output().stdout).unwrap();
    assert_eq!(rows[0]["version"], "1.1");
    let plan = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .env("FIXTURE_TOKEN", "Bearer secret")
        .args(["plan", "--format", "json", "--feed-policy"])
        .arg(&policy)
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&plan.get_output().stdout).unwrap();
    assert_eq!(report["entries"][0]["target"], "1.1");
    let evidence = &report["entries"][0]["python_evidence"];
    for field in ["route_sha256", "metadata_sha256"] {
        assert_eq!(evidence[field].as_str().unwrap().len(), 64);
    }
    assert!(!report.to_string().contains("127.0.0.1"));
    handle.join().unwrap();
    let replay = json!({"internal:pypi":{"my-pkg":serde_json::from_str::<Value>(body).unwrap()}})
        .to_string();
    let replayed = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args(["plan", "--format", "json", "--stdin", "--feed-policy"])
        .arg(&policy)
        .write_stdin(replay)
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&replayed.get_output().stdout).unwrap();
    assert_eq!(report["entries"][0]["target"], "1.1");
    assert!(report["entries"][0].get("python_evidence").is_none());
}

#[test]
fn actual_simple_recording_replays_through_inspect_and_monitor() {
    // Anonymous PyPI sampleproject Simple JSON response captured 2026-11-28.
    let repo = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("pyproject.toml"),
        "[project]\nname='demo'\nversion='1.0'\ndependencies=['sampleproject==1.2.0']\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  python:\n    default: internal\n",
    )
    .unwrap();
    let policy = operator.path().join("feeds.json");
    fs::write(&policy, r#"{"feeds":{"internal":{"ecosystem":"python","protocol":"simple-json","endpoint":"https://example.invalid/simple"}}}"#).unwrap();
    let body = include_str!("../../../tests/fixtures/registry/pypi/sampleproject-simple.json");
    let inspected = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args([
            "inspect",
            "pypi",
            "sampleproject",
            "--stdin",
            "--feed-policy",
        ])
        .arg(&policy)
        .write_stdin(body)
        .assert()
        .success();
    let rows: Value = serde_json::from_slice(&inspected.get_output().stdout).unwrap();
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .any(|r| r["version"] == "4.0.0")
    );
    let catalog =
        json!({"internal:pypi":{"sampleproject":serde_json::from_str::<Value>(body).unwrap()}})
            .to_string();
    let monitored = cargo_bin_cmd!("upkeep")
        .current_dir(repo.path())
        .args([
            "monitor",
            "--target",
            "test",
            "--stdin",
            "--as-of",
            "2025-01-01T00:00:00Z",
            "--feed-policy",
        ])
        .arg(&policy)
        .write_stdin(catalog)
        .assert()
        .code(4);
    let report: Value = serde_json::from_slice(&monitored.get_output().stdout).unwrap();
    assert_eq!(report["registry_packages"], 1);
    assert_eq!(report["plan"]["entries"][0]["target"], "4.0.0");
    assert_eq!(report["status"], "partial"); // No lockfile in this fixture.
}

#[test]
fn simple_python_plan_requires_a_complete_utc_upload_timestamp() {
    let repo = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("pyproject.toml"),
        "[project]\nname='demo'\nversion='1.0'\ndependencies=['my-pkg==1.0']\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("upkeep.yaml"),
        "version: 1\nfeeds:\n  python:\n    default: internal\n",
    )
    .unwrap();
    let policy = operator.path().join("feeds.json");
    fs::write(&policy, r#"{"feeds":{"internal":{"ecosystem":"python","protocol":"simple-json","endpoint":"https://example.invalid/simple"}}}"#).unwrap();
    for (timestamp, code) in [
        ("2025-01-21T00:00:00.123456Z", 0),
        ("2025-01-22T00:00:00Z", 0),
        ("2025-01-22T00Z", 4),
        ("2025-01-22T00:00Z", 4),
        ("2025-01-22T01:00:00+01:00", 4),
        ("2025-01-21T00:00:00.123456789Z", 4),
        ("2025-01-22 00:00:00Z", 4),
        ("2025-01-22T00:00:00Z[UTC]", 4),
        ("2025-01-22t00:00:00z", 4),
        ("2025-01-00T00:00:00Z", 4),
    ] {
        let catalog = json!({"internal:pypi":{"my-pkg":{
            "meta":{"api-version":"1.1"},"name":"my-pkg","versions":["1.1"],
            "files":[{"filename":"my_pkg-1.1.tar.gz","url":"/pkg","hashes":{},
                "size":1,"upload-time":timestamp}]
        }}});
        let planned = cargo_bin_cmd!("upkeep")
            .current_dir(repo.path())
            .args([
                "plan",
                "--format",
                "json",
                "--stdin",
                "--as-of",
                "2025-02-01T00:00:00Z",
                "--minimum-days",
                "10",
                "--feed-policy",
            ])
            .arg(&policy)
            .write_stdin(catalog.to_string())
            .assert()
            .code(code);
        let report: Value = serde_json::from_slice(&planned.get_output().stdout).unwrap();
        assert_eq!(report["complete"], code == 0, "{timestamp}");
        if code == 0 {
            assert_eq!(report["entries"][0]["target"], "1.1", "{timestamp}");
        } else {
            assert!(
                report["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| { entry["action"] == "incomplete" }),
                "{timestamp}"
            );
            assert!(
                report["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|entry| { entry["action"] != "update_candidate" }),
                "{timestamp}"
            );
        }
    }
}
