//! Exercise the real HTTP boundary with immutable fixture objects and exact write bodies.
#![allow(clippy::unwrap_used)]
use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

const ROOT: &str = "/repos/example/repo";
const REF: &str = "/git/ref/heads/upkeep/state";
const TITLE: &str = "chore(deps): update widget";
const BODY: &str = "Verified dependency update";

struct Exchange {
    method: &'static str,
    path: String,
    request: Option<Value>,
    status: &'static str,
    response: String,
}

fn get(path: &str, response: Value) -> Exchange {
    Exchange {
        method: "GET",
        path: format!("{ROOT}{path}"),
        request: None,
        status: "200 OK",
        response: response.to_string(),
    }
}

fn absent() -> Exchange {
    Exchange {
        status: "404 Not Found",
        ..get(REF, json!({}))
    }
}

fn reference(head: &str) -> Exchange {
    get(
        REF,
        json!({"ref":"refs/heads/upkeep/state","object":{"sha":head}}),
    )
}

fn rules() -> Exchange {
    get(
        "/rules/branches/upkeep%2Fstate",
        json!([{"type":"creation"},{"type":"update"},{"type":"deletion"},{"type":"non_fast_forward"}]),
    )
}

fn write(method: &'static str, path: &str, request: Value, response: Value) -> Exchange {
    Exchange {
        method,
        path: format!("{ROOT}{path}"),
        request: Some(request),
        status: "200 OK",
        response: response.to_string(),
    }
}

fn serve(exchanges: Vec<Exchange>) -> (Remote, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        for exchange in exchanges {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0; 8192];
            let end = loop {
                let read = stream.read(&mut chunk).unwrap();
                assert!(read > 0);
                bytes.extend_from_slice(&chunk[..read]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let header = String::from_utf8_lossy(&bytes[..end]).into_owned();
            let length = header
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|n| n.parse::<usize>().ok())
                })
                .unwrap_or(0);
            while bytes.len() < end + length {
                let read = stream.read(&mut chunk).unwrap();
                assert!(read > 0);
                bytes.extend_from_slice(&chunk[..read]);
            }
            assert_eq!(
                header.lines().next().unwrap(),
                format!("{} {} HTTP/1.1", exchange.method, exchange.path)
            );
            if let Some(expected) = exchange.request {
                assert_eq!(
                    serde_json::from_slice::<Value>(&bytes[end..end + length]).unwrap(),
                    expected
                );
            }
            write!(
                stream,
                "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                exchange.status,
                exchange.response.len(),
                exchange.response
            )
            .unwrap();
        }
    });
    let target = serde_json::from_value(json!({
        "owner":"example","repository":"repo","repository_id":7,"bot_id":11,"branch":"main"
    }))
    .unwrap();
    (
        Remote::new(&target, Some(port)).unwrap_or_else(|e| panic!("{}", e.message)),
        server,
    )
}

fn candidate() -> Candidate {
    Candidate::workflow(
        json!({"repository":7}),
        "https://github.com/example/tool",
        "a",
        "b",
        None,
    )
    .unwrap_or_else(|e| panic!("{}", e.message))
}

fn pending(candidate: &Candidate) -> Document {
    Document {
        version: 1,
        entries: BTreeMap::from([(
            candidate.scope().into(),
            Entry {
                pending: Some(
                    candidate
                        .publication_fingerprint(TITLE, BODY)
                        .unwrap_or_else(|e| panic!("{}", e.message)),
                ),
                prior: None,
            },
        )]),
    }
}

fn tree_response(id: &str, blob: &str) -> Value {
    json!({"sha":id,"truncated":false,"tree":[{"path":FILE,"mode":"100644","type":"blob","sha":blob}]})
}

