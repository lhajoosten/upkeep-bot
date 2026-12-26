//! Public CLI checks for the Source capability boundary.
use assert_cmd::Command;

#[test]
fn source_pin_input_is_rejected_before_discovery_or_execution() {
    let result = Command::new(assert_cmd::cargo::cargo_bin!("upkeep"))
        .args(["workflow-pins", "--source", "secret-canary.ts"])
        .assert()
        .code(4);
    let output = result.get_output();
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("Source TypeScript workflow pins are unsupported"));
    assert!(!error.contains("secret-canary"));
}

#[test]
fn source_commands_require_an_explicit_operator_target() {
    for command in ["source-preview", "source-publish"] {
        let result = Command::new(assert_cmd::cargo::cargo_bin!("upkeep"))
            .arg(command)
            .env("UPKEEP_SOURCE_TOKEN", "secret-canary")
            .assert()
            .code(2);
        let output = result.get_output();
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("--target"));
        assert!(!error.contains("secret-canary"));
    }
}
