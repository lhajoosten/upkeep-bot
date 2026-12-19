//! Public npm metadata decoder tests.

use upkeep_registry::npm::{MAX_METADATA_BYTES, MetadataError, parse_releases};

const PACKUMENT: &[u8] = include_bytes!("../../../tests/fixtures/registry/npm/is-number.json");

#[test]
fn reads_only_published_versions_and_their_timestamps() -> Result<(), MetadataError> {
    let releases = parse_releases("is-number", PACKUMENT)?;
    let versions: Vec<_> = releases
        .iter()
        .map(|release| release.published_version.as_str())
        .collect();
    assert_eq!(versions, ["0.1.1", "6.0.0", "7.0.0"]);
    assert_eq!(
        releases[2].published_at.as_deref(),
        Some("2018-07-04T15:08:58.238Z")
    );
    Ok(())
}

#[test]
fn sorts_numerically_and_retains_versions_without_timestamps() -> Result<(), MetadataError> {
    let releases = parse_releases(
        "@example/pkg",
        br#"{
            "name":"@example/pkg",
            "versions":{"1.10.0":{},"1.9.0":{},"1.9.0-rc.1":{}},
            "time":{}
        }"#,
    )?;
    let versions: Vec<_> = releases
        .iter()
        .map(|release| release.published_version.as_str())
        .collect();
    assert_eq!(versions, ["1.9.0-rc.1", "1.9.0", "1.10.0"]);
    assert!(releases[0].version.is_prerelease());
    assert!(
        releases
            .iter()
            .all(|release| release.published_at.is_none())
    );
    Ok(())
}

#[test]
fn large_packument_preserves_available_versions_and_publication_times() -> Result<(), MetadataError>
{
    let mut body = br#"{"name":"vite","versions":{"5.0.0":{"readme":""#.to_vec();
    body.resize(40 * 1024 * 1024, b'x');
    body.extend_from_slice(br#"","repository":{"url":"git+https://github.com/vitejs/vite.git"}},"5.0.1":{}},"time":{"5.0.0":"2024-01-01T00:00:00Z","5.0.2":"2024-01-02T00:00:00Z"}}"#);
    let releases = parse_releases("vite", &body)?;
    assert_eq!(releases.len(), 2);
    assert_eq!(releases[0].published_version, "5.0.0");
    assert_eq!(
        releases[0].published_at.as_deref(),
        Some("2024-01-01T00:00:00Z")
    );
    assert_eq!(
        releases[0].source.as_deref(),
        Some("https://github.com/vitejs/vite.git")
    );
    assert_eq!(releases[1].published_version, "5.0.1");
    assert!(releases[1].published_at.is_none());
    Ok(())
}

#[test]
fn rejects_oversized_mismatched_and_invalid_metadata() {
    assert!(matches!(
        parse_releases("is-number", &vec![b' '; MAX_METADATA_BYTES + 1]),
        Err(MetadataError::TooLarge)
    ));
    assert!(matches!(
        parse_releases("other-package", PACKUMENT),
        Err(MetadataError::PackageMismatch)
    ));
    assert!(matches!(
        parse_releases("is-number", br#"{"name":"is-number","versions":{}}"#),
        Err(MetadataError::InvalidMetadata)
    ));
    assert!(matches!(
        parse_releases(
            "is-number",
            br#"{"name":"is-number","versions":{"https://example.invalid":{}},"time":{}}"#
        ),
        Err(MetadataError::InvalidVersion)
    ));
}
