#![allow(clippy::unwrap_used)]
use super::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
};

pub(super) fn script(
    steps: Vec<(&'static str, &'static str, u16, Value)>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}/api/v1", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        for (request, bearer, status, body) in steps {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), request);
            let mut authorized = false;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("authorization")
                {
                    assert_eq!(value.trim(), format!("Bearer {bearer}"));
                    authorized = true;
                }
            }
            assert!(authorized);
            let body = body.to_string();
            write!(stream, "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    (origin, thread)
}

pub(super) const REPO: &str = "lhajoosten/consumer";

fn target() -> Target {
    let mut target = crate::source::tests::target();
    target.repository = "consumer".into();
    target
}

fn grant_response() -> Value {
    json!({
        "token": "fixture-grant",
        "actions": READ_ACTIONS,
        "repos": [REPO],
        "expiresAt": jiff::Timestamp::now().as_millisecond() + 300_000,
    })
}

#[test]
fn grant_scope_requires_one_picked_repo_and_exact_current_read_actions() {
    for (field, value) in [
        ("repos", json!("all")),
        ("repos", json!([REPO, "other/consumer"])),
        ("repos", json!(["other/consumer"])),
        ("actions", json!(["pulls:read", "pulls:merge"])),
        ("actions", json!(["pulls:read"])),
        ("actions", json!(["contents:read", "contents:read"])),
        ("expiresAt", json!(0)),
        (
            "expiresAt",
            json!(jiff::Timestamp::now().as_millisecond() + 7_200_000),
        ),
        ("token", json!("invalid\r\nAuthorization")),
    ] {
        let mut reply = grant_response();
        reply[field] = value;
        if let Ok(grant) = serde_json::from_value::<InstallationGrant>(reply) {
            assert!(
                grant
                    .verify(
                        &target(),
                        GrantProfile::ReadOnly,
                        false,
                        jiff::Timestamp::now()
                    )
                    .is_err(),
                "{field}"
            );
        }
    }
}

#[test]
fn source_http_errors_exclude_response_text_and_credentials() {
    for code in [302, 401, 403, 429, 500] {
        let (origin, server) = script(vec![(
            "POST /api/v1/app/installs/install_456/token HTTP/1.1",
            "tsk_fixture",
            code,
            json!({"error":"secret-canary"}),
        )]);
        let result =
            Remote::new(&origin).grant(&target(), "tsk_fixture", GrantProfile::ReadOnly, false);
        let Err(failure) = result else {
            panic!("HTTP failure accepted");
        };
        assert!(failure.message.contains(&code.to_string()));
        assert!(!failure.message.contains("secret-canary"));
        assert!(!failure.message.contains("tsk_fixture"));
        server.join().unwrap();
    }
}

fn draft() -> Value {
    json!({
        "number": 42, "state": "open", "draft": true, "author": "upkeep-bot[app]",
        "base": "main", "head": "upkeep/candidate", "headRepo": REPO,
        "headSha": "b".repeat(40), "baseSha": "a".repeat(40), "title": "Update", "body": "Evidence"
    })
}

fn proposal() -> Proposal<'static> {
    Proposal {
        branch: "upkeep/candidate",
        title: "Update",
        body: "Evidence",
    }
}

#[test]
fn app_installation_preflight_observes_exact_draft_without_repo_mutation() {
    for profile in [GrantProfile::ReadOnly, GrantProfile::DisposablePilot] {
        check_inspection_requests(profile);
    }
}

fn check_inspection_requests(profile: GrantProfile) {
    let mut response = grant_response();
    response["actions"] = json!(profile.actions());
    let target = super::super::tests::target();
    let (origin, server) = script(vec![
        (
            "POST /api/v1/app/installs/install_456/token HTTP/1.1",
            "tsk_fixture",
            201,
            response,
        ),
        (
            "GET /api/v1/repos/lhajoosten/consumer HTTP/1.1",
            "fixture-grant",
            200,
            json!({
                "id": "repo_123", "owner": "lhajoosten", "name": "consumer", "defaultBranch": "main",
                "objectFormat": "sha1", "archived": false, "viewerCanAdminister": false,
            }),
        ),
        (
            "GET /api/v1/repos/lhajoosten/consumer/pulls?state=open&head=upkeep%2Fcandidate HTTP/1.1",
            "fixture-grant",
            200,
            json!({"items": [{"number":42, "headSha":"b".repeat(40)}], "next": null}),
        ),
        (
            "GET /api/v1/repos/lhajoosten/consumer/pulls/42 HTTP/1.1",
            "fixture-grant",
            200,
            draft(),
        ),
    ]);
    let observed = Remote::new(&origin)
        .inspect_installation(&target, "tsk_fixture", profile, &proposal())
        .unwrap_or_else(|e| panic!("{}", e.message));
    assert!(
        !serde_json::to_string(&observed)
            .unwrap()
            .contains("fixture-grant")
    );
    server.join().unwrap();
    assert_eq!(observed.active_draft, Some(42));
    assert!(!observed.ref_verified);
}

