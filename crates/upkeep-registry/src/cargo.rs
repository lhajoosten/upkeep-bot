//! Explicit crates.io project lookup, independent of Cargo manifest discovery.
use crate::{MAX_METADATA_BYTES, source_link};
use semver::Version;
use serde::Deserialize;
use thiserror::Error;

/// Published crate version, including withdrawn entries.
#[derive(Debug)]
pub struct CrateRelease {
    /// Version reported by the registry.
    pub version: Version,
    /// Original creation time, if supplied.
    pub published_at: Option<String>,
    /// Whether Cargo excludes this release from ordinary resolution.
    pub yanked: bool,
    /// Repository link reported for this version.
    pub source: Option<std::sync::Arc<str>>,
}

/// Invalid or mismatched crates.io API response.
#[derive(Debug, Error)]
pub enum MetadataError {
    /// Response exceeded the shared byte limit.
    #[error("crates.io metadata exceeds the 8 MiB limit")]
    TooLarge,
    /// Invalid payload or version key.
    #[error("invalid crates.io metadata")]
    Invalid,
    /// Project or version record identifies another crate.
    #[error("crates.io package identity mismatch")]
    Mismatch,
}

#[derive(Deserialize)]
struct Project {
    #[serde(rename = "crate")]
    package: Package,
    versions: Vec<Record>,
}
#[derive(Deserialize)]
struct Package {
    id: String,
    repository: Option<String>,
}
#[derive(Deserialize)]
struct Record {
    #[serde(rename = "crate")]
    package: String,
    num: String,
    created_at: Option<String>,
    yanked: bool,
    repository: Option<String>,
}

/// Decode and sort all reported versions, validating the crate identity per record.
pub fn parse_releases(name: &str, body: &[u8]) -> Result<Vec<CrateRelease>, MetadataError> {
    if body.len() > MAX_METADATA_BYTES {
        return Err(MetadataError::TooLarge);
    }
    let project: Project = serde_json::from_slice(body).map_err(|_| MetadataError::Invalid)?;
    if !name
        .replace('-', "_")
        .eq_ignore_ascii_case(&project.package.id.replace('-', "_"))
    {
        return Err(MetadataError::Mismatch);
    }
    let project_source =
        source_link(project.package.repository.as_deref()).map(std::sync::Arc::<str>::from);
    let mut releases = Vec::with_capacity(project.versions.len());
    for record in project.versions {
        if record.package != project.package.id {
            return Err(MetadataError::Mismatch);
        }
        releases.push(CrateRelease {
            version: record.num.parse().map_err(|_| MetadataError::Invalid)?,
            published_at: record.created_at,
            yanked: record.yanked,
            source: source_link(record.repository.as_deref())
                .map(Into::into)
                .or_else(|| project_source.clone()),
        });
    }
    releases.sort_by(|a, b| a.version.cmp(&b.version));
    Ok(releases)
}
