//! Exercise public npm release matching through the offline planner.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::fs;

fn release(tag: &str) -> Value {
    json!({"tag_name":tag, "draft":false, "prerelease":false,
           "html_url":format!("https://github.com/acme/widget/releases/tag/{tag}")})
}

fn notes(metadata: Value, releases: Vec<Value>, private: bool) -> Value {
    replay(metadata, json!(releases), private)
}

fn replay(metadata: Value, snapshot: Value, private: bool) -> Value {
    replay_with_model(metadata, snapshot, private, false).0
}

fn replay_with_model(
    metadata: Value,
    snapshot: Value,
    private: bool,
    enabled: bool,
) -> (Value, bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"widget":"1.0.0"}}"#,
    )
    .unwrap();
    let feed = if private {
        fs::write(
            root.join("upkeep.yaml"),
            "version: 1\nfeeds:\n  npm:\n    default: private\n",
        )
        .unwrap();
        "private:npm"
    } else {
        "npm"
    };
    fs::write(root.join("snapshot"), snapshot.to_string()).unwrap();
    let catalog = json!({(feed):{"widget":{"name":"widget","versions":{"1.0.1":metadata},"time":{"1.0.1":"2020-01-01T00:00:00Z"}}}});
    let mut command = cargo_bin_cmd!("upkeep");
    command.env_remove("UPKEEP_FOUNDRY_TOKEN");
    let result = command
        .current_dir(root)
        .args([
            "plan",
            "--format",
            "json",
            "--stdin",
            "--github-releases",
            "snapshot",
        ])
        .args(
            enabled
                .then_some([
                    "--ai-release-links",
                    "--foundry-resource",
                    "fixture",
                    "--foundry-deployment",
                    "fixture",
                ])
                .into_iter()
                .flatten(),
        )
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    let row = &report["entries"][0];
    assert_eq!(row["target"], "1.0.1");
    let attempted = String::from_utf8_lossy(&result.get_output().stderr)
        .contains("Foundry link selection unavailable");
    (row["release_notes"].clone(), attempted)
}

#[test]
fn only_unambiguous_public_releases_fill_missing_notes() {
    let mut m = json!({"repository":{"url":"git+https://github.com/acme/widget.git"}});
    let tag = release("v1.0.1");
    assert_eq!(notes(m.clone(), vec![tag.clone()], false), tag["html_url"]);
    assert_eq!(notes(m.clone(), vec![tag.clone()], true), Value::Null);
    assert_eq!(
        notes(m.clone(), vec![tag.clone(), release("1.0.1")], false),
        Value::Null
    );
    m["repository"]["directory"] = json!("packages/widget");
    assert_eq!(notes(m.clone(), vec![tag.clone()], false), Value::Null);
    let scoped = release("widget@1.0.1");
    assert_eq!(
        notes(m.clone(), vec![tag, scoped.clone()], false),
        scoped["html_url"]
    );
    m["changelog"] = json!("https://example.org/changes");
    assert_eq!(notes(m.clone(), vec![scoped], false), m["changelog"]);
}

#[test]
fn untrusted_and_mismatched_metadata_cannot_supply_a_link() {
    let m = json!({"repository":"https://github.com/acme/widget"});
    let tag = release("v1.0.1");
    for (field, value) in [
        ("draft", json!(true)),
        ("prerelease", json!(true)),
        ("tag_name", json!("v1.0.2")),
        (
            "html_url",
            json!("https://secret@github.com/acme/widget/releases/tag/v1.0.1"),
        ),
    ] {
        let mut bad = tag.clone();
        bad[field] = value;
        assert_eq!(notes(m.clone(), vec![bad], false), Value::Null);
    }
    for repo in [
        "https://github.com.evil.test/acme/widget",
        "https://secret@github.com/acme/widget",
        "https://github.com/other/widget",
    ] {
        assert_eq!(
            notes(json!({"repository":repo}), vec![tag.clone()], false),
            Value::Null
        );
    }
}

#[test]
fn scoped_offline_cache_replays_only_named_sources_and_exact_member_headings() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("evidence.json");
    let sha = "b".repeat(40);
    let source = "acme/widget/packages/widget/CHANGELOG.md";
    let recorded = json!({
        "schema_version":1, "unavailable":[], "rate_limited":false,
        "sources":{
            "other/upstream":{"commit":null,"entries":["v1.0.1"],"rejected":0},
            (source):{"commit":sha,"entries":["widget@1.0.1"],"rejected":0}
        }
    });
    fs::write(&cache, recorded.to_string()).unwrap();
    let result = cargo_bin_cmd!("upkeep")
        .args([
            "collect-releases",
            "--changelog",
            source,
            "--offline",
            "--cache",
        ])
        .arg(&cache)
        .assert()
        .success();
    let snapshot: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(snapshot["sources"].as_object().unwrap().len(), 1);
    let meta = json!({"repository":{"url":"git+https://github.com/acme/widget.git","directory":"packages/widget"}});
    assert_eq!(
        replay(meta.clone(), snapshot.clone(), false),
        format!("https://github.com/acme/widget/blob/{sha}/packages/widget/CHANGELOG.md")
    );
    assert_eq!(replay(meta.clone(), snapshot.clone(), true), Value::Null);
    let mut plain = snapshot.clone();
    plain["sources"][source]["entries"] = json!(["v1.0.1"]);
    assert_eq!(replay(meta.clone(), plain, false), Value::Null);
    let mut wrong = meta.clone();
    wrong["repository"]["directory"] = json!("packages/other");
    assert_eq!(replay(wrong, snapshot.clone(), false), Value::Null);
    let mut ambiguous = snapshot;
    ambiguous["sources"]["acme/widget"] =
        json!({"commit":null,"entries":["v1.0.1","1.0.1"],"rejected":0});
    ambiguous["sources"]["acme/widget/CHANGELOG.md"] =
        json!({"commit":sha,"entries":["1.0.1"],"rejected":0});
    assert_eq!(
        replay(
            json!({"repository":"https://github.com/acme/widget"}),
            ambiguous,
            false
        ),
        Value::Null
    );
}

