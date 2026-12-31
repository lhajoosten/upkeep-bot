//! Standalone installations must retain the locked AWS-LC notices without a checkout.
use assert_cmd::cargo::cargo_bin_cmd;

#[test]
fn installed_cli_prints_all_aws_lc_notices_without_repository_access() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(dir.path())
        .arg("tls-notices")
        .assert()
        .success();
    let output = &result.get_output().stdout;
    for path in [
        "aws-lc-rs-1.20.0/LICENSE",
        "aws-lc-sys-0.48.0/LICENSE",
        "aws-lc-sys-0.48.0/aws-lc/third_party/fiat/LICENSE",
    ] {
        let notice = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("licenses")
                .join(path),
        )?;
        assert!(!notice.is_empty());
        assert!(String::from_utf8_lossy(output).contains(&format!("{path}\n{notice}")));
    }
    assert!(dir.path().read_dir()?.next().is_none());
    Ok(())
}
