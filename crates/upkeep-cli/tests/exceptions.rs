//! Verify exception precedence and the release selected when a newer release is blocked.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::fs;

#[test]
fn scoped_block_preserves_eligible_fallback_and_expires_at_the_run_clock() {
    let dir = tempfile::tempdir().unwrap();
    let config = r#"
version: 1
exceptions:
  regression:
    ecosystem: npm
    package: widget
    manifest: app/package.json
    block: ">=1.0.2 <2"
    reason: Regression in our adapter
    expires: "2025-01-02T00:00:00Z"
updates:
  groups:
    tools:
      ecosystem: npm
      packages: ["*"]
"#;
    fs::write(dir.path().join("upkeep.yaml"), config).unwrap();
    for sub in ["app", "other"] {
        let project = dir.path().join(sub);
        fs::create_dir(&project).unwrap();
        let owner = json!({"dependencies":{"widget":"1.0.0"}});
        fs::write(project.join("package.json"), owner.to_string()).unwrap();
        let lock = json!({"lockfileVersion":3,"packages":{"":owner,"node_modules/widget":{"version":"1.0.0"}}});
        fs::write(project.join("package-lock.json"), lock.to_string()).unwrap();
    }
    let catalog = json!({"npm":{"widget":{"name":"widget","versions":{"1.0.1":{},"1.0.2":{},"2.0.0":{}},"time":{"1.0.1":"2024-01-01T00:00:00Z","1.0.2":"2024-01-01T00:00:00Z","2.0.0":"2024-01-01T00:00:00Z"}}}});
    let run = |at: &str| {
        let out = cargo_bin_cmd!("upkeep")
            .current_dir(dir.path())
            .args(["plan", "--stdin", "--format", "json", "--as-of", at])
            .write_stdin(catalog.to_string())
            .assert()
            .success();
        serde_json::from_slice::<Value>(&out.get_output().stdout).unwrap()
    };
    let before = run("2025-01-01T23:59:59Z");
    let rows = before["entries"].as_array().unwrap();
    let row = |path: &str, target: &str| {
        rows.iter()
            .find(|r| r["declaration"]["manifest"] == path && r["target"] == target)
            .unwrap()
    };
    let blocked = row("app/package.json", "1.0.2");
    assert_eq!(blocked["policy"], "skip");
    assert_eq!(
        blocked["exceptions"][0]["reason"],
        "Regression in our adapter"
    );
    assert_eq!(blocked["matched_groups"], json!([]));
    assert_eq!(
        row("app/package.json", "1.0.1")["matched_groups"],
        json!(["tools"])
    );
    assert_eq!(row("other/package.json", "1.0.2")["policy"], "propose");
    let at = run("2025-01-02T00:00:00Z");
    let newly_eligible = at["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["target"] == "1.0.2" && r["declaration"]["manifest"] == "app/package.json")
        .unwrap();
    assert_eq!(newly_eligible["exceptions"][0]["active"], false);
    assert_eq!(newly_eligible["matched_groups"], json!(["tools"]));
}
