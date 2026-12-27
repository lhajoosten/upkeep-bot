#![allow(clippy::unwrap_used)]
use super::*;
use std::{path::Path, process::Command};

const BRANCH: &str = "upkeep/fixed";
const OPEN: &str =
    "GET /api/v1/repos/lhajoosten/source-app-pilot/pulls?state=all&head=upkeep%2Ffixed HTTP/1.1";
const DETAIL: &str = "GET /api/v1/repos/lhajoosten/source-app-pilot/pulls/42 HTTP/1.1";

fn git(path: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(path)
        .args(args)
        .env_remove("GIT_DIR")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

fn fixture() -> (tempfile::TempDir, Git, Target, String) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    git(path, &["init", "--template=", "-b", "main"]);
    std::fs::write(path.join("package.json"), "{}\n").unwrap();
    git(path, &["add", "--", "package.json"]);
    git(
        path,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
            "commit",
            "-m",
            "base",
        ],
    );
    let mut target = crate::source::tests::target();
    target.repository = "source-app-pilot".into();
    target.base_revision = git(path, &["rev-parse", "HEAD"]);
    git(path, &["init", "--bare", "--template=", "remote.git"]);
    git(path, &["push", "remote.git", "HEAD:refs/heads/main"]);
    let transport = Git::new(
        url::Url::from_file_path(path.join("remote.git"))
            .unwrap()
            .to_string(),
        None,
        "test",
    )
    .ok()
    .unwrap();
    let changes = BTreeMap::from([(PathBuf::from("package.json"), "{\"changed\":true}\n".into())]);
    let head = transport
        .candidate("main", &target.base_revision, &changes, "Update")
        .ok()
        .unwrap();
    (temp, transport, target, head)
}

fn grant() -> InstallationGrant {
    InstallationGrant {
        token: "fixture".into(),
        binding: None,
        repos: vec![PILOT_REPO.into()],
        actions: PILOT_ACTIONS.iter().map(|value| (*value).into()).collect(),
        expires_at: Expiration::Milliseconds(jiff::Timestamp::now().as_millisecond() + 300_000),
    }
}

fn proposal() -> Proposal<'static> {
    Proposal {
        branch: BRANCH,
        title: "Update",
        body: "Evidence",
    }
}

#[test]
fn one_draft_is_observed_after_an_ambiguous_post_and_reused_without_a_second_post() {
    let (_temp, git, target, head) = fixture();
    let page = json!({"items":[{"number":42,"headSha":head}],"next":null});
    let detail = json!({"number":42,"state":"open","draft":true,"author":"upkeep-bot[app]",
        "base":"main","head":BRANCH,"headRepo":PILOT_REPO,"baseSha":target.base_revision,
        "headSha":head,"title":"Update","body":"Evidence"});
    let (origin, server) = super::super::tests::script(vec![
        (OPEN, "fixture", 200, json!({"items":[],"next":null})),
        (
            "POST /api/v1/repos/lhajoosten/source-app-pilot/pulls HTTP/1.1",
            "fixture",
            503,
            json!({}),
        ),
        (OPEN, "fixture", 200, page.clone()),
        (DETAIL, "fixture", 200, detail.clone()),
        (OPEN, "fixture", 200, page),
        (DETAIL, "fixture", 200, detail),
    ]);
    let delivery = Delivery {
        remote: &Remote::new(&origin),
        grant: &grant(),
        git: &git,
        target: &target,
        proposal: &proposal(),
        head: &head,
    };
    assert_eq!(delivery.run().ok(), Some((42, "reconciled")));
    assert_eq!(delivery.run().ok(), Some((42, "existing")));
    server.join().unwrap();
}

#[test]
fn stale_base_and_manual_ref_are_rejected_before_http() {
    let (temp, git_transport, target, head) = fixture();
    let delivery = Delivery {
        remote: &Remote::new("http://127.0.0.1:1"),
        grant: &grant(),
        git: &git_transport,
        target: &target,
        proposal: &proposal(),
        head: &head,
    };
    git(
        temp.path(),
        &["push", "remote.git", "HEAD:refs/heads/upkeep/fixed"],
    );
    assert_eq!(
        delivery.run().err().unwrap().message,
        "Source proposal ref already exists with different content"
    );
    git(
        temp.path(),
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
            "commit",
            "--allow-empty",
            "-m",
            "advance",
        ],
    );
    git(temp.path(), &["push", "remote.git", "HEAD:refs/heads/main"]);
    assert_eq!(
        delivery.run().err().unwrap().message,
        "Source base moved; no publication receipt can be issued"
    );
    assert_eq!(
        git_transport.ref_head(BRANCH).ok().flatten().as_deref(),
        Some(target.base_revision.as_str())
    );
}

#[test]
fn simultaneous_create_only_pushes_have_one_winner() {
    let (_temp, git, _target, head) = fixture();
    let wins = std::thread::scope(|scope| {
        let first = scope.spawn(|| git.push_new(BRANCH, &head).is_ok());
        let second = scope.spawn(|| git.push_new(BRANCH, &head).is_ok());
        u8::from(first.join().unwrap()) + u8::from(second.join().unwrap())
    });
    assert_eq!(wins, 1);
    assert_eq!(
        git.ref_head(BRANCH).ok().flatten().as_deref(),
        Some(head.as_str())
    );
}
