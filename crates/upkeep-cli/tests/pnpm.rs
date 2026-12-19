//! Test real pnpm 12 workspace files with two YAML documents and nested importers.
use assert_cmd::cargo::cargo_bin_cmd;
use std::path::{Path, PathBuf};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pnpm")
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

fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[test]
fn preflight_rejects_unapproved_package_manager_lock_source()
-> Result<(), Box<dyn std::error::Error>> {
    let source = fixture();
    let temp = tempfile::tempdir()?;
    copy_tree(&source, temp.path())?;
    let check = |preparation| {
        let mut command = cargo_bin_cmd!("upkeep");
        command.current_dir(temp.path()).arg("pnpm-inventory");
        if preparation {
            command.arg("--preparation");
        }
        command.assert()
    };
    check(true).success();
    let npmrc = temp.path().join(".npmrc");
    std::fs::write(&npmrc, "minimum-release-age=1440\n")?;
    let output = check(true).success();
    let evidence: serde_json::Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert!(evidence["input_sha256"][".npmrc"].is_string());
    std::fs::write(
        &npmrc,
        "minimum-release-age=1440\nregistry=https://unapproved.invalid\n",
    )?;
    check(true).code(5).stdout("");
    std::fs::remove_file(npmrc)?;
    let lock = temp.path().join("pnpm-lock.yaml");
    let original = std::fs::read_to_string(&lock)?;
    std::fs::write(
        &lock,
        original.replacen(
            "resolution: {integrity:",
            "resolution: {tarball: https://unapproved.invalid/archive.tgz, integrity:",
            1,
        ),
    )?;
    check(false).success();
    check(true).code(5).stdout("");
    Ok(())
}

#[test]
fn skill_workspace_preflight_requires_a_capable_selected_tool()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    copy_tree(&fixture(), temp.path())?;
    let workspace = temp.path().join("pnpm-workspace.yaml");
    let original = std::fs::read_to_string(&workspace)?;
    let manager = temp.path().join("package.json");
    let manifest = std::fs::read_to_string(&manager)?;
    let check = |selected: Option<&str>| {
        let mut command = cargo_bin_cmd!("upkeep");
        command
            .current_dir(temp.path())
            .args(["pnpm-inventory", "--preparation"]);
        if let Some(version) = selected {
            command.args(["--resolver-version", version]);
        }
        command.assert()
    };
    // The pinned old tool cannot process either skill-related property safely.
    for setting in [
        "permissions: {semver: {skills: true}}",
        "skills: {dirs: [../escape]}",
    ] {
        std::fs::write(&workspace, format!("{original}\n{setting}\n"))?;
        check(None).code(5).stdout("");
        check(Some("12.30.1")).code(5).stdout("");
    }
    let settings = format!(
        "{original}\npermissions: {{semver: {{skills: [guide]}}}}\nskills: {{dirs: [../escape]}}\n"
    );
    std::fs::write(&workspace, &settings)?;
    std::fs::write(&manager, manifest.replace("12.29.0", "12.30.0"))?;
    check(None).success();
    check(Some("12.30.0")).success();
    // Discovery may precede exact tool selection for an unpinned project.
    std::fs::write(
        &manager,
        "{\"name\":\"@fixture/workspace\",\"version\":\"1.0.0\",\"private\":true}",
    )?;
    let output = check(None).success();
    check(Some("12.29.0")).code(5).stdout("");
    let actual = check(Some("12.30.1")).success();
    assert_eq!(output.get_output().stdout, actual.get_output().stdout);
    assert_eq!(std::fs::read_to_string(&workspace)?, settings);
    // An override to an unknown pnpm capability or registry still fails parsing.
    std::fs::write(
        &workspace,
        format!("{settings}overrides: {{semver: 1.0.0}}\n"),
    )?;
    check(Some("12.30.1")).failure().stdout("");
    Ok(())
}

#[test]
fn compatible_range_keeps_the_manifest_unchanged() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    copy_tree(&fixture(), temp.path())?;
    let manifest = "apps/web/package.json";
    let owner = temp.path().join(manifest);
    let ranged = std::fs::read_to_string(&owner)?.replace("2.1.2", "^2.1.0");
    std::fs::write(&owner, &ranged)?;
    let lock = temp.path().join("pnpm-lock.yaml");
    let updated = std::fs::read_to_string(&lock)?.replace("specifier: 2.1.2", "specifier: ^2.1.0");
    std::fs::write(&lock, updated)?;
    let check = |target, lock_only| {
        let mut command = cargo_bin_cmd!("upkeep");
        command.current_dir(temp.path()).args([
            "pnpm-edit",
            "--manifest",
            manifest,
            "--package",
            "ms",
            "--from",
            "2.1.2",
            "--to",
            target,
        ]);
        if lock_only {
            command.arg("--lockfile-only");
        }
        command.assert()
    };
    check("2.1.3", true).success().stdout(ranged.clone());
    check("3.0.0", true).code(5).stdout("");
    check("2.1.3", false).code(5).stdout("");
    assert_eq!(std::fs::read_to_string(owner)?, ranged);
    Ok(())
}

