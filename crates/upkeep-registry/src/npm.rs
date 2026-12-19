//! Decode release metadata from npm's full package metadata response.

use node_semver::Version;
use serde::Deserialize;

use std::collections::BTreeMap;
use thiserror::Error;

pub use crate::MAX_NPM_METADATA_BYTES as MAX_METADATA_BYTES;

/// A version published in the npm registry.
#[derive(Debug, Clone)]
pub struct NpmRelease {
    /// Version spelling used as the key in the registry response.
    pub published_version: String,
    /// Parsed npm semantic version.
    pub version: Version,
    /// Original registry timestamp when present. Callers must parse it before comparing ages.
    pub published_at: Option<String>,
    /// Explicit changelog URL or matching release from a trusted snapshot.
    pub release_notes: Option<String>,
    /// Same-version public links from explicitly approved evidence, if enabled.
    pub link_candidates: Vec<crate::github::Candidate>,
    /// Validated upstream repository URL from the release metadata.
    pub source: Option<String>,
}

/// Failure to decode an npm package response.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MetadataError {
    /// The response exceeds the decoder's size limit.
    #[error("npm metadata exceeds the {} MiB limit", MAX_METADATA_BYTES / (1024 * 1024))]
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
    parse_with_releases(package, body, &crate::github::Releases::default())
}

/// As [parse_releases], with optional offline GitHub release evidence for public npm.
pub fn parse_with_releases(
    package: &str,
    body: &[u8],
    github: &crate::github::Releases,
) -> Result<Vec<NpmRelease>, MetadataError> {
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
        let repository = record.repository.as_ref();
        let raw = repository.and_then(|r| r.as_str().or_else(|| r.get("url")?.as_str()));
        let source = crate::source_link(raw);
        let directory = repository.and_then(|r| r.get("directory"));
        let mut link_candidates = Vec::new();
        let release_notes = record
            .changelog
            .as_ref()
            .and_then(|v| {
                let raw = v.as_str()?;
                crate::source_link(Some(raw)).or_else(|| crate::review_link(raw))
            })
            .or_else(|| {
                // Check the original spelling, before URL parsing can normalize dot segments.
                let repo = raw?;
                github.lookup(
                    repo,
                    (package, &published_version),
                    directory,
                    &mut link_candidates,
                )
            });
        releases.push(NpmRelease {
            source,
            release_notes,
            link_candidates,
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
