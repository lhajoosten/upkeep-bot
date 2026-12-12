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
    fs::write(root.join("snapshot"), json!(releases).to_string()).unwrap();
    let catalog = json!({(feed):{"widget":{"name":"widget","versions":{"1.0.1":metadata},"time":{"1.0.1":"2020-01-01T00:00:00Z"}}}});
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args([
            "plan",
            "--format",
            "json",
            "--stdin",
            "--github-releases",
            "snapshot",
        ])
        .write_stdin(catalog.to_string())
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    let row = &report["entries"][0];
    assert_eq!(row["target"], "1.0.1");
    row["release_notes"].clone()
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
