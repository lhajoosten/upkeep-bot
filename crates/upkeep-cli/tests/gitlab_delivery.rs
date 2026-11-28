//! GitLab inspection exercises verified evidence and the CLI HTTP boundary.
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
fn preview_and_inspection_verify_candidate_and_remote_identity() {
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
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("nested/sibling.txt"), "unchanged sibling\n").unwrap();
    fs::write(root.join("nested/package.json"), before_manifest).unwrap();
    fs::write(root.join("nested/package-lock.json"), before_lock).unwrap();
    git(&[
        "add",
        "nested/package.json",
        "nested/package-lock.json",
        "nested/sibling.txt",
    ]);
    git(&["commit", "-qm", "base"]);
    let base = String::from_utf8(git(&["rev-parse", "HEAD"]))
        .unwrap()
        .trim()
        .to_owned();
    fs::write(root.join("nested/package.json"), after_manifest).unwrap();
    fs::write(root.join("nested/package-lock.json"), after_lock).unwrap();
    fs::create_dir(root.join("a")).unwrap();
    fs::create_dir(root.join("b")).unwrap();
    fs::create_dir(root.join("a/nested")).unwrap();
    fs::create_dir(root.join("b/nested")).unwrap();
    for (name, before, after) in [
        ("nested/package.json", before_manifest, after_manifest),
        ("nested/package-lock.json", before_lock, after_lock),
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
    let report = json!({"schema_version":1,"base_revision":base,"patch_sha256":digest(&patch),"resolver_image":"fixture","update_group":null,
      "files":{"nested/package.json":{"before":digest(before_manifest.as_bytes()),"after":digest(after_manifest.as_bytes()),"content":after_manifest},
               "nested/package-lock.json":{"before":digest(before_lock.as_bytes()),"after":digest(after_lock.as_bytes()),"content":after_lock}},
      "updates":[{"declaration":{"ecosystem":"npm","manifest":"nested/package.json","name":"widget","group":"dependencies","requirement":"1.0.0","constraint":"1.0.0"},"baseline":"1.0.0","target":"1.0.1","category":"patch","release_notes":null,"lockfile":"nested/package-lock.json","lockfile_only":false}]});
    fs::write(root.join("report"), report.to_string()).unwrap();
    fs::write(
        root.join("target"),
        json!({"project_id":7,"project_path":"group/sub/project","bot_id":11,"branch":"feature/main"})
            .to_string(),
    )
    .unwrap();
    let run = |extra: &[&str]| {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .env("UPKEEP_GITLAB_TOKEN", "secret")
            .args([
                "gitlab-preview",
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
    let source = value["merge_request"]["source_branch"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(value["files"].as_array().unwrap().len(), 2);
    assert!(
        value["merge_request"]["title"]
            .as_str()
            .unwrap()
            .starts_with("Draft: ")
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let server_source = source.clone();
    let server_base = base.clone();
    let server = thread::spawn(move || {
        // The second run returns a forked merge request and fails closed.
        for index in 0..11 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 8192];
            let n = stream.read(&mut request).unwrap();
            let text = String::from_utf8_lossy(&request[..n]);
            assert!(!text.to_ascii_lowercase().contains("private-token:"));
            let line = text.lines().next().unwrap();
            assert!(line.starts_with("GET "));
            let mr = json!({"iid":42,"state":"opened","author":{"id":11},"source_project_id":if index >= 10 { 8 } else { 7 },"target_project_id":7,"source_branch":server_source,"target_branch":"feature/main","sha":"d".repeat(40)});
            let response = if line.starts_with("GET /api/v4/projects/7 HTTP/") {
                json!({"id":7,"path_with_namespace":"group/sub/project"})
            } else if line.contains("/repository/branches/feature%2Fmain ") {
                json!({"name":"feature/main","commit":{"id":server_base}})
            } else if line.contains("/repository/branches/upkeep%2F") {
                json!({"name":server_source,"commit":{"id":"d".repeat(40)}})
            } else if line.contains("/merge_requests?") {
                json!([mr])
            } else if line.contains("/merge_requests/42 ") {
                mr
            } else {
                panic!("unexpected request {line}")
            };
            let body = response.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let inspected = run(&["--inspect", "--replay-port", &port]);
    assert!(
        inspected.status.success(),
        "{}",
        String::from_utf8_lossy(&inspected.stderr)
    );
    let observed: Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert_eq!(observed["observation"]["active_merge_request"], 42);
    assert_eq!(observed["observation"]["source_ownership"], "unverified");
    let fork = run(&["--inspect", "--replay-port", &port]);
    assert_eq!(fork.status.code(), Some(5));
    assert!(fork.stdout.is_empty());
    server.join().unwrap();
    fs::write(root.join("patch"), b"tampered").unwrap();
    assert_eq!(run(&[]).status.code(), Some(5));
}