#[test]
fn installation_preflight_stops_before_repository_operations_on_unexpected_grants() {
    let target = super::super::tests::target();
    for (profile, field, replacement) in [
        (GrantProfile::ReadOnly, "actions", json!(PILOT_ACTIONS)),
        (
            GrantProfile::DisposablePilot,
            "actions",
            json!(READ_ACTIONS),
        ),
        (
            GrantProfile::DisposablePilot,
            "actions",
            json!([
                "contents:read",
                "contents:write",
                "pulls:read",
                "pulls:create",
                "pulls:merge"
            ]),
        ),
        (
            GrantProfile::DisposablePilot,
            "actions",
            json!([
                "contents:read",
                "contents:write",
                "pulls:read",
                "pulls:create",
                "pulls:create"
            ]),
        ),
        (GrantProfile::DisposablePilot, "repos", json!("all")),
        (
            GrantProfile::DisposablePilot,
            "repos",
            json!([REPO, "lhajoosten/other"]),
        ),
        (GrantProfile::DisposablePilot, "expiresAt", json!(0)),
    ] {
        let mut response = grant_response();
        response["actions"] = json!(PILOT_ACTIONS);
        response[field] = replacement;
        let (origin, server) = script(vec![(
            "POST /api/v1/app/installs/install_456/token HTTP/1.1",
            "tsk_fixture",
            201,
            response,
        )]);
        let result =
            Remote::new(&origin).inspect_installation(&target, "tsk_fixture", profile, &proposal());
        let Err(failure) = result else {
            panic!("Accepted unexpected {field}");
        };
        assert!(
            failure.message.starts_with("Source installation token"),
            "{}",
            failure.message
        );
        assert!(!failure.message.contains("fixture-grant"));
        server.join().unwrap();
    }
}

#[test]
fn draft_author_must_match_the_pinned_app_exactly() {
    let mut target = super::super::tests::target();
    target.app_slug = "canary-1".into();
    let summary = PullSummary {
        number: 42,
        head_sha: "b".repeat(40),
    };
    let mut pull: Pull = serde_json::from_value(draft()).unwrap();
    for actor in [
        "upkeep-bot[app]",
        "canary-1",
        "canary-1[bot]",
        "Canary-1[app]",
        "canary-1[app]",
    ] {
        pull.author = actor.into();
        assert_eq!(
            verify_pull(&pull, &summary, &target, &proposal()).is_ok(),
            actor == "canary-1[app]"
        );
    }
}

#[test]
fn changed_or_foreign_drafts_fail_closed() {
    let target = super::super::tests::target();
    let summary = PullSummary {
        number: 42,
        head_sha: "b".repeat(40),
    };
    for (field, value) in [
        ("mergedAt", json!(123)),
        ("mergeCommitSha", json!("a".repeat(40))),
        ("state", json!("merged")),
        ("draft", json!(false)),
        ("author", json!("human")),
        ("headRepo", json!("fork/consumer")),
        ("head", json!("other")),
        ("base", json!("release")),
        ("baseSha", json!("c".repeat(40))),
        ("headSha", json!("c".repeat(40))),
        ("state", json!("closed")),
        ("body", json!("manual edit")),
        ("title", json!("manual edit")),
    ] {
        let mut pull = draft();
        pull[field] = value;
        assert!(
            verify_pull(
                &serde_json::from_value(pull).unwrap(),
                &summary,
                &target,
                &proposal()
            )
            .is_err(),
            "{field}"
        );
    }
}

