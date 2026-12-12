//! Exercise the offline Dockerfile transform at the public CLI boundary.
use assert_cmd::cargo::cargo_bin_cmd;

#[test]
fn edits_one_verified_reference_and_preserves_surrounding_bytes() {
    let old = format!("nginx:1.30.4-alpine@sha256:{}", "a".repeat(64));
    let new = format!("nginx:1.30.9-alpine@sha256:{}", "b".repeat(64));
    let source = format!("# keep\r\nFROM {old} AS runtime\r\nEXPOSE 80\r\n");
    cargo_bin_cmd!("upkeep")
        .args(["dockerfile-edit", "--from", &old, "--to", &new])
        .write_stdin(source.clone())
        .assert()
        .success()
        .stdout(source.replace(&old, &new));
}

#[test]
fn rejected_inputs_do_not_leak_the_dockerfile_or_emit_partial_output() {
    for source in [
        b"FROM scratch\n# private marker\n".to_vec(),
        vec![0xff],
        vec![b'x'; 1024 * 1024 + 1],
    ] {
        let result = cargo_bin_cmd!("upkeep")
            .args(["dockerfile-edit", "--from", "absent", "--to", "new"])
            .write_stdin(source)
            .assert()
            .code(5)
            .stdout("");
        assert!(!String::from_utf8_lossy(&result.get_output().stderr).contains("private marker"));
    }
}
