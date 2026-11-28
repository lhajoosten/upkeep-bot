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
            r#"{"name":"@Team/Widget","versions":{"1.0.1":{}},"time":{"1.0.1":"2020-01-01T00:00:00Z"}}"#,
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
fn preparation_rejects_private_feed_before_resolver_use() {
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
            .contains("private feed resolver isolation")
    );
}
