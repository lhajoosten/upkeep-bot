//! GitLab inspection exercises verified evidence and the CLI HTTP boundary.
#![allow(clippy::unwrap_used)]
#[path = "fixtures/prior_review.rs"]
mod prior_review;
use assert_cmd::cargo::cargo_bin_cmd;
use prior_review::State;
use serde_json::{Value, json};
use std::{fs, io::Write, net::TcpListener, process::Command, thread};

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
    for (case, requests, expected) in [
        ("valid", 7, None),
        ("fork", 4, Some("conflicting or foreign")),
        ("pagination", 4, Some("paginated")),
        ("base moved", 6, Some("target branch moved")),
        ("source moved", 7, Some("source branch moved")),
        ("MR moved", 5, Some("merge request moved")),
        ("author changed", 5, Some("merge request moved")),
        ("wrong target", 4, Some("conflicting or foreign")),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let server_source = source.clone();
        let server_base = base.clone();
        let server = thread::spawn(move || {
            for index in 0..requests {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = std::io::BufReader::new(&mut stream);
                let mut line = String::new();
                std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
                loop {
                    let mut header = String::new();
                    assert!(std::io::BufRead::read_line(&mut reader, &mut header).unwrap() > 0);
                    if header == "\r\n" {
                        break;
                    }
                    assert!(!header.to_ascii_lowercase().starts_with("private-token:"));
                }
                let mr = json!({
                    "iid": 42, "state": "opened",
                    "author": {"id": if case == "author changed" && index == 4 { 12 } else { 11 }},
                    "source_project_id": if case == "fork" { 8 } else { 7 },
                    "target_project_id": if case == "wrong target" { 8 } else { 7 },
                    "source_branch": server_source,
                    "target_branch": "feature/main",
                    "sha": if case == "MR moved" && index == 4 { "e" } else { "d" }.repeat(40)
                });
                let encoded_source = server_source.replace('/', "%2F");
                let (path, response) = match index {
                    0 => (
                        "".into(),
                        json!({"id":7,"path_with_namespace":"group/sub/project"}),
                    ),
                    1 | 5 => (
                        "/repository/branches/feature%2Fmain".into(),
                        json!({"name":"feature/main","commit":{"id":
                            if case == "base moved" && index == 5 { "e".repeat(40) } else { server_base.clone() }}}),
                    ),
                    2 | 6 => (
                        format!("/repository/branches/{encoded_source}"),
                        json!({"name":server_source,"commit":{"id":
                            if case == "source moved" && index == 6 { "e" } else { "d" }.repeat(40)}}),
                    ),
                    3 => (
                        format!(
                            "/merge_requests?state=opened&source_branch={encoded_source}&target_branch=feature%2Fmain&per_page=100"
                        ),
                        json!([mr]),
                    ),
                    4 => ("/merge_requests/42".into(), mr),
                    _ => unreachable!(),
                };
                assert_eq!(line, format!("GET /api/v4/projects/7{path} HTTP/1.1\r\n"));
                let header = if case == "pagination" && index == 3 {
                    "X-Next-Page: 2\r\n"
                } else {
                    ""
                };
                let body = response.to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{header}Connection: close\r\n\r\n{body}",
                    body.len()
                ).unwrap();
            }
        });
        let inspected = run(&["--inspect", "--replay-port", &port]);
        let diagnostic = String::from_utf8_lossy(&inspected.stderr);
        if let Some(expected) = expected {
            assert_eq!(inspected.status.code(), Some(5), "{case}");
            assert!(diagnostic.contains(expected), "{case}: {diagnostic}");
            assert!(inspected.stdout.is_empty(), "{case}");
        } else {
            assert!(inspected.status.success(), "{diagnostic}");
            let observed: Value = serde_json::from_slice(&inspected.stdout).unwrap();
            assert_eq!(observed["observation"]["active_merge_request"], 42);
            assert_eq!(observed["observation"]["source_ownership"], "unverified");
        }
        server.join().unwrap();
    }
    fs::write(root.join("patch"), b"tampered").unwrap();
    assert_eq!(run(&[]).status.code(), Some(5));
}