fn state_write(doc: &Document, parent: Option<&str>, tree: &str, head: &str) -> Vec<Exchange> {
    let raw = doc.encode().unwrap_or_else(|e| panic!("{}", e.message));
    let hash = git_blob(&raw);
    let parents: Vec<_> = parent.into_iter().collect();
    let mut steps = vec![
        parent.map_or_else(absent, reference),
        write(
            "POST",
            "/git/blobs",
            json!({"content":raw,"encoding":"utf-8"}),
            json!({"sha":hash}),
        ),
        write(
            "POST",
            "/git/trees",
            json!({"tree":[{"path":FILE,"mode":"100644","type":"blob","sha":hash}]}),
            json!({"sha":tree}),
        ),
        get(
            &format!("/git/trees/{tree}?recursive=1"),
            tree_response(tree, &hash),
        ),
        write(
            "POST",
            "/git/commits",
            json!({"message":"chore(upkeep): record publication state","tree":tree,"parents":parents}),
            json!({"sha":head}),
        ),
        get(
            &format!("/git/commits/{head}"),
            json!({"sha":head,"tree":{"sha":tree},"parents":parents.iter().map(|p|json!({"sha":p})).collect::<Vec<_>>()}),
        ),
    ];
    steps.push(if parent.is_some() {
        write(
            "PATCH",
            "/git/refs/heads/upkeep/state",
            json!({"sha":head,"force":false}),
            json!({}),
        )
    } else {
        write(
            "POST",
            "/git/refs",
            json!({"ref":"refs/heads/upkeep/state","sha":head}),
            json!({}),
        )
    });
    steps.push(reference(head));
    steps
}

#[test]
fn reserves_before_publication_and_persists_verified_review_as_fast_forward() {
    let candidate = candidate();
    let pending = pending(&candidate);
    let review = candidate
        .published(
            ("pull_request", "created"),
            42,
            &"a".repeat(40),
            (TITLE, BODY),
        )
        .unwrap_or_else(|e| panic!("{}", e.message));
    let confirmed = Document {
        version: 1,
        entries: BTreeMap::from([(
            candidate.scope().into(),
            Entry {
                pending: None,
                prior: Some(serde_json::from_value(review["review"].clone()).unwrap()),
            },
        )]),
    };
    let head = "b".repeat(40);
    let next = "c".repeat(40);
    let mut exchanges = vec![rules(), absent(), absent()];
    exchanges.extend(state_write(&pending, None, &"d".repeat(40), &head));
    exchanges.extend(state_write(&confirmed, Some(&head), &"e".repeat(40), &next));
    let (remote, server) = serve(exchanges);
    let mut state =
        State::load(&remote, &candidate, TITLE, BODY).unwrap_or_else(|e| panic!("{}", e.message));
    assert!(state.prior().is_none());
    state
        .reserve(&remote)
        .unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(state.head.as_deref(), Some(head.as_str()));
    state
        .complete(&remote, &review)
        .unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(state.head.as_deref(), Some(next.as_str()));
    assert_eq!(state.prior().unwrap().id, 42);
    server.join().unwrap();
}

#[test]
fn reconciliation_without_pending_state_performs_no_candidate_operations() {
    let candidate = candidate();
    let (remote, server) = serve(vec![rules(), absent()]);
    let mut state =
        State::load(&remote, &candidate, TITLE, BODY).unwrap_or_else(|e| panic!("{}", e.message));
    let target = serde_json::from_value(json!({
        "owner":"example","repository":"repo","repository_id":7,"bot_id":11,"branch":"main"
    }))
    .unwrap();
    let draft = super::super::Draft {
        candidate: &candidate,
        target: &target,
        source: &candidate.source,
        base: "base",
        title: TITLE,
        body: BODY,
        pin_input: None,
        replay: true,
        reconcile_only: true,
        refresh_review: None,
        refresh_pending: false,
    };
    let result = draft
        .reconcile_pending(&remote, &BTreeMap::new(), &mut state)
        .unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(result, json!({"outcome":"deferred", "reason":"capacity"}));
    server.join().unwrap();
}

fn read_steps(document: &Document, head: &str, tree: &str) -> Vec<Exchange> {
    let raw = document
        .encode()
        .unwrap_or_else(|e| panic!("{}", e.message));
    let hash = git_blob(&raw);
    vec![
        rules(),
        reference(head),
        get(
            &format!("/git/commits/{head}"),
            json!({"sha":head,"tree":{"sha":tree}}),
        ),
        get(
            &format!("/git/trees/{tree}?recursive=1"),
            tree_response(tree, &hash),
        ),
        Exchange {
            response: raw,
            ..get(&format!("/git/blobs/{hash}"), json!({}))
        },
    ]
}

#[test]
fn pending_intent_requires_identical_inputs_and_concurrent_head_stops_reservation() {
    let candidate = candidate();
    let document = pending(&candidate);
    let head = "b".repeat(40);
    let tree = "c".repeat(40);
    let (remote, server) = serve(read_steps(&document, &head, &tree));
    assert!(State::load(&remote, &candidate, TITLE, "different body").is_err());
    server.join().unwrap();

    let mut exchanges = read_steps(&document, &head, &tree);
    exchanges.push(reference(&"d".repeat(40)));
    let (remote, server) = serve(exchanges);
    let mut state =
        State::load(&remote, &candidate, TITLE, BODY).unwrap_or_else(|e| panic!("{}", e.message));
    assert!(state.reserve(&remote).is_err());
    server.join().unwrap();
}

