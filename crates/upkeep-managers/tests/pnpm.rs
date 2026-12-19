//! Offline pnpm workspace inventory contracts.
#![allow(clippy::unwrap_used)]

use std::fs;
use tempfile::TempDir;
use upkeep_managers::{PnpmError, pnpm_inventory};

const WORKSPACE: &str = r#"
packages: ['apps/*', 'packages/**', '!packages/ignored/**']
catalog: {utility: '^1.0.0'}
catalogs:
  tools: {helper: '2.0.0'}
"#;
const LOCK: &str = r#"
lockfileVersion: '9.0'
catalogs:
  default:
    utility: {specifier: '^1.0.0', version: 1.1.0}
  tools:
    helper: {specifier: 2.0.0, version: 2.0.0}
importers:
  .:
    devDependencies:
      utility: {specifier: 'catalog:', version: 1.1.0}
  apps/web:
    dependencies:
      utility: {specifier: 'catalog:', version: 1.1.0}
      '@test/core': {specifier: 'workspace:^1.0.0', version: 'link:../../packages/nested/core'}
  packages/nested/core:
    optionalDependencies:
      helper: {specifier: 'catalog:tools', version: 2.0.0}
      utility: {specifier: '~1.1.0', version: 1.1.0}
packages:
  utility@1.1.0: {resolution: {integrity: sha512-YQ==}}
  helper@2.0.0: {resolution: {integrity: sha512-Yg==}}
snapshots:
  utility@1.1.0: {}
  helper@2.0.0: {}
"#;
const MEMBER: &str = "packages/nested/core/package.json";

fn fixture() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, body) in [
        ("pnpm-workspace.yaml", WORKSPACE),
        ("pnpm-lock.yaml", LOCK),
        (
            "package.json",
            r#"{"devDependencies":{"utility":"catalog:"}}"#,
        ),
        (
            "apps/web/package.json",
            r#"{"name":"web","dependencies":{"utility":"catalog:","@test/core":"workspace:^1.0.0"}}"#,
        ),
        (
            MEMBER,
            r#"{"name":"@test/core","version":"1.0.2","optionalDependencies":{"helper":"catalog:tools","utility":"~1.1.0"}}"#,
        ),
        ("apps/web/scratch/package.json", "ignored"),
        ("packages/ignored/a/package.json", "ignored"),
        ("node_modules/demo/package.json", "ignored"),
    ] {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    dir
}

#[test]
fn shared_and_named_catalogs_direct_ranges_and_local_links_are_distinct() {
    let dir = fixture();
    let inv = pnpm_inventory(dir.path()).unwrap();
    assert_eq!(
        inv.manifests,
        ["apps/web/package.json", "package.json", MEMBER]
    );
    assert_eq!(inv.input_sha256.len(), 5);
    assert!(inv.input_sha256.values().all(|hash| hash.len() == 64));
    let deps = &inv.dependencies;
    assert_eq!(deps.len(), 5);
    assert_eq!(
        deps.iter()
            .filter(|d| d.catalog.as_deref() == Some("default")
                && d.constraint == "^1.0.0"
                && d.version == "1.1.0")
            .count(),
        2
    );
    assert_eq!(deps[1].workspace.as_deref(), Some(MEMBER));
    assert_eq!(deps[1].version, "1.0.2");
    assert_eq!(deps[3].catalog.as_deref(), Some("tools"));
    assert_eq!(deps[4].requirement, "~1.1.0");
    assert!(deps[4].catalog.is_none());
    assert_eq!(
        serde_json::to_value(&inv).unwrap(),
        serde_json::to_value(pnpm_inventory(dir.path()).unwrap()).unwrap()
    );
}

#[test]
fn accepts_only_a_package_manager_lock_as_an_additional_document() {
    let dir = fixture();
    let path = dir.path().join("pnpm-lock.yaml");
    let prefix = "lockfileVersion: '9.0'\nimporters:\n  .:\n    packageManagerDependencies:\n      pnpm: {specifier: 12.29.0, version: 12.29.0}\n";
    fs::write(&path, format!("---\n{prefix}---\n{LOCK}")).unwrap();
    pnpm_inventory(dir.path()).unwrap();
    fs::write(path, format!("{LOCK}---\n{LOCK}")).unwrap();
    assert_eq!(pnpm_inventory(dir.path()).unwrap_err(), PnpmError::Lock);
}

