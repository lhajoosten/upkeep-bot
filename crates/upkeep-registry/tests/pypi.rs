//! PyPI project JSON decoding through the public adapter.
#![allow(clippy::unwrap_used)]
use upkeep_registry::{
    MAX_METADATA_BYTES,
    pypi::{MetadataError, parse_releases},
};

const PROJECT: &[u8] = include_bytes!("../../../tests/fixtures/registry/pypi/sampleproject.json");

#[test]
fn reads_documented_project_response() -> Result<(), MetadataError> {
    let releases = parse_releases("SampleProject", PROJECT)?;
    assert_eq!(releases.len(), 2);
    assert_eq!(releases[1].published_version, "4.0.0");
    assert_eq!(
        releases[1].uploads[1].as_deref(),
        Some("2024-11-06T22:37:10.868088Z")
    );
    Ok(())
}

#[test]
fn skips_empty_and_yanked_and_orders_by_pep440() -> Result<(), MetadataError> {
    let releases = parse_releases(
        "my.pkg",
        br#"{"info":{"name":"My_Pkg"},"releases":{
        "2.0":[{"yanked":true},{"yanked":false}],"2.0rc1":[{"yanked":false}],
        "2.0.post1":[{"yanked":false}],"3":[],"4":[{"yanked":true}]}}"#,
    )?;
    assert_eq!(
        releases
            .iter()
            .map(|v| v.published_version.as_str())
            .collect::<Vec<_>>(),
        ["2.0rc1", "2.0", "2.0.post1"]
    );
    assert_eq!(releases[1].uploads, [None]);
    Ok(())
}

#[test]
fn validates_bounds_identity_and_payload() {
    for (name, body, expected) in [
        (
            "pkg",
            vec![0; MAX_METADATA_BYTES + 1],
            MetadataError::TooLarge,
        ),
        ("pkg", PROJECT.to_vec(), MetadataError::PackageMismatch),
        (
            "pkg",
            br#"{"info":{"name":"pkg"},"releases":{"1":[{}]}}"#.to_vec(),
            MetadataError::InvalidMetadata,
        ),
        (
            "pkg",
            br#"{"info":{"name":"pkg"},"releases":{"bad":[{"yanked":false}]}}"#.to_vec(),
            MetadataError::InvalidVersion,
        ),
    ] {
        assert_eq!(parse_releases(name, &body).err(), Some(expected));
    }
}

#[test]
fn unavailable_legacy_version_keys_do_not_block_candidates() -> Result<(), MetadataError> {
    let rows = parse_releases(
        "example",
        br#"{"info":{"name":"example"},"releases":{
        "legacy":[],"historical":[{"yanked":true}],"1.0":[{"yanked":false}]}}"#,
    )?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].published_version, "1.0");
    Ok(())
}

#[test]
fn simple_json_aggregates_files_and_preserves_unknowns() {
    use upkeep_registry::pypi::parse_simple_releases;
    let body = br#"{"meta":{"api-version":"1.0"},"name":"My_Pkg","files":[
      {"filename":"my_pkg-1.1-py3-none-any.whl","url":"https://example.invalid/a","hashes":{},"upload-time":"2020-01-01T00:00:00Z"},
      {"filename":"my_pkg-1.1.tar.gz","url":"https://example.invalid/b","hashes":{}},
      {"filename":"my_pkg-1.1-1-py3-none-any.whl","url":"https://example.invalid/c","hashes":{},"yanked":"broken"},
      {"filename":"my_pkg-2.0.tar.gz","url":"https://example.invalid/d","hashes":{},"yanked":true}]}"#;
    let releases = parse_simple_releases("my-pkg", body, true).unwrap();
    assert_eq!(releases.len(), 2);
    assert_eq!(releases[0].uploads.len(), 2);
    assert!(releases[0].uploads.contains(&None));
    assert!(releases[1].yanked);
    assert_eq!(
        parse_simple_releases("my-pkg", body, false).unwrap().len(),
        1
    );
    assert!(parse_simple_releases("other", body, false).is_err());
    assert!(parse_simple_releases("my-pkg", &body.replace_bytes(b"1.0", b"2.0"), false).is_err());
    assert!(
        parse_simple_releases(
            "my-pkg",
            &body.replace_bytes(b"my_pkg-2.0.tar.gz", b"other-2.0.tar.gz"),
            false
        )
        .is_err()
    );
}