#[test]
fn publish_creates_and_reconciles_draft_through_public_cli() {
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
    let report = json!({"schema_version":1,"base_revision":base,"patch_sha256":digest(&patch),"resolver_image":"fixture","update_group":"tools",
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
    git(&["branch", "feature/main", &base]);
    let bare = root.join("remote.git");
    git(&[
        "clone",
        "--bare",
        root.to_str().unwrap(),
        bare.to_str().unwrap(),
    ]);
    let preview = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args([
            "gitlab-preview",
            "--report",
            "report",
            "--patch",
            "patch",
            "--target",
            "target",
        ])
        .output()
        .unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let source = preview["merge_request"]["source_branch"]
        .as_str()
        .unwrap()
        .to_owned();
    let legacy_key = format!(
        r#"[{{"project_id":7,"project_path":"group/sub/project","bot_id":11,"branch":"feature/main"}},["group","tools"],"{base}","{}"]"#,
        digest(&patch)
    );
    assert_eq!(
        source,
        format!("upkeep/{}", &digest(legacy_key.as_bytes())[..32])
    );
    let title = preview["merge_request"]["title"]
        .as_str()
        .unwrap()
        .to_owned();
    let description = preview["merge_request"]["description"]
        .as_str()
        .unwrap()
        .to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    listener.set_nonblocking(true).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_stop = stop.clone();
    let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let server_requests = requests.clone();
    let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_closed = closed.clone();
    let edited = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_edited = edited.clone();
    let foreign_author = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_foreign_author = foreign_author.clone();
    let hide = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_hide = hide.clone();
    let posts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let server_posts = posts.clone();
    let server_bare = bare.clone();
    let server_source = source.clone();
    let server_base = base.clone();
    let server = thread::spawn(move || {
        use std::io::{BufRead, Read};
        let mut created = false;
        while !server_stop.load(std::sync::atomic::Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            server_requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut reader = std::io::BufReader::new(&mut stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header == "\r\n" {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse::<usize>().unwrap();
                }
                assert!(!header.to_ascii_lowercase().starts_with("private-token:"));
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let head = || {
                let result = Command::new("git")
                    .arg("--git-dir")
                    .arg(&server_bare)
                    .args([
                        "rev-parse",
                        "--verify",
                        &format!("refs/heads/{server_source}"),
                    ])
                    .output()
                    .unwrap();
                result
                    .status
                    .success()
                    .then(|| String::from_utf8(result.stdout).unwrap().trim().to_owned())
            };
            let path = line.split_whitespace().nth(1).unwrap();
            let mut status = "200 OK";
            let mr = || json!({"iid":42,"state":if server_closed.load(std::sync::atomic::Ordering::SeqCst) { "closed" } else { "opened" },"draft":true,"title":title,"description":if server_edited.load(std::sync::atomic::Ordering::SeqCst) {"changed"} else {description.as_str()},"author":{"id":if server_foreign_author.load(std::sync::atomic::Ordering::SeqCst) { 12 } else { 11 }},"source_project_id":7,"target_project_id":7,"source_branch":server_source,"target_branch":"feature/main","sha":head().unwrap()});
            let response = if path == "/api/v4/projects/7" {
                json!({"id":7,"path_with_namespace":"group/sub/project"})
            } else if path == "/api/v4/user" {
                json!({"id":11})
            } else if path.ends_with("/repository/branches/feature%2Fmain") {
                json!({"name":"feature/main","commit":{"id":server_base}})
            } else if path.contains("/repository/branches/upkeep%2F") {
                match head() {
                    Some(id) => json!({"name":server_source,"commit":{"id":id}}),
                    None => {
                        status = "404 Not Found";
                        json!({})
                    }
                }
            } else if line.starts_with("POST ") && path == "/api/v4/projects/7/merge_requests" {
                let submitted: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(submitted["title"], title);
                assert_eq!(submitted["description"], description);
                assert_eq!(submitted["source_branch"], server_source);
                server_posts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                created = true;
                mr()
            } else if path.starts_with("/api/v4/projects/7/merge_requests?") {
                if created && !server_hide.load(std::sync::atomic::Ordering::SeqCst) {
                    json!([mr()])
                } else {
                    json!([])
                }
            } else if path == "/api/v4/projects/7/merge_requests/42" {
                mr()
            } else {
                panic!("unexpected request: {line}")
            };
            let response = response.to_string();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            )
            .unwrap();
        }
    });
    let with_options = |options: &[&str]| {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .env("UPKEEP_GITLAB_PROJECT_ID", "7")
            .env("UPKEEP_GITLAB_BOT_ID", "11")
            .env("UPKEEP_GITLAB_TOKEN_PROJECT_ID", "7")
            .env("UPKEEP_GITLAB_TOKEN_KIND", "project")
            .env("UPKEEP_GITLAB_TARGET_REF", "refs/heads/feature/main")
            .args([
                "gitlab-publish",
                "--report",
                "report",
                "--patch",
                "patch",
                "--target",
                "target",
                "--replay-port",
                &port,
                "--replay-git",
                bare.to_str().unwrap(),
            ])
            .args(options)
            .output()
            .unwrap()
    };
    let run = || with_options(&[]);
    let set_rollout = |rollout: Value| {
        let target = json!({"project_id":7,"project_path":"group/sub/project","bot_id":11,"branch":"feature/main","rollout":rollout});
        fs::write(root.join("target"), target.to_string()).unwrap();
    };
    let report_only = run();
    assert!(report_only.status.success());
    let result: Value = serde_json::from_slice(&report_only.stdout).unwrap();
    assert_eq!(result["reason"], "report_only");
    assert_eq!(result["publication"], "deferred");
    assert_eq!(result["merge_request"]["source_branch"], source);
    for (rollout, reason) in [
        (
            json!({"mode":"publish", "ecosystems":["python"]}),
            "ecosystem_excluded",
        ),
        (
            json!({"mode":"publish", "groups":["other"]}),
            "group_excluded",
        ),
    ] {
        set_rollout(rollout);
        let deferred = run();
        assert!(deferred.status.success());
        let result: Value = serde_json::from_slice(&deferred.stdout).unwrap();
        assert_eq!(result["reason"], reason);
        assert_eq!(result["merge_request"]["source_branch"], source);
    }
    for capacity in [0, 1] {
        set_rollout(json!({"mode":"publish", "max_active_prs":capacity}));
        let rejected = run();
        assert_eq!(rejected.status.code(), Some(5));
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("does not support max_active_prs")
        );
    }
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(posts.load(std::sync::atomic::Ordering::SeqCst), 0);
    let refs = Command::new("git")
        .arg("--git-dir")
        .arg(&bare)
        .args(["show-ref", "--verify", &format!("refs/heads/{source}")])
        .output()
        .unwrap();
    assert!(!refs.status.success());
    let mut grouped_report = report.clone();
    grouped_report["update_group"] = json!("tools");
    fs::write(root.join("report"), grouped_report.to_string()).unwrap();
    set_rollout(json!({"mode":"publish", "ecosystems":["npm"], "groups":["tools"]}));
    let group_preview = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args([
            "gitlab-preview",
            "--report",
            "report",
            "--patch",
            "patch",
            "--target",
            "target",
        ])
        .output()
        .unwrap();
    assert!(group_preview.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&group_preview.stdout).unwrap()["publication"],
        "eligible"
    );
    fs::write(root.join("report"), report.to_string()).unwrap();
    set_rollout(json!({"mode":"publish", "ecosystems":["npm"]}));
    let resume = || with_options(&["--resume-branch", "receipt"]);
    let first = if cfg!(unix) {
        let staged = with_options(&["--stage-branch", "receipt"]);
        assert!(
            staged.status.success(),
            "{}",
            String::from_utf8_lossy(&staged.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&staged.stdout).unwrap()["observation"]["outcome"],
            "staged"
        );
        assert_eq!(posts.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(run().status.code(), Some(5));

        let mut changed_group = report.clone();
        changed_group["update_group"] = json!("new-family");
        fs::write(root.join("report"), changed_group.to_string()).unwrap();
        let mismatched = resume();
        assert_eq!(mismatched.status.code(), Some(5));
        assert!(String::from_utf8_lossy(&mismatched.stderr).contains("receipt differs"));
        assert!(!root.join("receipt.sent").exists());
        fs::write(root.join("report"), report.to_string()).unwrap();
        let mut invalid: Value =
            serde_json::from_slice(&fs::read(root.join("receipt")).unwrap()).unwrap();
        invalid["head"] = json!("0".repeat(40));
        fs::write(root.join("wrong"), invalid.to_string()).unwrap();
        assert_eq!(
            with_options(&["--resume-branch", "wrong"]).status.code(),
            Some(5)
        );
        assert!(!root.join("wrong.sent").exists());
        resume()
    } else {
        run()
    };
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&first.stdout).unwrap()["observation"]["outcome"],
        "created"
    );
    let bare_git = |args: &[&str]| {
        let result = Command::new("git")
            .arg("--git-dir")
            .arg(&bare)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    let head =
        String::from_utf8(bare_git(&["rev-parse", &format!("refs/heads/{source}")])).unwrap();
    let parents = String::from_utf8(bare_git(&["cat-file", "-p", head.trim()])).unwrap();
    assert_eq!(
        parents
            .lines()
            .filter(|line| line.starts_with("parent "))
            .collect::<Vec<_>>(),
        vec![format!("parent {base}")]
    );
    assert_eq!(
        bare_git(&["show", &format!("{}:nested/package.json", head.trim())]),
        after_manifest.as_bytes()
    );
    assert_eq!(
        bare_git(&["show", &format!("{}:nested/package-lock.json", head.trim())]),
        after_lock.as_bytes()
    );
    assert_eq!(
        bare_git(&["show", &format!("{}:nested/sibling.txt", head.trim())]),
        b"unchanged sibling\n"
    );
    prior_review::exercise(root, &report, &first.stdout, |case| {
        use std::sync::atomic::Ordering::SeqCst;
        closed.store(matches!(case, State::Closed), SeqCst);
        foreign_author.store(matches!(case, State::Foreign), SeqCst);
        edited.store(matches!(case, State::Edited), SeqCst);
        with_options(&["--prior-publication", "prior.json"])
    });
    edited.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(posts.load(std::sync::atomic::Ordering::SeqCst), 1);
    let again = run();
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&again.stdout).unwrap()["observation"]["outcome"],
        "existing"
    );
    hide.store(true, std::sync::atomic::Ordering::SeqCst);
    if cfg!(unix) {
        assert!(root.join("receipt.sent").exists());
        assert_eq!(resume().status.code(), Some(5));
    }
    let occupied = run();
    assert_eq!(occupied.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&occupied.stderr).contains("occupied GitLab source"));
    assert_eq!(posts.load(std::sync::atomic::Ordering::SeqCst), 1);
    hide.store(false, std::sync::atomic::Ordering::SeqCst);
    foreign_author.store(true, std::sync::atomic::Ordering::SeqCst);
    let foreign_author_result = run();
    assert_eq!(foreign_author_result.status.code(), Some(5));
    assert!(
        String::from_utf8_lossy(&foreign_author_result.stderr).contains("conflicting or foreign")
    );
    assert_eq!(posts.load(std::sync::atomic::Ordering::SeqCst), 1);
    foreign_author.store(false, std::sync::atomic::Ordering::SeqCst);
    closed.store(true, std::sync::atomic::Ordering::SeqCst);
    let closed_result = run();
    assert_eq!(closed_result.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&closed_result.stderr).contains("conflicting or foreign"));
    closed.store(false, std::sync::atomic::Ordering::SeqCst);
    let changed = Command::new("git")
        .arg("--git-dir")
        .arg(&bare)
        .args(["update-ref", &format!("refs/heads/{source}"), &base])
        .output()
        .unwrap();
    assert!(changed.status.success());
    let foreign = run();
    assert_eq!(foreign.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&foreign.stderr).contains("conflicting or foreign"));
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    server.join().unwrap();
}