#[test]
fn all_scope_requires_explicit_target_and_exact_runner_identity() {
    let mut target = target();
    target.allow_all_repos = true;
    let now = jiff::Timestamp::now();
    let mut response = grant_response();
    response["actions"] = json!(PILOT_ACTIONS);
    response["repos"] = json!("all");
    let mut grant: InstallationGrant = serde_json::from_value(response).unwrap();
    grant.bound_repository = target.full_name();
    grant.binding = None;
    assert!(
        grant
            .verify(&target, GrantProfile::DisposablePilot, true, now)
            .is_ok()
    );
    assert!(
        grant
            .verify(&target, GrantProfile::DisposablePilot, false, now)
            .is_err()
    );
    let mut no_opt_in = crate::source::tests::target();
    no_opt_in.repository = "consumer".into();
    no_opt_in.allow_all_repos = false;
    assert!(
        grant
            .verify(&no_opt_in, GrantProfile::DisposablePilot, true, now)
            .is_err()
    );

    let runner = |app: &str, owner: &str, repo: &str, id: &str, install: &str| {
        runner_binding_matches(
            &target,
            true,
            &RunnerBinding {
                app,
                owner,
                repository: repo,
                repository_id: id,
                installation_id: install,
            },
        )
    };
    assert!(runner(
        "upkeep-bot",
        "lhajoosten",
        "consumer",
        "repo_123",
        "install_456"
    ));
    for (app, owner, repo, id, install) in [
        (
            "other-app",
            "lhajoosten",
            "consumer",
            "repo_123",
            "install_456",
        ),
        (
            "upkeep-bot",
            "other-owner",
            "consumer",
            "repo_123",
            "install_456",
        ),
        (
            "upkeep-bot",
            "lhajoosten",
            "other-repo",
            "repo_123",
            "install_456",
        ),
        (
            "upkeep-bot",
            "lhajoosten",
            "consumer",
            "other-id",
            "install_456",
        ),
        (
            "upkeep-bot",
            "lhajoosten",
            "consumer",
            "repo_123",
            "other-install",
        ),
    ] {
        assert!(!runner(app, owner, repo, id, install));
    }
    grant.actions.push("contents:admin".into());
    assert!(
        grant
            .verify(&target, GrantProfile::DisposablePilot, true, now)
            .is_err()
    );
    grant.actions.pop();
    grant.repos = RepositoryScope::Picked(vec!["lhajoosten/other".into(), REPO.into()]);
    assert!(
        grant
            .verify(&target, GrantProfile::DisposablePilot, true, now)
            .is_err()
    );
}

#[test]
fn inspection_routes_all_scope_to_the_bound_target() {
    let mut target = target();
    target.allow_all_repos = true;
    let mut response = grant_response();
    response["actions"] = json!(PILOT_ACTIONS);
    response["repos"] = json!("all");
    let mut grant: InstallationGrant = serde_json::from_value(response).unwrap();
    grant.bound_repository = target.full_name();
    grant.binding = None;
    let (origin, server) = script(vec![(
        "GET /api/v1/repos/lhajoosten/consumer HTTP/1.1",
        "fixture-grant",
        200,
        json!({"id":"selected"}),
    )]);
    let response: Value = Remote::new(&origin)
        .get(&grant, RepositoryRead::Metadata)
        .ok()
        .unwrap();
    assert_eq!(response["id"], "selected");
    server.join().unwrap();
}

#[test]
fn exact_target_metadata_must_be_private_for_publication() {
    let target = target();
    let private: Repository = serde_json::from_value(json!({
        "id":target.repository_id, "owner":target.owner, "name":target.repository,
        "defaultBranch":target.branch, "objectFormat":"sha1", "archived":false,
        "viewerCanAdminister":false, "visibility":"private"
    }))
    .unwrap();
    assert!(private.verify_private(&target).is_ok());
    let public: Repository = serde_json::from_value(json!({
        "id":target.repository_id, "owner":target.owner, "name":target.repository,
        "defaultBranch":target.branch, "objectFormat":"sha1", "archived":false,
        "viewerCanAdminister":false, "visibility":"public"
    }))
    .unwrap();
    assert!(public.verify_private(&target).is_err());
    let mut wrong = target;
    wrong.owner = "other-owner".into();
    assert!(private.verify_private(&wrong).is_err());
}

#[test]
fn picked_multi_repository_pilot_requires_the_exact_operator_list() {
    let target = target();
    let now = jiff::Timestamp::now();
    let mut response = grant_response();
    response["actions"] = json!(PILOT_ACTIONS);
    response["repos"] = json!([REPO, "lhajoosten/other"]);
    let mut grant: InstallationGrant = serde_json::from_value(response).unwrap();
    grant.binding = Some(PickedBinding {
        target: REPO.into(),
        approved: format!("{REPO},lhajoosten/other"),
    });
    assert!(
        grant
            .verify(&target, GrantProfile::DisposablePilot, false, now)
            .is_ok()
    );
    grant.binding.as_mut().unwrap().approved = format!("{REPO},lhajoosten/wrong");
    assert!(
        grant
            .verify(&target, GrantProfile::DisposablePilot, false, now)
            .is_err()
    );
    assert!(
        grant
            .verify(&target, GrantProfile::ReadOnly, false, now)
            .is_err()
    );
}