#[test]
fn caller_declared_group_preserves_individual_edit_contract()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let manifest = r#"{"name":"fixture","packageManager":"pnpm@12.29.0","dependencies":{"react":"19.2.0","react-dom":"19.2.0"}}"#;
    std::fs::write(temp.path().join("package.json"), manifest)?;
    std::fs::write(
        temp.path().join("pnpm-lock.yaml"),
        r#"lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      react:
        specifier: 19.2.0
        version: 19.2.0
      react-dom:
        specifier: 19.2.0
        version: 19.2.0(react@19.2.0)
packages:
  react@19.2.0:
    resolution: {integrity: sha512-tmbWg6W31tQLeB5cdIBOicJDJRR2KzXsV7uSK9iNfLWQ5bIZfxuPEHp7M8wiHyHnn0DD1i7w3Zmin0FtkrwoCQ==}
  react-dom@19.2.0:
    resolution: {integrity: sha512-UlbRu4cAiGaIewkPyiRGJk0imDN2T3JjieT6spoL2UeSf5od4n5LB/mQ4ejmxhCFT1tYe8IvaFulzynWovsEFQ==}
snapshots:
  react@19.2.0: {}
  react-dom@19.2.0(react@19.2.0): {}
"#,
    )?;
    let memberships = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(temp.path())
            .args(["pnpm-inventory", "--groups"])
            .assert()
    };
    memberships().success().stdout("{}");
    std::fs::write(
        temp.path().join("upkeep.yaml"),
        "version: 1\nupdates:\n  groups:\n    frontend-runtime:\n      ecosystem: npm\n      packages: [react, react-dom]\n      manifests: [package.json]\n",
    )?;
    let result = memberships().success();
    let groups: serde_json::Value = serde_json::from_slice(&result.get_output().stdout)?;
    assert_eq!(groups["frontend-runtime"].as_array().map(Vec::len), Some(2));
    let edit = |package, grouped| {
        let mut command = cargo_bin_cmd!("upkeep");
        command.current_dir(temp.path()).args([
            "pnpm-edit",
            "--manifest",
            "package.json",
            "--package",
            package,
            "--from",
            "19.2.0",
            "--to",
            "19.3.1",
        ]);
        if grouped {
            command.args([
                "--update-group",
                "frontend-runtime",
                "--with-package",
                "react-dom",
            ]);
        }
        command.assert()
    };
    edit("react", false)
        .success()
        .stdout(manifest.replacen("19.2.0", "19.3.1", 1));
    edit("react-dom", true).code(5).stdout("");
    edit("react", true)
        .success()
        .stdout(manifest.replace("19.2.0", "19.3.1"));
    let owner = temp.path().join("package.json");
    let lock = temp.path().join("pnpm-lock.yaml");
    let original_lock = std::fs::read_to_string(&lock)?;
    let mixed = manifest.replace(r#""react":"19.2.0""#, r#""react":"^19.2.0""#);
    std::fs::write(&owner, &mixed)?;
    std::fs::write(
        &lock,
        original_lock.replacen("specifier: 19.2.0", "specifier: ^19.2.0", 1),
    )?;
    edit("react", true)
        .success()
        .stdout(mixed.replace(r#""react-dom":"19.2.0""#, r#""react-dom":"19.3.1""#));
    edit("react", false).code(5).stdout("");
    let ranged = manifest.replace("19.2.0", "^19.2.0");
    std::fs::write(&owner, &ranged)?;
    std::fs::write(
        &lock,
        original_lock.replace("specifier: 19.2.0", "specifier: ^19.2.0"),
    )?;
    edit("react", true).success().stdout(ranged);
    let incompatible = manifest.replace(r#""react":"19.2.0""#, r#""react":"~19.2.0""#);
    std::fs::write(&owner, incompatible)?;
    std::fs::write(
        &lock,
        original_lock.replacen("specifier: 19.2.0", "specifier: ~19.2.0", 1),
    )?;
    edit("react", true).code(5).stdout("");
    Ok(())
}
