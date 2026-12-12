//! Test real pnpm 12 workspace files with two YAML documents and nested importers.
use assert_cmd::cargo::cargo_bin_cmd;
use std::path::{Path, PathBuf};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pnpm")
}

fn edit(manifest: &str, name: &str, old: &str, new: &str) -> assert_cmd::assert::Assert {
    cargo_bin_cmd!("upkeep")
        .current_dir(fixture())
        .args([
            "pnpm-edit",
            "--manifest",
            manifest,
            "--package",
            name,
            "--from",
            old,
            "--to",
            new,
        ])
        .assert()
}

#[test]
fn updates_shared_versions_without_breaking_workspace_links()
-> Result<(), Box<dyn std::error::Error>> {
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(fixture())
        .arg("pnpm-inventory")
        .assert()
        .success();
    let report: serde_json::Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert_eq!(report["manifests"].as_array().map(Vec::len), Some(4));
    let workspace = std::fs::read_to_string(fixture().join("pnpm-workspace.yaml"))?;
    for path in ["apps/web/package.json", "packages/core/package.json"] {
        edit(path, "semver", "7.7.1", "7.7.2")
            .success()
            .stdout(workspace.replace("7.7.1", "7.7.2"));
    }
    edit(
        "packages/nested/format/package.json",
        "picocolors",
        "1.1.0",
        "1.1.1",
    )
    .success()
    .stdout(workspace.replace("1.1.0", "1.1.1"));
    let web = "apps/web/package.json";
    let source = std::fs::read_to_string(fixture().join(web))?;
    edit(web, "ms", "2.1.2", "2.1.3")
        .success()
        .stdout(source.replace("2.1.2", "2.1.3"));
    edit(web, "@fixture/core", "1.0.0", "1.0.1")
        .code(5)
        .stdout("");
    edit(web, "semver", "7.7.0", "7.7.2").code(5).stdout("");
    assert_eq!(
        workspace,
        std::fs::read_to_string(fixture().join("pnpm-workspace.yaml"))?
    );
    Ok(())
}