trait ReplaceBytes {
    fn replace_bytes(&self, from: &[u8], to: &[u8]) -> Vec<u8>;
}
impl ReplaceBytes for [u8] {
    fn replace_bytes(&self, from: &[u8], to: &[u8]) -> Vec<u8> {
        String::from_utf8_lossy(self)
            .replace(
                std::str::from_utf8(from).unwrap(),
                std::str::from_utf8(to).unwrap(),
            )
            .into_bytes()
    }
}

#[test]
fn simple_defaults_version_and_shows_declared_versions_without_files() {
    let body = br#"{"name":"pkg","files":[{"filename":"pkg-1.0.tar.gz","url":"/pkg","hashes":{}}],"versions":["1.0","2.0","legacy"]}"#;
    let inspected = upkeep_registry::pypi::parse_simple_releases("pkg", body, true).unwrap();
    assert_eq!(inspected.len(), 2);
    assert!(!inspected[1].has_files);
    assert_eq!(
        upkeep_registry::pypi::parse_simple_releases("pkg", body, false)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn simple_v11_requires_versions_and_nonnegative_integer_sizes() {
    use upkeep_registry::pypi::parse_simple_releases;
    let valid = r#"{"meta":{"api-version":"1.1"},"name":"pkg","versions":["1.0"],"files":[{"filename":"pkg-1.0-1.2-py3-none-any.whl","url":"/file","hashes":{},"size":42}]}"#;
    assert_eq!(
        parse_simple_releases("pkg", valid.as_bytes(), false).unwrap()[0].published_version,
        "1.0"
    );
    for invalid in [
        valid.replace("\"versions\":[\"1.0\"],", ""),
        valid.replace("py3-none", "py3..py2-none"),
        valid.replace("py3-none", "py3!-none"),
        valid.replace("pkg-1.0-", "pkg-2.0-"),
        valid.replace(",\"size\":42", ""),
        valid.replace("\"size\":42", "\"size\":-1"),
        valid.replace("\"size\":42", "\"size\":1.5"),
        valid.replace("[\"1.0\"]", "[\"1.0\",\"1.0\"]"),
    ] {
        assert!(parse_simple_releases("pkg", invalid.as_bytes(), false).is_err());
    }
    let v10 = valid
        .replace("1.1", "1.0")
        .replace("\"versions\":[\"1.0\"],", "")
        .replace(",\"size\":42", "");
    assert!(parse_simple_releases("pkg", v10.as_bytes(), false).is_ok());
}

#[test]
fn equivalent_declared_versions_are_stable_regardless_of_input_order() {
    use upkeep_registry::pypi::parse_simple_releases;
    let one = br#"{"meta":{"api-version":"1.1"},"name":"pkg","versions":["1.0.0","1.0","2.0.0","2.0"],"files":[{"filename":"pkg-1.0-py3-none-any.whl","url":"/f","hashes":{},"size":0}]}"#;
    let two = br#"{"meta":{"api-version":"1.1"},"name":"pkg","versions":["2.0","2.0.0","1.0","1.0.0"],"files":[{"filename":"pkg-1.0-py3-none-any.whl","url":"/f","hashes":{},"size":0}]}"#;
    let names = |body: &[u8]| {
        parse_simple_releases("pkg", body, true)
            .unwrap()
            .into_iter()
            .map(|r| r.published_version)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(one), ["1.0", "2.0"]);
    assert_eq!(names(one), names(two));
}
