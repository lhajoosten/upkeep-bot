//! Exercise opt-in enrichment and deterministic fallback at the public CLI.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::fs;

#[test]
fn offline_note_preserves_the_rendered_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let patch = b"review fixture";
    let hash = ring::digest::digest(&ring::digest::SHA256, patch)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    fs::write(root.join("patch"), patch).unwrap();
    let report = json!({"schema_version":1,"base_revision":"1".repeat(40),
        "patch_sha256":hash,"resolver_image":"fixture","update_group":null,
        "updates":[{"declaration":{"ecosystem":"python","manifest":"pyproject.toml","name":"widget",
          "group":"project","requirement":"widget==1.0.0","constraint":"==1.0.0"},
          "baseline":"1.0.0","target":"2.0.0","category":"major","lockfile":"uv.lock","lockfile_only":false}]});
    fs::write(root.join("report"), report.to_string()).unwrap();
    let run = |cmd: &str, args: &[&str]| {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .env_remove("UPKEEP_FOUNDRY_TOKEN")
            .args([cmd, "--report", "report", "--patch", "patch"])
            .args(args)
            .assert()
    };
    let suggestion = run(
        "suggest-pr",
        &[
            "--resource",
            "example",
            "--deployment",
            "luna",
            "--effort",
            "medium",
        ],
    )
    .success();
    let mut note: Value = serde_json::from_slice(&suggestion.get_output().stdout).unwrap();
    assert_eq!(note, json!({"patch_sha256":hash,"question":null}));
    let preview = |args: &[&str]| -> Value {
        serde_json::from_slice(&run("render-pr", args).success().get_output().stdout).unwrap()
    };
    let default = preview(&[]);
    let with_note = ["--review-note", "note"];
    fs::write(root.join("note"), note.to_string()).unwrap();
    assert_eq!(preview(&with_note), default);
    note["question"] = json!("Which tests cover compatibility with the new major release?");
    fs::write(root.join("note"), note.to_string()).unwrap();
    let enriched = preview(&with_note);
    assert_eq!(enriched["title"], default["title"]);
    assert_eq!(
        enriched["body"],
        format!(
            "{}\n\n**AI review question**\n\n{}",
            default["body"].as_str().unwrap(),
            note["question"].as_str().unwrap()
        )
    );
    fs::write(root.join("patch"), "changed").unwrap();
    run(
        "suggest-pr",
        &["--resource", "example", "--deployment", "luna"],
    )
    .failure()
    .code(5);
}
