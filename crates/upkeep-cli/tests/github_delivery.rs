//! GitHub inspection exercises verified evidence and the CLI HTTP boundary.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::Command,
    thread,
};

fn digest(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[test]
fn preview_and_inspection_check_exact_repository_refs_and_pr_author() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    git(&["init", "-q", "--template="]);
    let before_manifest = "{\"dependencies\":{\"widget\":\"1.0.0\"}}\n";
    let after_manifest = "{\"dependencies\":{\"widget\":\"1.0.1\"}}\n";
    let before_lock = "{\"lockfileVersion\":3,\"version\":\"1.0.0\"}\n";
    let after_lock = "{\"lockfileVersion\":3,\"version\":\"1.0.1\"}\n";
    fs::write(root.join("package.json"), before_manifest).unwrap();
    fs::write(root.join("package-lock.json"), before_lock).unwrap();
    git(&["add", "package.json", "package-lock.json"]);
    git(&["commit", "-qm", "base"]);
    let base = String::from_utf8(git(&["rev-parse", "HEAD"]))
        .unwrap()
        .trim()
        .to_owned();
    fs::write(root.join("package.json"), after_manifest).unwrap();
    fs::write(root.join("package-lock.json"), after_lock).unwrap();
    fs::create_dir(root.join("a")).unwrap();
    fs::create_dir(root.join("b")).unwrap();
    for (name, before, after) in [
        ("package.json", before_manifest, after_manifest),
        ("package-lock.json", before_lock, after_lock),
    ] {
        fs::write(root.join("a").join(name), before).unwrap();
        fs::write(root.join("b").join(name), after).unwrap();
    }
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "diff",
            "--no-index",
            "--no-color",
            "--no-prefix",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--",
            "a",
            "b",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let patch = output.stdout;
    fs::write(root.join("patch"), &patch).unwrap();
    let mut report = json!({"schema_version":1,"base_revision":base,"patch_sha256":digest(&patch),"resolver_image":"fixture","update_group":null,
      "files":{"package.json":{"before":digest(before_manifest.as_bytes()),"after":digest(after_manifest.as_bytes()),"content":after_manifest},
               "package-lock.json":{"before":digest(before_lock.as_bytes()),"after":digest(after_lock.as_bytes()),"content":after_lock}},
      "updates":[{"declaration":{"ecosystem":"npm","manifest":"package.json","name":"widget","group":"dependencies","requirement":"1.0.0","constraint":"1.0.0"},"baseline":"1.0.0","target":"1.0.1","category":"patch","release_notes":null,"lockfile":"package-lock.json","lockfile_only":false}]});
    fs::write(root.join("report"), report.to_string()).unwrap();
    fs::write(root.join("target"), json!({"owner":"Example","repository":"Repo","repository_id":7,"bot_id":11,"branch":"main"}).to_string()).unwrap();
    let run = |extra: &[&str]| {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .env("UPKEEP_GITHUB_TOKEN", "fixture-token-secret")
            .args([
                "github-preview",
                "--report",
                "report",
                "--patch",
                "patch",
                "--target",
                "target",
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    let preview = run(&[]);
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let value: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let source = value["pull_request"]["head"].as_str().unwrap().to_owned();
    assert_eq!(value["pull_request"]["draft"], true);
    assert_eq!(value["observation"], Value::Null);
    for case in ["valid", "foreign", "base_moved", "source_moved"] {
        let author = if case == "foreign" { 12 } else { 11 };
        let source = source.clone();
        let base = base.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let thread = thread::spawn(move || {
            for (i, stream) in listener
                .incoming()
                .take(match case {
                    "foreign" => 4,
                    "base_moved" => 5,
                    _ => 6,
                })
                .enumerate()
            {
                let mut stream = stream.unwrap();
                let mut request = [0; 8192];
                let n = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..n]);
                let line = request.lines().next().unwrap();
                let expected_path = match i {
                    0 => "/repos/example/repo".to_owned(),
                    1 | 4 => "/repos/example/repo/git/ref/heads/main".to_owned(),
                    2 | 5 => format!("/repos/example/repo/git/ref/heads/{source}"),
                    _ => format!(
                        "/repos/example/repo/pulls?state=open&head=example%3A{}&base=main&per_page=100",
                        source.replace('/', "%2F")
                    ),
                };
                assert_eq!(line, format!("GET {expected_path} HTTP/1.1"));
                assert!(!request.to_ascii_lowercase().contains("authorization:"));
                let body = match i {
                0 => json!({"id":7,"full_name":"Example/Repo"}),
                1 => json!({"ref":"refs/heads/main","object":{"sha":base}}),
                2 => json!({"ref":format!("refs/heads/{source}"),"object":{"sha":"b".repeat(40)}}),
                3 => json!([{"number":42,"echo":"fixture-token-secret","state":"open","user":{"id":author},"head":{"ref":source,"sha":"b".repeat(40),"repo":{"id":7,"full_name":"Example/Repo"}},"base":{"ref":"main","sha":base,"repo":{"id":7,"full_name":"Example/Repo"}}}]),
                4 => json!({"ref":"refs/heads/main","object":{"sha": if case == "base_moved" { "c".repeat(40) } else { base.clone() }}}),
                _ => json!({"ref":format!("refs/heads/{source}"),"object":{"sha": if case == "source_moved" { "c".repeat(40) } else { "b".repeat(40) }}}),
            }.to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        let observed = run(&["--inspect", "--replay-port", &port]);
        thread.join().unwrap();
        if case != "valid" {
            assert_eq!(observed.status.code(), Some(5));
            assert!(observed.stdout.is_empty());
            assert!(!String::from_utf8_lossy(&observed.stderr).contains("fixture-token-secret"));
            let diagnostic = String::from_utf8_lossy(&observed.stderr);
            assert!(diagnostic.contains(if case == "foreign" {
                "foreign GitHub"
            } else {
                "moved during inspection"
            }));
            continue;
        }
        assert!(
            observed.status.success(),
            "{}",
            String::from_utf8_lossy(&observed.stderr)
        );
        let value: Value = serde_json::from_slice(&observed.stdout).unwrap();
        assert_eq!(value["observation"]["active_pull_request"], 42);
        assert_eq!(value["observation"]["source_ownership"], "unverified");
    }
    // Index mode changes reproduce chmod without depending on the host filesystem's executable bits.
    git(&["add", "package.json", "package-lock.json"]);
    git(&["update-index", "--chmod=+x", "package.json"]);
    let mode_patch = git(&["diff", "--cached", "--binary", "HEAD"]);
    assert!(String::from_utf8_lossy(&mode_patch).contains("new mode 100755"));
    fs::write(root.join("patch"), &mode_patch).unwrap();
    report["patch_sha256"] = json!(digest(&mode_patch));
    fs::write(root.join("report"), report.to_string()).unwrap();
    let mode_change = run(&["--inspect", "--replay-port", "1"]);
    assert_eq!(mode_change.status.code(), Some(5));
    assert!(mode_change.stdout.is_empty());
    assert!(String::from_utf8_lossy(&mode_change.stderr).contains("mode changes"));
    fs::write(root.join("patch"), &patch).unwrap();
    report["patch_sha256"] = json!(digest(&patch));

    // Inconsistent embedded content must fail before any remote request.
    report["files"]["package.json"]["content"] = json!("different");
    report["files"]["package.json"]["after"] = json!(digest(b"different"));
    fs::write(root.join("report"), report.to_string()).unwrap();
    let mismatch = run(&["--inspect", "--replay-port", "1"]);
    assert_eq!(mismatch.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("patch result differs"));
    assert!(mismatch.stdout.is_empty());
    report["files"]["package.json"]["before"] = json!("1".repeat(64));
    fs::write(root.join("report"), report.to_string()).unwrap();
    let wrong_base = run(&["--inspect", "--replay-port", "1"]);
    assert_eq!(wrong_base.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&wrong_base.stderr).contains("prepared bytes differ"));
    fs::write(root.join("patch"), b"tampered").unwrap();
    assert_eq!(run(&[]).status.code(), Some(5));
}
