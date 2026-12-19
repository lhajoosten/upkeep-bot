//! GitHub inspection exercises verified evidence and the CLI HTTP boundary.
#![allow(clippy::unwrap_used)]
#[path = "fixtures/prior_review.rs"]
mod prior_review;
use assert_cmd::cargo::cargo_bin_cmd;
use prior_review::State;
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
    let mut report = json!({"schema_version":1,"base_revision":base,"patch_sha256":digest(&patch),"resolver_image":"fixture","update_group":null,
      "files":{"nested/package.json":{"before":digest(before_manifest.as_bytes()),"after":digest(after_manifest.as_bytes()),"content":after_manifest},
               "nested/package-lock.json":{"before":digest(before_lock.as_bytes()),"after":digest(after_lock.as_bytes()),"content":after_lock}},
      "updates":[{"declaration":{"ecosystem":"npm","manifest":"nested/package.json","name":"widget","group":"dependencies","requirement":"1.0.0","constraint":"1.0.0"},"baseline":"1.0.0","target":"1.0.1","category":"patch","release_notes":null,"lockfile":"nested/package-lock.json","lockfile_only":false}]});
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
    // Publishing without repository opt-in must remain offline and report-only.
    let deferred = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args([
            "github-publish",
            "--report",
            "report",
            "--patch",
            "patch",
            "--target",
            "target",
            "--replay-port",
            "1",
        ])
        .output()
        .unwrap();
    assert!(
        deferred.status.success(),
        "{}",
        String::from_utf8_lossy(&deferred.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&deferred.stdout).unwrap()["reason"],
        "report_only"
    );
    let rejected = run(&["--persist-state"]);
    assert_eq!(rejected.status.code(), Some(5));
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("receipt state requires publication")
    );
    let preview = run(&[]);
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let value: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let source = value["pull_request"]["head"].as_str().unwrap().to_owned();
    // This is the exact pre-publication target serialization used by github-preview.
    let old_key = format!(
        r#"[{{"owner":"example","repository":"repo","repository_id":7,"bot_id":11,"branch":"main"}},["package","npm","nested/package.json","dependencies","widget"],"{}","{}"]"#,
        base,
        digest(&patch)
    );
    assert_eq!(
        source,
        format!("upkeep/{}", &digest(old_key.as_bytes())[..32])
    );
    for capacity in [0, 1] {
        fs::write(root.join("target"), json!({"owner":"Example","repository":"Repo","repository_id":7,"bot_id":11,"branch":"main","app_id":13,"rollout":{"mode":"publish","max_active_prs":capacity}}).to_string()).unwrap();
        let rejected = cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args([
                "github-publish",
                "--report",
                "report",
                "--patch",
                "patch",
                "--target",
                "target",
                "--replay-port",
                "1",
            ])
            .output()
            .unwrap();
        assert_eq!(rejected.status.code(), Some(5));
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("does not support max_active_prs")
        );
    }
    fs::write(root.join("target"), json!({"owner":"Example","repository":"Repo","repository_id":7,"bot_id":11,"branch":"main"}).to_string()).unwrap();
    assert_eq!(value["pull_request"]["draft"], true);
    assert_eq!(value["observation"], Value::Null);
    for case in [
        "valid",
        "foreign",
        "fork",
        "wrong_base",
        "base_moved",
        "source_moved",
    ] {
        let author = if case == "foreign" { 12 } else { 11 };
        let source = source.clone();
        let base = base.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let thread = thread::spawn(move || {
            for (i, stream) in listener
                .incoming()
                .take(match case {
                    "foreign" | "fork" | "wrong_base" => 4,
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
                3 => json!([{
                    "number":42, "echo":"fixture-token-secret", "state":"open", "user":{"id":author},
                    "head":{
                        "ref":source, "sha":"b".repeat(40),
                        "repo":{"id": if case == "fork" { 8 } else { 7 }, "full_name":"Example/Repo"}
                    },
                    "base":{
                        "ref":"main", "sha":if case == "wrong_base" { "e".repeat(40) } else { base.clone() },
                        "repo":{"id":7,"full_name":"Example/Repo"}
                    }
                }]),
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
            assert!(
                diagnostic.contains(if matches!(case, "foreign" | "fork" | "wrong_base") {
                    "foreign GitHub"
                } else {
                    "moved during inspection"
                })
            );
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
    // Exercise the real write command against a stateful GitHub-shaped server.
    {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        use std::time::Duration;
        let tree = String::from_utf8(git(&["rev-parse", "HEAD^{tree}"]))
            .unwrap()
            .trim()
            .to_owned();
        let original: Vec<Value> = String::from_utf8(git(&["ls-tree", "-r", "-t", "HEAD"]))
            .unwrap()
            .lines()
            .map(|line| {
                let (metadata, path) = line.split_once('\t').unwrap();
                let parts: Vec<_> = metadata.split_whitespace().collect();
                json!({"path":path,"mode":parts[0],"type":parts[1],"sha":parts[2]})
            })
            .collect();
        let blob_id = |content: &str| {
            let data = format!("blob {}\0{content}", content.len());
            ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, data.as_bytes())
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let updated: Vec<Value> = original
            .iter()
            .map(|e| {
                let mut e = e.clone();
                if e["path"] == "nested/package.json" {
                    e["sha"] = json!(blob_id(after_manifest));
                } else if e["path"] == "nested/package-lock.json" {
                    e["sha"] = json!(blob_id(after_lock));
                } else if e["path"] == "nested" {
                    e["sha"] = json!("e".repeat(40));
                }
                e
            })
            .collect();
        fs::write(root.join("target"), json!({"owner":"Example","repository":"Repo","repository_id":7,"bot_id":11,"app_id":13,"branch":"main","rollout":{"mode":"publish"}}).to_string()).unwrap();
        let preview = run(&[]);
        let published: Value = serde_json::from_slice(&preview.stdout).unwrap();
        let branch = published["pull_request"]["head"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            branch, source,
            "App configuration must not change candidate identity"
        );
        report["update_group"] = json!("tools");
        fs::write(root.join("report"), report.to_string()).unwrap();
        let grouped: Value = serde_json::from_slice(&run(&[]).stdout).unwrap();
        let branch = grouped["pull_request"]["head"].as_str().unwrap().to_owned();
        assert_ne!(branch, source);
        let published = grouped;
        let title = published["pull_request"]["title"].clone();
        let body = published["pull_request"]["body"].clone();
        let state = Arc::new(Mutex::new((
            false, false, false, false, false, false, false, false, false, false,
        )));
        let done = Arc::new(AtomicBool::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let server_state = Arc::clone(&state);
        let server_done = Arc::clone(&done);
        let base = base.clone();
        let server = thread::spawn(move || {
            while !server_done.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut chunk = [0; 4096];
                let (header_end, length) = loop {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .and_then(|n| n.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        break (end + 4, length);
                    }
                };
                while bytes.len() < header_end + length {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                }
                let header = String::from_utf8_lossy(&bytes[..header_end]);
                assert!(!header.to_ascii_lowercase().contains("authorization:"));
                let line = header.lines().next().unwrap();
                let mut state = server_state.lock().unwrap();
                let mut status = "200 OK";
                let response = if line == "GET /repos/example/repo HTTP/1.1" {
                    json!({"id":7,"full_name":"example/repo"})
                } else if line == "GET /installation/repositories?per_page=100 HTTP/1.1" {
                    if state.3 {
                        json!({"total_count":2,"repositories":[{"id":7,"full_name":"example/repo"},{"id":8,"full_name":"example/other"}]})
                    } else {
                        json!({"total_count":1,"repositories":[{"id":7,"full_name":"example/repo"}]})
                    }
                } else if line == "GET /repos/example/repo/rules/branches/upkeep%2Fstate HTTP/1.1" {
                    json!([])
                } else if line.contains("GET /repos/example/repo/git/ref/heads/main ") {
                    json!({"ref":"refs/heads/main","object":{"sha":if state.5 && state.0 { "f".repeat(40) } else { base.clone() }}})
                } else if line.contains("GET /repos/example/repo/git/ref/heads/upkeep/") {
                    if state.0 {
                        json!({"ref":format!("refs/heads/{branch}"),"object":{"sha":"d".repeat(40)}})
                    } else {
                        status = "404 Not Found";
                        json!({})
                    }
                } else if line.contains("GET /repos/example/repo/git/commits/") {
                    if line.contains(&base) {
                        json!({"sha":base,"tree":{"sha":tree}})
                    } else {
                        json!({"sha":"d".repeat(40),"tree":{"sha":"c".repeat(40)},"parents":[{"sha":base}]})
                    }
                } else if line.contains("GET /repos/example/repo/git/trees/") {
                    let is_base = line.contains(&tree);
                    let mut entries = if is_base {
                        original.clone()
                    } else {
                        updated.clone()
                    };
                    if state.9 && !is_base {
                        entries.push(json!({"path":"unexpected-empty", "mode":"040000", "type":"tree", "sha":"a".repeat(40)}));
                    }
                    json!({"sha":if is_base { tree.clone() } else { "c".repeat(40) },"truncated":false,"tree":entries})
                } else if line.starts_with("GET /repos/example/repo/pulls?")
                    || line == "GET /repos/example/repo/pulls/42 HTTP/1.1"
                {
                    let review = json!({"number":42,"state":if state.6 {"closed"} else {"open"},"draft":true,"title":title,"body":if state.2 { json!("foreign advisory") } else { body.clone() },"user":{"id":if state.4 { 12 } else { 11 }},"head":{"ref":branch,"sha":"d".repeat(40),"repo":{"id":7}},"base":{"ref":"main","sha":base,"repo":{"id":7}}});
                    if line.contains("/pulls/42 ") {
                        assert!(state.1);
                        review
                    } else if state.6 {
                        json!([{"number":41,"state":"closed"}])
                    } else if state.1 {
                        assert!(line.contains("state=all"));
                        json!([review])
                    } else {
                        json!([])
                    }
                } else if line == "POST /repos/example/repo/git/blobs HTTP/1.1" {
                    let req: Value = serde_json::from_slice(&bytes[header_end..]).unwrap();
                    json!({"sha":blob_id(req["content"].as_str().unwrap())})
                } else if line == "POST /repos/example/repo/git/trees HTTP/1.1" {
                    let req: Value = serde_json::from_slice(&bytes[header_end..]).unwrap();
                    assert_eq!(req["base_tree"], tree);
                    let entries = req["tree"].as_array().unwrap();
                    assert_eq!(entries.len(), 2);
                    for entry in entries {
                        let wanted = updated.iter().find(|e| e["path"] == entry["path"]).unwrap();
                        assert_eq!(entry, wanted);
                    }
                    json!({"sha":"c".repeat(40)})
                } else if line == "POST /repos/example/repo/git/commits HTTP/1.1" {
                    let req: Value = serde_json::from_slice(&bytes[header_end..]).unwrap();
                    assert_eq!(req["parents"], json!([base]));
                    assert_eq!(req["tree"], "c".repeat(40));
                    assert_eq!(req["message"], title);
                    json!({"sha":"d".repeat(40)})
                } else if line == "POST /repos/example/repo/git/refs HTTP/1.1" {
                    assert!(!state.0);
                    let req: Value = serde_json::from_slice(&bytes[header_end..]).unwrap();
                    assert_eq!(
                        req,
                        json!({"ref":format!("refs/heads/{branch}"),"sha":"d".repeat(40)})
                    );
                    state.0 = true;
                    if state.8 {
                        status = "500 Internal Server Error";
                    }
                    json!({})
                } else if line == "POST /repos/example/repo/pulls HTTP/1.1" {
                    assert!(!state.1);
                    let req: Value = serde_json::from_slice(&bytes[header_end..]).unwrap();
                    assert_eq!(
                        req,
                        json!({"head":branch,"base":"main","title":title,"body":body,"draft":true})
                    );
                    state.1 = true;
                    if !state.7 {
                        status = "500 Internal Server Error";
                    }
                    json!({})
                } else {
                    panic!("unexpected request {line}")
                };
                let data = response.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                    data.len()
                )
                .unwrap();
            }
        });
        let with_options = |options: &[&str]| {
            cargo_bin_cmd!("upkeep")
                .current_dir(root)
                .env("UPKEEP_GITHUB_REPOSITORY_ID", "7")
                .env("UPKEEP_GITHUB_TARGET_REF", "refs/heads/main")
                .env("UPKEEP_GITHUB_APP_ID", "13")
                .env("UPKEEP_GITHUB_BOT_ID", "11")
                .args([
                    "github-publish",
                    "--report",
                    "report",
                    "--patch",
                    "patch",
                    "--target",
                    "target",
                    "--replay-port",
                    &port,
                ])
                .args(options)
                .output()
                .unwrap()
        };
        let publish = || with_options(&[]);
        let state_rejected = with_options(&["--persist-state"]);
        assert_eq!(state_rejected.status.code(), Some(5));
        assert!(
            String::from_utf8_lossy(&state_rejected.stderr)
                .contains("receipt state requires active")
        );
        assert!(
            !state.lock().unwrap().0,
            "missing state protection must prevent refs"
        );
        assert!(
            !state.lock().unwrap().1,
            "missing state protection must prevent drafts"
        );
        let first = publish();
        assert!(
            first.status.success(),
            "{}",
            String::from_utf8_lossy(&first.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&first.stdout).unwrap()["observation"]["outcome"],
            "reconciled"
        );
        prior_review::exercise(root, &report, &first.stdout, |case| {
            {
                let mut state = state.lock().unwrap();
                state.6 = matches!(case, State::Closed);
                state.4 = matches!(case, State::Foreign);
                state.2 = matches!(case, State::Edited);
            }
            with_options(&["--prior-publication", "prior.json"])
        });
        state.lock().unwrap().2 = false;
        let second = publish();
        assert!(
            second.status.success(),
            "{}",
            String::from_utf8_lossy(&second.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&second.stdout).unwrap()["observation"]["outcome"],
            "existing"
        );
        state.lock().unwrap().3 = true;
        assert_eq!(publish().status.code(), Some(5));
        {
            let mut state = state.lock().unwrap();
            state.3 = false;
            state.4 = true;
        }
        assert_eq!(publish().status.code(), Some(5));
        {
            let mut state = state.lock().unwrap();
            state.4 = false;
            state.2 = true;
        }
        assert_eq!(publish().status.code(), Some(5));
        {
            let mut state = state.lock().unwrap();
            state.1 = false;
            state.2 = false;
        }
        assert_eq!(publish().status.code(), Some(5));
        {
            let mut state = state.lock().unwrap();
            state.0 = false;
            state.6 = true;
        }
        assert_eq!(publish().status.code(), Some(5));
        assert!(
            !state.lock().unwrap().0,
            "closed history must prevent branch creation"
        );
        {
            let mut state = state.lock().unwrap();
            state.6 = false;
            state.5 = true;
        }
        assert_eq!(publish().status.code(), Some(5));
        assert!(
            !state.lock().unwrap().1,
            "base movement must prevent PR creation"
        );
        {
            let mut state = state.lock().unwrap();
            state.0 = false;
            state.5 = false;
            state.9 = true;
        }
        assert_eq!(publish().status.code(), Some(5));
        assert!(
            !state.lock().unwrap().0,
            "unexpected tree must prevent ref creation"
        );
        {
            let mut state = state.lock().unwrap();
            state.9 = false;
            state.8 = true;
        }
        assert_eq!(publish().status.code(), Some(5));
        assert!(
            state.lock().unwrap().0,
            "ambiguous ref was created by the fixture"
        );
        assert!(
            !state.lock().unwrap().1,
            "unproven source ownership must prevent PR creation"
        );
        {
            let mut state = state.lock().unwrap();
            state.0 = false;
            state.8 = false;
            state.7 = true;
        }
        let resume = || with_options(&["--resume-branch", "receipt"]);
        let created = if cfg!(unix) {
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
            assert!(!state.lock().unwrap().1);
            assert_eq!(publish().status.code(), Some(5));

            let mut changed_group = report.clone();
            changed_group["update_group"] = json!("new-family");
            fs::write(root.join("report"), changed_group.to_string()).unwrap();
            let mismatched = resume();
            assert_eq!(mismatched.status.code(), Some(5));
            assert!(String::from_utf8_lossy(&mismatched.stderr).contains("receipt differs"));
            assert!(!root.join("receipt.sent").exists());
            fs::write(root.join("report"), report.to_string()).unwrap();
            state.lock().unwrap().6 = true;
            assert_eq!(resume().status.code(), Some(5));
            state.lock().unwrap().6 = false;
            state.lock().unwrap().9 = true;
            assert_eq!(resume().status.code(), Some(5));
            state.lock().unwrap().9 = false;
            assert!(!root.join("receipt.sent").exists());
            resume()
        } else {
            publish()
        };
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&created.stdout).unwrap()["observation"]["outcome"],
            "created"
        );
        if cfg!(unix) {
            assert!(root.join("receipt.sent").exists());
            assert!(resume().status.success());
            state.lock().unwrap().1 = false;
            assert_eq!(resume().status.code(), Some(5));
            assert!(!state.lock().unwrap().1);
        }
        done.store(true, Ordering::Relaxed);
        server.join().unwrap();
    }

    // Index mode changes reproduce chmod without depending on the host filesystem's executable bits.
    git(&["add", "nested/package.json", "nested/package-lock.json"]);
    git(&["update-index", "--chmod=+x", "nested/package.json"]);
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
    report["files"]["nested/package.json"]["content"] = json!("different");
    report["files"]["nested/package.json"]["after"] = json!(digest(b"different"));
    fs::write(root.join("report"), report.to_string()).unwrap();
    let mismatch = run(&["--inspect", "--replay-port", "1"]);
    assert_eq!(mismatch.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("patch result differs"));
    assert!(mismatch.stdout.is_empty());
    report["files"]["nested/package.json"]["before"] = json!("1".repeat(64));
    fs::write(root.join("report"), report.to_string()).unwrap();
    let wrong_base = run(&["--inspect", "--replay-port", "1"]);
    assert_eq!(wrong_base.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&wrong_base.stderr).contains("prepared bytes differ"));
    fs::write(root.join("patch"), b"tampered").unwrap();
    assert_eq!(run(&[]).status.code(), Some(5));
}

#[test]
fn synchronization_defers_restricted_rollout_before_authorizing_remote() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target.json");
    for rollout in [
        json!({"mode":"publish","ecosystems":["npm"]}),
        json!({"mode":"publish","groups":["tools"]}),
    ] {
        fs::write(&target, json!({"owner":"example","repository":"repo","repository_id":7,"bot_id":11,"app_id":13,"branch":"main","rollout":rollout}).to_string()).unwrap();
        let output = cargo_bin_cmd!("upkeep")
            .current_dir(directory.path())
            .args(["github-sync", "--target"])
            .arg(&target)
            .args(["--pull-request", "42"])
            .env_remove("UPKEEP_GITHUB_REPOSITORY_ID")
            .assert()
            .success();
        let result: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
        assert_eq!(
            result,
            json!({"outcome":"deferred","reason":"scope_unverified"})
        );
    }
}
