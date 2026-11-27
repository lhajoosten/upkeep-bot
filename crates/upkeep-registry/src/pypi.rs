//! Decode the PyPI project JSON response without following distribution URLs.

use crate::MAX_METADATA_BYTES;
use pep508_rs::{PackageName, pep440_rs::Version};
use serde::Deserialize;
use std::collections::BTreeMap;
use thiserror::Error;

/// A Python version with at least one available distribution.
#[derive(Debug, Clone)]
pub struct PythonRelease {
    /// Original version key, for reporting.
    pub published_version: String,
    /// PEP 440 version for comparisons.
    pub version: Version,
    /// Upload timestamps of all non-yanked files, including unknown times.
    pub uploads: Vec<Option<String>>,
}

/// Errors exclude response contents and URLs.
#[derive(Debug, PartialEq, Eq, Error)]
pub enum MetadataError {
    /// Response exceeded the shared byte limit.
    #[error("PyPI metadata exceeds the 8 MiB limit")]
    TooLarge,
    /// Invalid response shape or package name.
    #[error("invalid PyPI package metadata")]
    InvalidMetadata,
    /// Canonical package identities differ.
    #[error("PyPI metadata package name does not match the requested package")]
    PackageMismatch,
    /// An available version cannot be ordered.
    #[error("PyPI metadata contains an invalid version")]
    InvalidVersion,
}

#[derive(Deserialize)]
struct Project {
    info: Info,
    releases: BTreeMap<String, Vec<Distribution>>,
}

#[derive(Deserialize)]
struct Info {
    name: PackageName,
}

#[derive(Deserialize)]
struct Distribution {
    yanked: bool,
    upload_time_iso_8601: Option<String>,
}

/// Decode available releases in ascending PEP 440 order.
pub fn parse_releases(package: &str, body: &[u8]) -> Result<Vec<PythonRelease>, MetadataError> {
    if body.len() > MAX_METADATA_BYTES {
        return Err(MetadataError::TooLarge);
    }
    let project: Project =
        serde_json::from_slice(body).map_err(|_| MetadataError::InvalidMetadata)?;
    if project.info.name
        != package
            .parse()
            .map_err(|_| MetadataError::InvalidMetadata)?
    {
        return Err(MetadataError::PackageMismatch);
    }
    let mut releases = Vec::new();
    for (published_version, files) in project.releases {
        let uploads: Vec<_> = files
            .into_iter()
            .filter(|file| !file.yanked)
            .map(|file| file.upload_time_iso_8601)
            .collect();
        if uploads.is_empty() {
            continue;
        }
        let version = published_version
            .parse()
            .map_err(|_| MetadataError::InvalidVersion)?;
        releases.push(PythonRelease {
            published_version,
            version,
            uploads,
        });
    }
    // Stable sort retains lexical key order for equivalent public versions.
    releases.sort_by(|left, right| left.version.cmp(&right.version));
    Ok(releases)
}
