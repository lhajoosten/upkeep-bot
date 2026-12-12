//! Shared grouped-candidate contract for both native review adapters.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

pub enum State {
    Active,
    Closed,
    Foreign,
    Edited,
}

fn sha(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn expect(output: Output, expected: &str) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let observation = &value["observation"];
    assert_eq!(observation["review"]["id"], 42);
    if expected == "existing" {
        assert_eq!(observation["outcome"], "existing");
    } else {
        assert_eq!(value["publication"], "deferred");
        assert_eq!(value["reason"], expected);
        assert_eq!(observation["outcome"], "deferred");
        assert_eq!(observation["reason"], expected);
    }
}

pub fn exercise(root: &Path, report: &Value, publication: &[u8], run: impl Fn(State) -> Output) {
    assert_eq!(report["update_group"], "tools");
    fs::write(root.join("prior.json"), publication).unwrap();
    expect(run(State::Active), "existing");
    expect(run(State::Closed), "closed_review");
    assert_eq!(run(State::Edited).status.code(), Some(5));
    assert_eq!(run(State::Foreign).status.code(), Some(5));

    let mut candidate = report.clone();
    candidate["update_group"] = json!("unrelated");
    fs::write(root.join("report"), candidate.to_string()).unwrap();
    let wrong = run(State::Active);
    assert_eq!(wrong.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("scope"));

    // A regenerated patch can change identity without changing target versions.
    let patch = fs::read(root.join("patch")).unwrap();
    let alternate = [b"Updated patch envelope\n\n".as_slice(), patch.as_slice()].concat();
    candidate = report.clone();
    candidate["patch_sha256"] = json!(sha(&alternate));
    fs::write(root.join("patch"), alternate).unwrap();
    fs::write(root.join("report"), candidate.to_string()).unwrap();
    expect(run(State::Active), "changed_candidate");
    expect(run(State::Closed), "closed_review");

    // Add a package in both the manifest and lock. An active draft must still
    // block publication on the newly derived source ref.
    let mut sibling = candidate["updates"][0].clone();
    sibling["declaration"]["name"] = json!("peer");
    candidate["updates"].as_array_mut().unwrap().push(sibling);
    for (path, content) in [
        (
            "nested/package.json",
            r#"{"dependencies":{"widget":"1.0.1","peer":"1.0.1"}}"#,
        ),
        (
            "nested/package-lock.json",
            r#"{"lockfileVersion":3,"version":"1.0.1","packages":{"node_modules/peer":{"version":"1.0.1"}}}"#,
        ),
    ] {
        let bytes = format!("{content}\n");
        fs::write(root.join(path), &bytes).unwrap();
        candidate["files"][path]["after"] = json!(sha(bytes.as_bytes()));
        candidate["files"][path]["content"] = json!(bytes);
    }
    let expanded = Command::new("git")
        .current_dir(root)
        .args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "HEAD",
            "--",
            "nested",
        ])
        .output()
        .unwrap();
    assert!(expanded.status.success());
    candidate["patch_sha256"] = json!(sha(&expanded.stdout));
    fs::write(root.join("patch"), expanded.stdout).unwrap();
    fs::write(root.join("report"), candidate.to_string()).unwrap();
    expect(run(State::Active), "changed_candidate");
    assert_eq!(run(State::Edited).status.code(), Some(5));
    for path in ["nested/package.json", "nested/package-lock.json"] {
        fs::write(
            root.join(path),
            report["files"][path]["content"].as_str().unwrap(),
        )
        .unwrap();
    }
    fs::write(root.join("patch"), patch).unwrap();
    fs::write(root.join("report"), report.to_string()).unwrap();
}
