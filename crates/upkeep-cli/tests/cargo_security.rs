//! Direct Cargo advisory contract at the installed command boundary.
use assert_cmd::cargo::cargo_bin_cmd;

#[test]
fn requires_a_scanner_for_a_cargo_advisory() {
    let result = cargo_bin_cmd!("upkeep")
        .args([
            "cargo-prepare",
            "--inventory",
            "inventory.json",
            "--base",
            "base",
            "--manifest",
            "Cargo.toml",
            "--group",
            "dependencies/regex",
            "--package",
            "regex",
            "--from",
            "1.5.4",
            "--to",
            "1.5.5",
            "--resolver-image",
            "image",
            "--resolver-cache",
            "cache",
            "--output",
            "patch",
            "--trivy-report",
            "finding.json",
        ])
        .assert()
        .code(2);
    assert!(String::from_utf8_lossy(&result.get_output().stderr).contains("--scanner-image"));
}
