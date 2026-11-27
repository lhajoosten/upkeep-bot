//! Verify deterministic, inert Markdown for a trusted preparation report.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::fs;

#[test]
fn single_update_renders_scope_and_escapes_untrusted_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let patch = b"verified patch fixture\n";
    let hash = ring::digest::digest(&ring::digest::SHA256, patch)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    fs::write(root.join("patch"), patch).unwrap();
    let report = json!({
        "schema_version":1,"base_revision":"1".repeat(40),"patch_sha256":hash,"resolver_image":format!("sha256:{}","2".repeat(64)),
        "update_group":null,"updates":[{
            "declaration":{"ecosystem":"python","manifest":"[link](https://x)/<img>/pyproject.toml","name":"widget","group":"project","requirement":"widget==1.0.0","constraint":"==1.0.0"},
            "baseline":"1.0.0","target":"1.1.0","category":"minor","release_notes":"https://example.org/changes",
            "lockfile":"[link](https://x)/<img>/uv.lock","lockfile_only":false
        }]
    });
    fs::write(root.join("report"), report.to_string()).unwrap();
    let run = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args(["render-pr", "--report", "report", "--patch", "patch"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone()
    };
    let first = run();
    assert_eq!(first, run());
    let result: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(result["title"], "Update widget from 1.0.0 to 1.1.0");
    let body = result["body"].as_str().unwrap();
    assert!(body.contains("[Release notes](<https://example.org/changes>)"));
    assert!(body.contains("manifest and lockfile"));
    assert!(!body.contains("<img>") && !body.contains("[link]"));
    assert!(body.contains("&#60;img&#62;"));
}
