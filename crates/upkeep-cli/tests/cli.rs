//! Configuration command behavior.
// Fixture setup and assertions intentionally fail fast.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use std::fs;

#[test]
fn init_generates_valid_configuration_and_protects_existing_contents() {
    let root = tempfile::tempdir().unwrap();
    let output = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("init")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("Next: upkeep check")
    );
    let path = root.path().join("upkeep.yaml");
    let config = fs::read(&path).unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("check")
        .assert()
        .success();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("init")
        .assert()
        .code(3);
    assert_eq!(fs::read(&path).unwrap(), config);
    fs::write(&path, "invalid config").unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["init", "--force"])
        .assert()
        .success();
    assert_eq!(fs::read(path).unwrap(), config);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn check_reports_missing_invalid_and_explicit_configuration() {
    let root = tempfile::tempdir().unwrap();
    let missing = cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .arg("check")
        .assert()
        .code(3)
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8(missing).unwrap().contains("upkeep init"));
    for yaml in [
        "version: 2",
        "version: [",
        "version: 1\nmanagers: [cargo]",
        "version: 1\nunknown: true",
    ] {
        fs::write(root.path().join("upkeep.yaml"), yaml).unwrap();
        cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .arg("check")
            .assert()
            .code(3);
    }
    fs::write(
        root.path().join("custom.yaml"),
        "version: 1\nmanagers: [npm]",
    )
    .unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root.path())
        .args(["check", "--config", "custom.yaml"])
        .assert()
        .success();
}

#[test]
fn help_version_and_invalid_arguments_have_expected_status() {
    for flag in ["--help", "--version"] {
        cargo_bin_cmd!("upkeep").arg(flag).assert().success();
    }
    for args in [
        vec![],
        vec!["unknown"],
        vec!["check", "--config"],
        vec!["init", "--config", "custom.yaml"],
    ] {
        cargo_bin_cmd!("upkeep").args(args).assert().code(2);
    }
}

#[cfg(unix)]
#[test]
fn configuration_symlinks_are_neither_read_nor_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "keep").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("upkeep.yaml")).unwrap();
    for args in [vec!["init"], vec!["init", "--force"], vec!["check"]] {
        cargo_bin_cmd!("upkeep")
            .current_dir(root.path())
            .args(args)
            .assert()
            .code(3);
    }
    assert_eq!(fs::read_to_string(outside.path()).unwrap(), "keep");
}