#[test]
fn rejects_stale_and_ambiguous_importers_catalogs_and_links() {
    let dir = fixture();
    for (before, after) in [
        ("9.0", "8.0"),
        ("integrity: sha512-YQ==", "tarball: 'file:../../outside'"),
        (
            "integrity: sha512-YQ==",
            "integrity: sha512-YQ==, tarball: 'https://other.invalid'",
        ),
        ("apps/web:", "apps/stale:"),
        ("  .:", "  extra: {}\n  .:"),
        ("  .:", "  .: {}\n  .:"),
        ("tools:", "other:"),
        ("specifier: '^1.0.0'", "specifier: '^2.0.0'"),
        ("version: 1.1.0", "version: 1.2.0"),
        ("link:../../packages/nested/core", "link:../../../outside"),
        ("link:../../packages/nested/core", "link:../../apps/web"),
        ("version: 2.0.0", "version: 3.0.0"),
        ("helper@2.0.0:", "helper@1.0.0:"),
        ("specifier: '~1.1.0'", "specifier: '~1.1.1'"),
        ("optionalDependencies:", "dependencies:"),
    ] {
        fs::write(
            dir.path().join("pnpm-lock.yaml"),
            LOCK.replacen(before, after, 1),
        )
        .unwrap();
        assert!(pnpm_inventory(dir.path()).is_err(), "{after}");
    }
}

#[test]
fn rejects_unsafe_workspace_and_duplicate_manifest_data() {
    let dir = fixture();
    let workspace = dir.path().join("pnpm-workspace.yaml");
    for invalid in [
        WORKSPACE.replace("packages/**", "../packages/**"),
        WORKSPACE.replace("apps/*", "apps/{web,test}"),
        WORKSPACE.replace("catalogs:", "catalogs:\n  default: {}"),
        WORKSPACE.replace("catalogs:", "catalog: {}\ncatalogs:"),
        WORKSPACE.replace("catalogs:", "catalogs:\n  bad: !!secret value"),
        WORKSPACE.replace("catalogs:", "catalogs:\n  a: &a {}\n  b: *a"),
        WORKSPACE.replace("utility:", "missing:"),
        WORKSPACE.replace("utility:", "unused: '1.2.3 garbage', utility:"),
    ] {
        fs::write(&workspace, invalid).unwrap();
        assert!(pnpm_inventory(dir.path()).is_err());
    }
    fs::write(&workspace, WORKSPACE).unwrap();
    for body in [
        r#"{"name":"web","devDependencies":{"utility":"catalog:"}}"#,
        r#"{"devDependencies":{"utility":"invalid","utility":"catalog:"}}"#,
        r#"{"devDependencies":{},"devDependencies":{"utility":"catalog:"}}"#,
        r#"{"devDependencies":{"utility":"catalog:"},"overrides":{}}"#,
        r#"{"devDependencies":{"utility":"https://cred@example.invalid"}}"#,
    ] {
        fs::write(dir.path().join("package.json"), body).unwrap();
        assert!(
            !pnpm_inventory(dir.path())
                .unwrap_err()
                .to_string()
                .contains("cred")
        );
    }
}

#[cfg(unix)]
#[test]
fn selected_symlinks_are_never_inventory_inputs() {
    for name in ["pnpm-workspace.yaml", "pnpm-lock.yaml", MEMBER] {
        let dir = fixture();
        let path = dir.path().join(name);
        let target = dir.path().join("target-file");
        fs::rename(&path, &target).unwrap();
        std::os::unix::fs::symlink(target, path).unwrap();
        assert_eq!(
            pnpm_inventory(dir.path()).unwrap_err(),
            PnpmError::Discovery
        );
    }
}

#[test]
fn rejects_stale_resolutions_even_when_the_importer_specifier_matches() {
    let dir = fixture();
    let lock = dir.path().join("pnpm-lock.yaml");
    for stale in [
        LOCK.replace("1.1.0", "2.1.0"),
        LOCK.replace("2.0.0", "2.0.1"),
        LOCK.replace("utility@1.1.0: {}", "utility@1.1.1: {}"),
    ] {
        fs::write(&lock, stale).unwrap();
        assert_eq!(pnpm_inventory(dir.path()).unwrap_err(), PnpmError::Lock);
    }
    fs::write(lock, LOCK).unwrap();
    let core = dir.path().join(MEMBER);
    let text = fs::read_to_string(&core).unwrap();
    fs::write(core, text.replace("1.0.2", "2.0.0")).unwrap();
    assert_eq!(pnpm_inventory(dir.path()).unwrap_err(), PnpmError::Link);
}

#[test]
fn peer_suffixes_require_matching_packages_and_snapshot_identity() {
    let dir = fixture();
    let path = dir.path().join("pnpm-lock.yaml");
    let peer = LOCK
        .replace(
            "specifier: '~1.1.0', version: 1.1.0",
            "specifier: '~1.1.0', version: 1.1.0(helper@2.0.0)",
        )
        .replace(
            "snapshots:",
            "snapshots:\n  utility@1.1.0(helper@2.0.0): {}",
        );
    fs::write(&path, &peer).unwrap();
    assert_eq!(
        pnpm_inventory(dir.path()).unwrap().dependencies[4].version,
        "1.1.0"
    );
    let nested = peer.replace("(helper@2.0.0)", "(helper@2.0.0(utility@1.1.0))");
    fs::write(&path, &nested).unwrap();
    assert_eq!(
        pnpm_inventory(dir.path()).unwrap().dependencies[4].version,
        "1.1.0"
    );
    fs::write(&path, nested.replace("utility@1.1.0))", "utility@1.9.9))")).unwrap();
    assert_eq!(pnpm_inventory(dir.path()).unwrap_err(), PnpmError::Lock);
    for invalid in ["(helper@2.0.1)", "(file:outside)", "(helper@2.0.0"] {
        fs::write(&path, peer.replace("(helper@2.0.0)", invalid)).unwrap();
        assert_eq!(pnpm_inventory(dir.path()).unwrap_err(), PnpmError::Lock);
    }
}

