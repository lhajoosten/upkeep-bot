//! Decode release metadata from npm's full package metadata response.

use node_semver::Version;
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::collections::BTreeMap;
use thiserror::Error;

/// Maximum accepted size of an npm metadata response body.
pub const MAX_METADATA_BYTES: usize = 8 * 1024 * 1024;

/// A version published in the npm registry.
#[derive(Debug, Clone)]
pub struct NpmRelease {
    /// Version spelling used as the key in the registry response.
    pub published_version: String,
    /// Parsed npm semantic version.
    pub version: Version,
    /// Original registry timestamp when present. Callers must parse it before comparing ages.
    pub published_at: Option<String>,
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
    versions: BTreeMap<String, IgnoredAny>,
    time: BTreeMap<String, String>,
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
    for (published_version, _) in metadata.versions {
        let version =
            Version::parse(&published_version).map_err(|_| MetadataError::InvalidVersion)?;
        releases.push(NpmRelease {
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
