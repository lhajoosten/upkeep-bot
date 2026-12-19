//! Exercise the real CLI and GitHub transport against a credential-free replay.
use super::*;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

const HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const BASE_TREE: &str = "dddddddddddddddddddddddddddddddddddddddd";
const NEW_TREE: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

struct Replay {
    approval: Value,
    base: String,
    original: BTreeMap<String, String>,
    updated: BTreeMap<String, String>,
    branch: Option<String>,
    draft: Option<Value>,
    posts: Vec<String>,
    fault: &'static str,
}

fn blob(text: &str) -> String {
    let bytes = format!("blob {}\0{text}", text.len());
    ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, bytes.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Replay {
    fn new(dir: &Path, file: &'static str) -> Self {
        let record = evidence(dir, file);
        let report = preview(dir, &record).success();
        let data: Value = serde_json::from_slice(&report.get_output().stdout).unwrap();
        let pin = &data["preview"];
        let original = fs::read_to_string(dir.join("repo").join(file)).unwrap();
        let updated = if file == WORKFLOW {
            original.replace(&format!("@{OLD}' # v1.2.3"), &format!("@{NEW}' # v1.2.4"))
        } else {
            original.replace(OLD, NEW)
        };
        Self {
            approval: json!({"target":{"owner":"org","repository":"consumer","repository_id":7,"bot_id":11,"app_id":13,"branch":"main","rollout":{"mode":"publish"}},
                "evidence_sha256":pin["evidence_sha256"],"result_sha256":pin["result_sha256"]}),
            base: record["base_revision"].as_str().unwrap().into(),
            original: BTreeMap::from([(file.into(), original)]),
            updated: BTreeMap::from([(file.into(), updated)]),
            branch: None,
            draft: None,
            posts: vec![],
            fault: "",
        }
    }

    fn run(&mut self, dir: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        fs::write(dir.join("approval"), self.approval.to_string()).unwrap();
        let mut cmd = cli(dir);
        cmd.env("UPKEEP_GITHUB_TOKEN", "unused-secret")
            .env("UPKEEP_GITHUB_APP_ID", "13")
            .env("UPKEEP_GITHUB_BOT_ID", "11")
            .env("UPKEEP_GITHUB_TARGET_REF", "refs/heads/main")
            .env("UPKEEP_GITHUB_REPOSITORY_ID", "7")
            .args([
                "--repository",
                "org/consumer",
                "--evidence",
                "../evidence.json",
                "--publish-github",
                "../approval",
                "--replay-port",
                &port,
            ])
            .args(args)
            .timeout(Duration::from_secs(10));
        thread::scope(|scope| {
            let client = scope.spawn(move || cmd.assert());
            while !client.is_finished() {
                if let Ok((stream, _)) = listener.accept() {
                    self.respond(stream);
                } else {
                    thread::sleep(Duration::from_millis(1));
                }
            }
            client.join().unwrap()
        })
    }

    fn respond(&mut self, mut stream: TcpStream) {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut input = BufReader::new(&stream);
        let mut request = String::new();
        input.read_line(&mut request).unwrap();
        let mut length = 0;
        for line in input.by_ref().lines() {
            let line = line.unwrap().to_ascii_lowercase();
            if line.is_empty() {
                break;
            }
            assert!(!line.starts_with("authorization:"));
            if let Some(len) = line.strip_prefix("content-length: ") {
                length = len.parse().unwrap();
            }
        }
        let url = request.split_whitespace().nth(1).unwrap();
        let path = url.strip_prefix("/repos/org/consumer").unwrap_or(url);
        let (status, data) = if request.starts_with("POST ") {
            let mut body = vec![0; length];
            input.read_exact(&mut body).unwrap();
            self.post(path, serde_json::from_slice(&body).unwrap())
        } else {
            assert!(request.starts_with("GET "));
            match self.get(path) {
                Some(data) => (200, data),
                None => (404, json!({})),
            }
        };
        let text = data.to_string();
        write!(
            stream,
            "HTTP/1.1 {status} Replay\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        )
        .unwrap();
    }

    fn get(&self, path: &str) -> Option<Value> {
        let repo = json!({"id":7,"full_name":"org/consumer","default_branch":if self.fault == "renamed" {"trunk"} else {"main"}});
        let head = if self.fault == "moved" { OLD } else { HEAD };
        Some(match path {
            "" => repo,
            "/pulls/42" => self.draft.clone()?,
            "/installation/repositories?per_page=100" => {
                json!({"total_count":if self.fault=="scope"{2}else{1},"repositories":[repo]})
            }
            "/git/ref/heads/main" => {
                json!({"ref":"refs/heads/main","object":{"sha":if self.fault=="advanced"{OLD}else{&self.base}}})
            }
            p if p.starts_with("/git/ref/heads/upkeep/") => {
                let branch = self.branch.as_ref()?;
                assert_eq!(p, format!("/git/{branch}").replacen("refs/", "ref/", 1));
                json!({"ref":branch,"object":{"sha":head}})
            }
            p if p == format!("/git/commits/{}", self.base) => {
                json!({"sha":self.base,"tree":{"sha":BASE_TREE}})
            }
            p if p == format!("/git/commits/{HEAD}") => {
                json!({"sha":HEAD,"tree":{"sha":NEW_TREE},"parents":[{"sha":self.base}]})
            }
            p if p == format!("/git/trees/{BASE_TREE}?recursive=1") => {
                self.tree(BASE_TREE, &self.original)
            }
            p if p == format!("/git/trees/{NEW_TREE}?recursive=1") => {
                self.tree(NEW_TREE, &self.updated)
            }
            p if p.starts_with("/pulls?state=all&head=") => {
                json!(self.draft.iter().collect::<Vec<_>>())
            }
            _ => panic!("unexpected GET {path}"),
        })
    }

    fn tree(&self, id: &str, files: &BTreeMap<String, String>) -> Value {
        let tree = files.iter().map(|(path, content)| json!({"path":path,"mode":"100644","type":"blob","sha":blob(content)})).collect::<Vec<_>>();
        json!({"sha":id,"truncated":false,"tree":tree})
    }

    fn post(&mut self, path: &str, data: Value) -> (u16, Value) {
        self.posts.push(path.to_owned());
        let reply = match path {
            "/git/blobs" => {
                let content = data["content"].as_str().unwrap();
                assert!(self.updated.values().any(|updated| updated == content));
                json!({"sha":blob(content)})
            }
            "/git/trees" => {
                assert_eq!(
                    data,
                    json!({"base_tree":BASE_TREE,"tree":self.tree(NEW_TREE, &self.updated)["tree"]})
                );
                json!({"sha":NEW_TREE})
            }
            "/git/commits" => {
                assert_eq!(data["parents"], json!([self.base]));
                assert_eq!(data["tree"], NEW_TREE);
                json!({"sha":HEAD})
            }
            "/git/refs" => {
                assert!(self.branch.is_none());
                assert_eq!(data["sha"], HEAD);
                self.branch = Some(data["ref"].as_str().unwrap().to_owned());
                json!({})
            }
            "/pulls" => {
                assert!(self.draft.is_none());
                assert_eq!(data["draft"], true);
                assert_eq!(data["base"], "main");
                assert!(!data.to_string().contains("secret"));
                self.draft = Some(
                    json!({"number":42,"draft":true,"title":data["title"],"body":data["body"],"state":"open","user":{"id":11},
                    "base":{"ref":"main","sha":self.base,"repo":{"id":7}},
                    "head":{"ref":data["head"],"sha":HEAD,"repo":{"id":7}}}),
                );
                if self.fault == "lost" {
                    return (503, json!({}));
                }
                json!({"number":42})
            }
            _ => panic!("unexpected POST {path}"),
        };
        (201, reply)
    }

    fn outcome(&mut self, dir: &Path, args: &[&str]) -> Value {
        let result = self.run(dir, args).success();
        let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        assert!(!report.to_string().contains("secret"));
        report["observation"].clone()
    }
}

#[test]
fn github_reconciles_an_uncertain_draft_and_preserves_closure_and_human_edits() {
    for file in [WORKFLOW, AZURE] {
        let fixture = fixture();
        let dir = fixture.path();
        let mut server = Replay::new(dir, file);
        server.fault = "lost";
        assert_eq!(server.outcome(dir, &[])["outcome"], "reconciled");
        assert_eq!(server.outcome(dir, &[])["outcome"], "existing");
        server.fault = "moved";
        server.run(dir, &[]).code(5);
        server.fault = "";
        server.draft.as_mut().unwrap()["title"] = json!("human edit");
        server.run(dir, &[]).code(5);
        server.draft.as_mut().unwrap()["state"] = json!("closed");
        server.branch = None;
        server.run(dir, &[]).code(5);
        assert_eq!(
            server.posts,
            [
                "/git/blobs",
                "/git/trees",
                "/git/commits",
                "/git/refs",
                "/pulls"
            ]
        );
        assert_eq!(
            fs::read_to_string(dir.join("repo").join(file)).unwrap(),
            server.original[file]
        );
    }
}

#[test]
fn wrong_authorization_pause_and_changed_default_branch_prevent_writes() {
    let fixture = fixture();
    let dir = fixture.path();
    let mut server = Replay::new(dir, WORKFLOW);
    let valid = server.approval.clone();
    server.approval["target"]
        .as_object_mut()
        .unwrap()
        .remove("rollout");
    assert_eq!(server.outcome(dir, &[])["reason"], "report_only");
    server.approval = valid.clone();
    server.approval["target"]["app_id"] = json!(14);
    server.run(dir, &[]).code(5);
    server.approval = valid.clone();
    fs::write(dir.join("repo/approval"), valid.to_string()).unwrap();
    cli(dir)
        .args([
            "--repository",
            "org/consumer",
            "--evidence",
            "../evidence.json",
            "--publish-github",
            "approval",
            "--replay-port",
            "1",
        ])
        .assert()
        .code(4);
    for field in ["evidence_sha256", "result_sha256"] {
        server.approval[field] = json!("0".repeat(64));
        server.run(dir, &[]).code(5);
        server.approval = valid.clone();
    }
    server.approval["target"]["repository"] = json!("other");
    server.run(dir, &[]).code(5);
    server.approval = valid.clone();
    server.approval["target"]["rollout"] = json!({"mode":"report_only"});
    assert_eq!(server.outcome(dir, &[])["reason"], "report_only");
    server.approval = valid;
    for fault in ["scope", "advanced", "renamed"] {
        server.fault = fault;
        server.run(dir, &[]).code(5);
    }
    server.fault = "";
    server
        .original
        .get_mut(WORKFLOW)
        .unwrap()
        .push_str("# dirty\n");
    server.run(dir, &[]).code(5);
    assert!(server.posts.is_empty());
}

#[cfg(unix)]
#[test]
fn resume_requires_a_protected_receipt_and_matching_head() {
    let fixture = fixture();
    let dir = fixture.path();
    let mut server = Replay::new(dir, WORKFLOW);
    server.run(dir, &["--stage-branch", "receipt"]).code(5);
    assert!(server.posts.is_empty());
    assert_eq!(
        server.outcome(dir, &["--stage-branch", "../receipt"])["outcome"],
        "staged"
    );
    server.run(dir, &[]).code(5);
    let resume = ["--resume-branch", "../receipt"];
    server.fault = "moved";
    server.run(dir, &resume).code(5);
    server.fault = "";
    assert_eq!(server.outcome(dir, &resume)["outcome"], "created");
    assert_eq!(server.outcome(dir, &resume)["outcome"], "existing");
    assert_eq!(server.posts.len(), 5);
}

#[test]
fn previous_pin_output_suppresses_closed_draft_after_branch_deletion() {
    let fixture = fixture();
    let dir = fixture.path();
    let mut server = Replay::new(dir, WORKFLOW);
    let output = server.run(dir, &[]).success();
    fs::write(dir.join("previous"), &output.get_output().stdout).unwrap();
    let prior = ["--prior-publication", "../previous"];
    assert_eq!(server.outcome(dir, &prior)["outcome"], "existing");
    server.draft.as_mut().unwrap()["state"] = json!("closed");
    server.branch = None;
    assert_eq!(server.outcome(dir, &prior)["reason"], "closed_review");
    assert_eq!(server.posts.len(), 5);
}

#[test]
fn group_publishes_all_files_in_one_commit_and_replays_without_writes() {
    let (fixture, record) = group_fixture();
    let dir = fixture.path();
    let report: Value =
        serde_json::from_slice(&preview(dir, &record).success().get_output().stdout).unwrap();
    let mut server = Replay {
        approval: json!({"target":{"owner":"org","repository":"consumer","repository_id":7,"bot_id":11,"app_id":13,"branch":"main","rollout":{"mode":"publish"}},
            "evidence_sha256":report["preview"]["evidence_sha256"],"result_sha256":report["preview"]["result_sha256"]}),
        base: report["base_revision"].as_str().unwrap().into(),
        original: BTreeMap::new(),
        updated: BTreeMap::new(),
        branch: None,
        draft: None,
        posts: vec![],
        fault: "",
    };
    for file in [WORKFLOW, SECOND_WORKFLOW] {
        let original = fs::read_to_string(dir.join("repo").join(file)).unwrap();
        let updated = original
            .replace(&format!("@{OLD}' # v1.2.3"), &format!("@{NEW}' # v1.2.4"))
            .replace(&format!("@{OLD} # v1.2.3"), &format!("@{NEW} # v1.2.4"));
        server.updated.insert(file.into(), updated);
        server.original.insert(file.into(), original);
    }
    // Any changed base file blocks the entire group before creating blobs.
    server.original.get_mut(SECOND_WORKFLOW).unwrap().push(' ');
    server.run(dir, &[]).code(5);
    assert!(server.posts.is_empty());
    server.original.get_mut(SECOND_WORKFLOW).unwrap().pop();
    assert_eq!(server.outcome(dir, &[])["outcome"], "created");
    assert_eq!(server.outcome(dir, &[])["outcome"], "existing");
    assert_eq!(
        server.posts,
        [
            "/git/blobs",
            "/git/blobs",
            "/git/trees",
            "/git/commits",
            "/git/refs",
            "/pulls"
        ]
    );
    for (file, original) in server.original {
        assert_eq!(
            fs::read_to_string(dir.join("repo").join(file)).unwrap(),
            original
        );
    }
}
