//! Cross-manager ownership is opt-in and must never imply update authorization.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn summary(root: &Path, code: i32) -> Value {
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .arg("repository-inventory")
        .assert()
        .code(code);
    serde_json::from_slice(&output.get_output().stdout).unwrap()
}

#[test]
fn dedicated_owners_are_counted_once() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pnpm = summary(&root.join("tests/pnpm"), 0);
    assert_eq!(pnpm["projects"].as_array().unwrap().len(), 1);
    assert_eq!(pnpm["projects"][0]["declarations"], 6);
    assert_eq!(pnpm["selection_ran"], false);
    let cargo = summary(&root, 0);
    assert_eq!(cargo["projects"][0]["lockfile"], "Cargo.lock");
    assert_eq!(cargo, summary(&root, 0));
}
#[test]
fn partial_mixed_tree_exposes_exclusions_and_lock_owners() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for path in ["web", "api", "excluded", "rust"] {
        fs::create_dir(root.join(path)).unwrap();
    }
    fs::write(
        root.join("upkeep.yaml"),
        "version: 1\nexclude_paths: [excluded]\n",
    )
    .unwrap();
    fs::write(root.join("web/package.json"), "{}").unwrap();
    fs::write(root.join("excluded/package.json"), "{").unwrap();
    fs::write(root.join("rust/Cargo.toml"), "invalid").unwrap();
    for file in ["pyproject.toml", "uv.lock"] {
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/inventory/uv")
                .join(file),
            root.join("api").join(file),
        )
        .unwrap();
    }
    let r = summary(root, 4);
    assert_eq!(r["complete"], false);
    assert_eq!(r["excluded_paths"], json!(["excluded"]));
    assert_eq!(r["diagnostics"].as_array().unwrap().len(), 2);
    assert_eq!(r["input_sha256"]["api/uv.lock"].as_str().unwrap().len(), 64);
    fs::write(root.join("web/pnpm-lock.yaml"), "invalid").unwrap();
    fs::write(root.join("rust/Cargo.lock"), "invalid").unwrap();
    let partial = summary(root, 4);
    assert_eq!(partial["projects"].as_array().unwrap().len(), 1);
    assert_eq!(partial["projects"][0]["manager"], "uv");
}
#[cfg(unix)]
#[test]
fn symlinked_lock_is_partial() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("/nonexistent", dir.path().join("Cargo.lock")).unwrap();
    assert_eq!(summary(dir.path(), 4)["complete"], false);
}
#[test]
fn workspace_budget_and_duplicate_owners_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("member")).unwrap();
    fs::write(root.join("Cargo.toml"), "[workspace]\nmembers=['member']").unwrap();
    fs::write(
        root.join("member/Cargo.toml"),
        "[package]\nname='demo'\nversion='1.0.0'",
    )
    .unwrap();
    for lock in ["Cargo.lock", "member/Cargo.lock"] {
        fs::write(
            root.join(lock),
            "version=4\n[[package]]\nname='demo'\nversion='1.0.0'",
        )
        .unwrap();
    }
    assert!(
        summary(root, 4)["diagnostics"]
            .to_string()
            .contains("overlapping")
    );
    for i in 0..33 {
        let p = root.join(i.to_string());
        fs::create_dir(&p).unwrap();
        fs::write(p.join("pnpm-lock.yaml"), "invalid").unwrap();
    }
    assert!(
        summary(root, 4)["diagnostics"]
            .to_string()
            .contains("limit")
    );
}