#[test]
fn required_files_are_bounded_and_missing_members_fail_closed() {
    let dir = fixture();
    fs::rename(dir.path().join(MEMBER), dir.path().join("backup")).unwrap();
    assert_eq!(pnpm_inventory(dir.path()).unwrap_err(), PnpmError::Lock);
    fs::write(dir.path().join("pnpm-lock.yaml"), " ".repeat(1_048_577)).unwrap();
    assert_eq!(
        pnpm_inventory(dir.path()).unwrap_err(),
        PnpmError::Discovery
    );
}

#[test]
fn standalone_pnpm_requires_one_root_importer_without_competing_lockfiles() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"dependencies":{"utility":"1.1.0"}}"#,
    )
    .unwrap();
    let lock = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      utility: {specifier: 1.1.0, version: 1.1.0}\npackages:\n  utility@1.1.0: {resolution: {integrity: sha512-YQ==}}\nsnapshots:\n  utility@1.1.0: {}\n";
    fs::write(dir.path().join("pnpm-lock.yaml"), lock).unwrap();
    let report = pnpm_inventory(dir.path()).unwrap();
    assert_eq!(report.manifests, ["package.json"]);
    assert_eq!(report.input_sha256.len(), 2);
    assert_eq!(report.dependencies[0].version, "1.1.0");
    fs::write(dir.path().join("package-lock.json"), "{}").unwrap();
    assert_eq!(pnpm_inventory(dir.path()).unwrap_err(), PnpmError::Lock);
    fs::remove_file(dir.path().join("package-lock.json")).unwrap();
    fs::write(
        dir.path().join("pnpm-lock.yaml"),
        lock.replace("packages:", "  nested: {}\npackages:"),
    )
    .unwrap();
    assert_eq!(pnpm_inventory(dir.path()).unwrap_err(), PnpmError::Lock);
}

#[test]
fn workspace_settings_preserve_inventory_and_restrict_skill_linking_preparation() {
    let dir = fixture();
    let settings = "engineStrict: true\nsaveExact: true\nallowBuilds:\n  esbuild: false\nminimumReleaseAgeExclude:\n  - utility@1.1.0\n";
    fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        format!("{WORKSPACE}\n{settings}"),
    )
    .unwrap();
    assert_eq!(pnpm_inventory(dir.path()).unwrap().dependencies.len(), 5);
    upkeep_managers::pnpm_preparation_workspace(&format!("{WORKSPACE}\n{settings}")).unwrap();
    assert!(
        !upkeep_managers::pnpm_workspace_requires_skill_control(&format!(
            "{WORKSPACE}\n{settings}"
        ))
        .unwrap()
    );
    let skills =
        "permissions:\n  utility:\n    skills: [guide]\nskills:\n  dirs: [.agents/skills]\n";
    let text = format!("{WORKSPACE}\n{settings}{skills}");
    fs::write(dir.path().join("pnpm-workspace.yaml"), &text).unwrap();
    assert_eq!(pnpm_inventory(dir.path()).unwrap().dependencies.len(), 5);
    assert!(upkeep_managers::pnpm_workspace_requires_skill_control(&text).unwrap());
    assert_eq!(
        upkeep_managers::pnpm_preparation_workspace(&text),
        Err(PnpmError::Workspace)
    );
    let invalid = format!("{WORKSPACE}\noverrides: {{utility: 2.0.0}}");
    fs::write(dir.path().join("pnpm-workspace.yaml"), invalid).unwrap();
    assert_eq!(
        pnpm_inventory(dir.path()).unwrap_err(),
        PnpmError::Workspace
    );
}

#[test]
fn dot_or_omitted_packages_are_root_only() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("package.json"), "{}").unwrap();
    fs::write(
        dir.path().join("pnpm-lock.yaml"),
        "lockfileVersion: '9.0'\nimporters:\n  .: {}\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("unrelated")).unwrap();
    fs::write(dir.path().join("unrelated/package.json"), "invalid").unwrap();
    for workspace in [
        "packages: ['.']\nengineStrict: true",
        "allowBuilds: {esbuild: false}",
    ] {
        fs::write(dir.path().join("pnpm-workspace.yaml"), workspace).unwrap();
        assert_eq!(
            pnpm_inventory(dir.path()).unwrap().manifests,
            ["package.json"]
        );
    }
}
