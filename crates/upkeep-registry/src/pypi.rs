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
    /// True if every distribution has been yanked.
    pub yanked: bool,
    /// Whether the registry lists any files for this version.
    pub has_files: bool,
    /// Explicit release notes or changelog link supplied in project metadata.
    pub release_notes: Option<std::sync::Arc<str>>,
    /// Registry-supplied project source link.
    pub source: Option<std::sync::Arc<str>>,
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
    project_urls: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
struct Distribution {
    yanked: bool,
    upload_time_iso_8601: Option<String>,
}

/// Decode available releases in ascending PEP 440 order.
pub fn parse_releases(package: &str, body: &[u8]) -> Result<Vec<PythonRelease>, MetadataError> {
    decode(package, body, false)
}

/// Decode the inspection inventory including unavailable versions.
pub fn inspect_releases(package: &str, body: &[u8]) -> Result<Vec<PythonRelease>, MetadataError> {
    decode(package, body, true)
}

fn decode(
    package: &str,
    body: &[u8],
    include_unavailable: bool,
) -> Result<Vec<PythonRelease>, MetadataError> {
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
    let link = |labels: &[&str]| -> Option<std::sync::Arc<str>> {
        project
            .info
            .project_urls
            .iter()
            .flatten()
            .filter(|(key, _)| labels.iter().any(|s| key.eq_ignore_ascii_case(s)))
            .find_map(|(_, url)| crate::source_link(Some(url)))
            .map(Into::into)
    };
    let source = link(&["source", "source code", "repository"]);
    let release_notes = link(&["changelog", "change log", "changes", "release notes"]);
    let mut releases = Vec::new();
    for (published_version, files) in project.releases {
        let has_files = !files.is_empty();
        let yanked = has_files && files.iter().all(|f| f.yanked);
        if !include_unavailable && (!has_files || yanked) {
            continue;
        }
        let uploads: Vec<_> = files
            .into_iter()
            .filter(|file| yanked || !file.yanked)
            .map(|file| file.upload_time_iso_8601)
            .collect();
        let version = published_version
            .parse()
            .map_err(|_| MetadataError::InvalidVersion)?;
        releases.push(PythonRelease {
            published_version,
            version,
            uploads,
            yanked,
            has_files,
            source: source.clone(),
            release_notes: release_notes.clone(),
        });
    }
    // Stable sort retains lexical key order for equivalent public versions.
    releases.sort_by(|left, right| left.version.cmp(&right.version));
    Ok(releases)
}
