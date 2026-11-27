//! Decode release metadata from npm's full package metadata response.

use node_semver::Version;
use serde::Deserialize;

use std::collections::BTreeMap;
use thiserror::Error;

pub use crate::MAX_METADATA_BYTES;

/// A version published in the npm registry.
#[derive(Debug, Clone)]
pub struct NpmRelease {
    /// Version spelling used as the key in the registry response.
    pub published_version: String,
    /// Parsed npm semantic version.
    pub version: Version,
    /// Original registry timestamp when present. Callers must parse it before comparing ages.
    pub published_at: Option<String>,
    /// Explicit changelog URL when the package author supplied one in this release.
    pub release_notes: Option<String>,
    /// Validated upstream repository URL from the release metadata.
    pub source: Option<String>,
}

/// Failure to decode an npm package response.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MetadataError {
    /// The response exceeds the decoder's size limit.
    #[error("npm metadata exceeds the 8 MiB limit")]
    TooLarge,
    /// The body cannot be decoded as full npm package metadata.
    #[error("invalid npm package metadata")]
    InvalidMetadata,
    /// The response identifies a different package.
    #[error("npm metadata package name does not match the requested package")]
    PackageMismatch,
    /// A key in the versions map does not parse as an npm version.
    #[error("npm metadata contains an invalid version")]
    InvalidVersion,
}

#[derive(Deserialize)]
struct PackageMetadata {
    name: String,
    versions: BTreeMap<String, VersionRecord>,
    time: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct VersionRecord {
    changelog: Option<serde_json::Value>,
    repository: Option<serde_json::Value>,
}

/// Return releases in npm version order from a full metadata response for `package`.
///
/// Only keys present in `versions` become releases. Missing per-version
/// timestamps are retained as `None`. Raw response values are excluded from errors.
pub fn parse_releases(package: &str, body: &[u8]) -> Result<Vec<NpmRelease>, MetadataError> {
    if body.len() > MAX_METADATA_BYTES {
        return Err(MetadataError::TooLarge);
    }

    let metadata: PackageMetadata =
        serde_json::from_slice(body).map_err(|_| MetadataError::InvalidMetadata)?;
    if metadata.name != package {
        return Err(MetadataError::PackageMismatch);
    }

    let mut times = metadata.time;
    let mut releases = Vec::with_capacity(metadata.versions.len());
    for (published_version, record) in metadata.versions {
        let version =
            Version::parse(&published_version).map_err(|_| MetadataError::InvalidVersion)?;
        releases.push(NpmRelease {
            release_notes: record
                .changelog
                .as_ref()
                .and_then(|v| crate::source_link(v.as_str())),
            source: record
                .repository
                .as_ref()
                .and_then(|r| crate::source_link(r.as_str().or_else(|| r.get("url")?.as_str()))),
            published_at: times.remove(&published_version),
            published_version,
            version,
        });
    }

    releases.sort_unstable_by(|left, right| {
        left.version
            .cmp(&right.version)
            .then_with(|| left.published_version.cmp(&right.published_version))
    });
    Ok(releases)
}
