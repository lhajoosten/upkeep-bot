#![allow(clippy::unwrap_used)]
use super::*;
use std::{path::Path, process::Command};

const BRANCH: &str = "upkeep/fixed";
const OPEN: &str =
    "GET /api/v1/repos/lhajoosten/consumer/pulls?state=all&head=upkeep%2Ffixed HTTP/1.1";
const DETAIL: &str = "GET /api/v1/repos/lhajoosten/consumer/pulls/42 HTTP/1.1";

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
    target.repository = "consumer".into();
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
        bound_repository: super::super::tests::REPO.into(),
        binding: None,
        repos: RepositoryScope::Picked(vec![super::super::tests::REPO.into()]),
        actions: DRAFT_ACTIONS.iter().map(|value| (*value).into()).collect(),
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
    for slug in ["upkeep-bot", "canary-1"] {
        reconcile_as(slug);
    }
}

fn reconcile_as(slug: &str) {
    let (_temp, git, mut target, head) = fixture();
    target.app_slug = slug.into();
    let page = json!({"items":[{"number":42,"headSha":head}],"next":null});
    let detail = json!({"number":42,"state":"open","draft":true,"author":format!("{slug}[app]"),
        "base":"main","head":BRANCH,"headRepo":super::super::tests::REPO,"baseSha":target.base_revision,
        "headSha":head,"title":"Update","body":"Evidence"});
    let checks = (
        "GET /api/v1/repos/lhajoosten/consumer/pulls/42/checks HTTP/1.1",
        "fixture",
        200,
        json!({"base":"main","headSha":head,"rules":{"requirePull":true},"checks":[]}),
    );
    let (origin, server) = super::super::tests::script(vec![
        (OPEN, "fixture", 200, json!({"items":[],"next":"second"})),
        (
            "GET /api/v1/repos/lhajoosten/consumer/pulls?state=all&head=upkeep%2Ffixed&cursor=second HTTP/1.1",
            "fixture",
            200,
            json!({"items":[],"next":null}),
        ),
        rule(true),
        rule(true),
        (
            "POST /api/v1/repos/lhajoosten/consumer/pulls HTTP/1.1",
            "fixture",
            503,
            json!({}),
        ),
        (OPEN, "fixture", 200, page.clone()),
        (DETAIL, "fixture", 200, detail.clone()),
        checks.clone(),
        (OPEN, "fixture", 200, page),
        (DETAIL, "fixture", 200, detail),
        checks,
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
    assert!(delivery.replay(42, &"e".repeat(40)).is_err());
    assert_eq!(delivery.replay(42, &head).ok(), Some((42, "existing")));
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
        "Source proposal ref already exists with different content; conditional same-draft refresh unsupported"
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

fn rule(required: bool) -> (&'static str, &'static str, u16, Value) {
    (
        "GET /api/v1/repos/lhajoosten/consumer/ci/rules HTTP/1.1",
        "fixture",
        200,
        json!([{"pattern":"main","requirePull":required}]),
    )
}

#[test]
fn protection_drift_stops_before_the_next_write() {
    for claimed in [false, true] {
        let (_temp, git, target, head) = fixture();
        let mut steps = vec![(OPEN, "fixture", 200, json!({"items":[],"next":null}))];
        if claimed {
            steps.push(rule(true));
        }
        steps.push(rule(false));
        let (origin, server) = super::super::tests::script(steps);
        let delivery = Delivery {
            remote: &Remote::new(&origin),
            grant: &grant(),
            git: &git,
            target: &target,
            proposal: &proposal(),
            head: &head,
        };
        assert!(
            delivery
                .run()
                .err()
                .is_some_and(|e| e.message.contains("protected target"))
        );
        assert_eq!(git.ref_head(BRANCH).ok(), Some(claimed.then_some(head)));
        assert_eq!(git.ref_head("main").ok(), Some(Some(target.base_revision)));
        server.join().unwrap();
    }
}

#[test]
fn orphaned_ref_and_lost_response_cannot_trigger_a_second_create() {
    let (_temp, git, target, head) = fixture();
    let empty = (OPEN, "fixture", 200, json!({"items":[],"next":null}));
    let mut steps = vec![
        empty.clone(),
        rule(true),
        rule(true),
        (
            "POST /api/v1/repos/lhajoosten/consumer/pulls HTTP/1.1",
            "fixture",
            503,
            json!({}),
        ),
    ];
    steps.extend(vec![empty; 6]);
    let (origin, server) = super::super::tests::script(steps);
    let delivery = Delivery {
        remote: &Remote::new(&origin),
        grant: &grant(),
        git: &git,
        target: &target,
        proposal: &proposal(),
        head: &head,
    };
    assert!(
        delivery
            .run()
            .err()
            .is_some_and(|e| e.message.contains("creation is unconfirmed"))
    );
    assert!(
        delivery
            .run()
            .err()
            .is_some_and(|e| e.message.contains("no create retry"))
    );
    assert_eq!(git.ref_head(BRANCH).ok(), Some(Some(head)));
    server.join().unwrap();
}

#[test]
fn scope_and_check_evidence_are_exact() {
    let mut token = grant();
    let now = jiff::Timestamp::now();
    assert!(
        token
            .verify(
                &crate::source::tests::target(),
                GrantProfile::Draft,
                false,
                now
            )
            .is_ok()
    );
    let rejected = |t: &InstallationGrant| {
        t.verify(
            &crate::source::tests::target(),
            GrantProfile::Draft,
            false,
            now,
        )
        .is_err()
    };
    let mut other = grant();
    other.actions[0] = other.actions[1].clone();
    assert!(rejected(&other));
    let mut other = grant();
    other.actions.pop();
    assert!(rejected(&other));
    let mut other = grant();
    other.repos = RepositoryScope::Picked(vec![
        super::super::tests::REPO.into(),
        "example/other".into(),
    ]);
    assert!(rejected(&other));
    let mut other = grant();
    other.expires_at = Expiration::Milliseconds(now.as_millisecond());
    assert!(rejected(&other));
    token.actions.push("surfaces:write".into());
    assert!(
        token
            .verify(
                &crate::source::tests::target(),
                GrantProfile::Draft,
                false,
                now
            )
            .is_ok()
    );
    token.actions.push("contents:admin".into());
    assert!(
        token
            .verify(
                &crate::source::tests::target(),
                GrantProfile::Draft,
                false,
                now
            )
            .is_err()
    );
    let mut snapshot = CheckSnapshot {
        head_sha: "b".repeat(40),
        base: "main".into(),
        rules: CheckRules { require_pull: true },
        checks: vec![],
    };
    assert!(snapshot.verify("main", &"a".repeat(40)).is_err());
    assert!(snapshot.verify("other", &"b".repeat(40)).is_err());
    for name in ["scan", "scan", " "] {
        snapshot.checks.push(Check {
            name: name.into(),
            state: "pending".into(),
        });
        assert_eq!(
            snapshot.verify("main", &"b".repeat(40)).is_ok(),
            snapshot.checks.len() == 1
        );
    }
}