#[test]
fn ambiguous_state_update_is_reconciled_only_at_its_exact_commit() {
    let commit = "a".repeat(40);
    for verified in [true, false] {
        let response_head = if verified {
            commit.clone()
        } else {
            "b".repeat(40)
        };
        let mut failed = write(
            "PATCH",
            "/git/refs/heads/upkeep/state",
            json!({"sha":commit,"force":false}),
            json!({}),
        );
        failed.status = "409 Conflict";
        let (remote, server) = serve(vec![failed, reference(&response_head)]);
        assert_eq!(update_ref(&remote, &commit, true).is_ok(), verified);
        server.join().unwrap();
    }
}

#[test]
fn identical_pending_intent_replays_without_another_state_commit() {
    let candidate = candidate();
    let document = pending(&candidate);
    let head = "b".repeat(40);
    let tree = "c".repeat(40);
    let mut exchanges = read_steps(&document, &head, &tree);
    exchanges.push(reference(&head));
    let (remote, server) = serve(exchanges);
    let mut state =
        State::load(&remote, &candidate, TITLE, BODY).unwrap_or_else(|e| panic!("{}", e.message));
    state
        .reserve(&remote)
        .unwrap_or_else(|e| panic!("{}", e.message));
    server.join().unwrap();
}

#[test]
fn missing_state_rules_prevent_any_write() {
    let candidate = candidate();
    let (remote, server) = serve(vec![get(
        "/rules/branches/upkeep%2Fstate",
        json!([{"type":"creation"},{"type":"update"},{"type":"non_fast_forward"}]),
    )]);
    assert!(State::load(&remote, &candidate, TITLE, BODY).is_err());
    server.join().unwrap();
}

#[test]
fn stale_review_needs_exact_approval_or_reserved_intent() {
    let previous = candidate();
    let head = "a".repeat(40);
    let value = previous
        .published(("pull_request", "created"), 42, &head, (TITLE, BODY))
        .unwrap_or_else(|e| panic!("{}", e.message));
    let review: Review = serde_json::from_value(value["review"].clone()).unwrap();
    let mut next = Candidate::workflow(
        json!({"repository":7}),
        "https://github.com/example/tool",
        "c",
        "b",
        None,
    )
    .unwrap_or_else(|e| panic!("{}", e.message));
    next.prior = Some(review.clone());
    let target = serde_json::from_value(json!({"owner":"example","repository":"repo","repository_id":7,"bot_id":11,"branch":"main"})).unwrap();
    let base = "b".repeat(40);
    let old_base = "c".repeat(40);
    let approval = crate::github::RefreshReview {
        id: 42,
        head: head.clone(),
    };
    for (explicit, pending, merged, same_base, allowed) in [
        (false, false, false, false, false),
        (true, false, false, false, true),
        (false, true, false, false, true),
        (true, false, true, false, false),
        (true, false, false, true, false),
    ] {
        let draft = super::super::Draft {
            candidate: &next,
            target: &target,
            source: &next.source,
            base: &base,
            title: TITLE,
            body: BODY,
            pin_input: None,
            replay: true,
            reconcile_only: false,
            refresh_review: explicit.then_some(&approval),
            refresh_pending: pending,
        };
        let detail = json!({"number":42,"title":TITLE,"body":BODY,"state":"closed","merged":merged,
            "user":{"id":11},"head":{"repo":{"id":7},"ref":review.source,"sha":head},"base":{"repo":{"id":7},"ref":"main"}});
        let mut exchanges = vec![
            get("/pulls/42", detail),
            get(
                &format!("/git/ref/heads/{}", review.source),
                json!({"ref":format!("refs/heads/{}",review.source),"object":{"sha":head}}),
            ),
        ];
        if (explicit || pending) && !merged {
            exchanges.push(get(
                &format!("/git/commits/{head}"),
                json!({"sha":head,"parents":[{"sha": if same_base { &base } else { &old_base }}]}),
            ));
        }
        let (remote, server) = serve(exchanges);
        let result = draft.prior_decision(&remote, &BTreeMap::new());
        assert_eq!(matches!(result, Ok(None)), allowed);
        server.join().unwrap();
    }
}
