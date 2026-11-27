//! PyPI project JSON decoding through the public adapter.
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