#[test]
fn missing_cache_entries_are_partial_and_unsafe_input_is_not_reflected() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("evidence.json");
    fs::write(
        &cache,
        json!({"schema_version":1,"sources":{},"unavailable":[],"rate_limited":false}).to_string(),
    )
    .unwrap();
    let result = cargo_bin_cmd!("upkeep")
        .args([
            "collect-releases",
            "--repository",
            "owner/missing",
            "--offline",
            "--cache",
        ])
        .arg(&cache)
        .assert()
        .code(4);
    let snapshot: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(snapshot["unavailable"], json!(["owner/missing"]));
    let invalid = cargo_bin_cmd!("upkeep")
        .args([
            "collect-releases",
            "--repository",
            "https://secret@github.com/owner/repo",
        ])
        .assert()
        .code(4);
    assert!(invalid.get_output().stdout.is_empty());
    assert!(!String::from_utf8_lossy(&invalid.get_output().stderr).contains("secret"));
}

#[test]
fn legacy_recordings_import_offline_without_following_external_urls() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("legacy.json");
    let mut other = release("1.0.2");
    other["html_url"] = json!("https://secret@github.com/acme/widget/releases/tag/1.0.2");
    fs::write(&cache, json!([release("v1.0.1"), other]).to_string()).unwrap();
    let result = cargo_bin_cmd!("upkeep")
        .args([
            "collect-releases",
            "--repository",
            "acme/widget",
            "--offline",
            "--cache",
        ])
        .arg(&cache)
        .assert()
        .success();
    let snapshot: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(
        snapshot["sources"]["acme/widget"]["entries"],
        json!(["v1.0.1"])
    );
    assert!(!snapshot.to_string().contains("secret"));
    let meta = json!({"repository":"https://github.com/acme/widget"});
    assert_eq!(replay(meta, snapshot, false), release("v1.0.1")["html_url"]);
}

#[test]
fn legacy_github_transport_is_only_an_exact_repository_identity() {
    let tag = release("v1.0.1");
    assert_eq!(
        notes(
            json!({"repository":"git://github.com/acme/widget.git"}),
            vec![tag.clone()],
            false
        ),
        tag["html_url"]
    );
    for repo in [
        "git://github.com/acme/widget",
        "git://github.com/acme/widget.git/",
        "git://github.com/acme/widget.git?key=secret",
        "git://github.com/acme/widget.git#branch",
        "git://github.com/acme/other/../widget.git",
        "git://user@github.com/acme/widget.git",
        "git://github.com.evil/acme/widget.git",
        "git+git://github.com/acme/widget.git",
    ] {
        assert_eq!(
            notes(json!({"repository":{"url":repo}}), vec![tag.clone()], false),
            Value::Null
        );
    }
}

#[test]
fn one_alternate_changelog_is_deterministic_and_stays_with_its_member() {
    let metadata =
        json!({"repository":{"url":"git://github.com/acme/widget.git","directory":"pkg/widget"}});
    for filename in ["HISTORY.md", "History.md", "changelog.md", "CHANGELOG.md"] {
        let path = format!("acme/widget/pkg/widget/{filename}");
        let sha = "a".repeat(40);
        let mut snapshot = json!({
            "schema_version":1,"unavailable":[],"rate_limited":false,
            "sources":{(path.clone()):{"commit":sha,"entries":["widget@1.0.1","widget@1.0.10"],"lines":[8,15],"rejected":0}}
        });
        let link = format!("https://github.com/acme/widget/blob/{sha}/pkg/widget/{filename}#L8");
        assert_eq!(replay(metadata.clone(), snapshot.clone(), false), link);
        assert_eq!(upkeep_registry::review_link(&link), Some(link));
        assert_eq!(
            replay(metadata.clone(), snapshot.clone(), true),
            Value::Null
        );
        snapshot["sources"][&path]["entries"][0] = json!("1.0.1");
        assert_eq!(replay(metadata.clone(), snapshot, false), Value::Null);
    }
}

#[test]
fn only_an_opted_in_ambiguous_public_match_needs_inference() {
    let mut metadata = json!({"repository":"https://github.com/acme/widget"});
    let one = json!([release("1.0.1")]);
    let both = json!([release("v1.0.1"), release("1.0.1")]);
    let direct = one[0]["html_url"].clone();
    assert_eq!(
        replay_with_model(metadata.clone(), one, false, true),
        (direct, false)
    );
    assert_eq!(
        replay_with_model(metadata.clone(), json!([]), false, true),
        (Value::Null, false)
    );
    assert_eq!(
        replay_with_model(metadata.clone(), both.clone(), true, true),
        (Value::Null, false)
    );
    assert_eq!(
        replay_with_model(metadata.clone(), both.clone(), false, false),
        (Value::Null, false)
    );
    assert_eq!(
        replay_with_model(metadata.clone(), both.clone(), false, true),
        (Value::Null, true)
    );
    metadata["changelog"] = json!("https://example.org/changes");
    assert_eq!(
        replay_with_model(metadata.clone(), both, false, true),
        (metadata["changelog"].clone(), false)
    );
}
