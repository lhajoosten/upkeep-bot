//! Validate npm lock entries against metadata obtained from their approved feed.
//!
//! Callers must fetch metadata from the runner-approved route for each package;
//! a repository-supplied catalog is not an authority for this check.
use serde::Deserialize;
use std::collections::BTreeMap;
use thiserror::Error;

/// A lockfile cannot be safely matched to a feed publication.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("npm lock publication provenance could not be verified")]
pub struct ProvenanceError;

/// A registry installation extracted from a package-lock file.
///
/// The URL and integrity are deliberately private to avoid leaking lockfile
/// content in diagnostics. Obtain metadata using the approved route for `name`.
pub struct LockedPublication {
    name: String,
    version: String,
    resolved: String,
    integrity: String,
}

impl std::fmt::Debug for LockedPublication {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LockedPublication")
            .field("name", &self.name)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl LockedPublication {
    /// Package identity used to select the approved feed.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Exact version that must be present in the feed's metadata.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Compare the locked tarball URL and integrity with feed metadata.
    pub fn verify(&self, metadata: &[u8]) -> Result<(), ProvenanceError> {
        if metadata.len() > crate::MAX_METADATA_BYTES {
            return Err(ProvenanceError);
        }
        let metadata: Metadata = serde_json::from_slice(metadata).map_err(|_| ProvenanceError)?;
        let publication = metadata
            .versions
            .get(&self.version)
            .ok_or(ProvenanceError)?;
        if metadata.name != self.name
            || publication.dist.tarball != self.resolved
            || publication.dist.integrity != self.integrity
        {
            return Err(ProvenanceError);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Metadata {
    name: String,
    versions: BTreeMap<String, Publication>,
}
#[derive(Deserialize)]
struct Publication {
    dist: Distribution,
}
#[derive(Deserialize)]
struct Distribution {
    tarball: String,
    integrity: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lock {
    lockfile_version: u32,
    packages: BTreeMap<String, LockEntry>,
}
#[derive(Deserialize)]
struct LockEntry {
    name: Option<String>,
    version: Option<String>,
    resolved: Option<String>,
    integrity: Option<String>,
    link: Option<bool>,
}

fn package_name(path: &str) -> Result<&str, ProvenanceError> {
    let (prefix, name) = path.rsplit_once("node_modules/").ok_or(ProvenanceError)?;
    if !prefix.is_empty() && !prefix.ends_with('/') {
        return Err(ProvenanceError);
    }
    let valid = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    };
    let ok = if let Some(scoped) = name.strip_prefix('@') {
        scoped
            .split_once('/')
            .is_some_and(|(scope, package)| valid(scope) && valid(package))
    } else {
        valid(name)
    };
    if !ok || name.len() > 214 {
        return Err(ProvenanceError);
    }
    Ok(name)
}

/// Extract all registry installations from a bounded npm v2/v3 lockfile.
///
/// Unsupported sources, links, aliases and missing integrity are rejected.
/// The root package is ignored. This is deliberately stricter than npm itself.
pub fn locked_publications(lock: &[u8]) -> Result<Vec<LockedPublication>, ProvenanceError> {
    if lock.len() > 1024 * 1024 {
        return Err(ProvenanceError);
    }
    let lock: Lock = serde_json::from_slice(lock).map_err(|_| ProvenanceError)?;
    if !matches!(lock.lockfile_version, 2 | 3) || lock.packages.len() > 10_000 {
        return Err(ProvenanceError);
    }
    let mut result = Vec::new();
    for (path, entry) in lock.packages {
        if path.is_empty() {
            continue;
        }
        let name = package_name(&path)?;
        if entry.link.unwrap_or(false) || entry.name.as_deref().is_some_and(|n| n != name) {
            return Err(ProvenanceError);
        }
        let version = entry.version.ok_or(ProvenanceError)?;
        node_semver::Version::parse(&version).map_err(|_| ProvenanceError)?;
        let resolved = entry.resolved.ok_or(ProvenanceError)?;
        let url = url::Url::parse(&resolved).map_err(|_| ProvenanceError)?;
        if !(url.scheme() == "https"
            || url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "[::1]")))
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(ProvenanceError);
        }
        let integrity = entry.integrity.ok_or(ProvenanceError)?;
        let Some(hash) = integrity.strip_prefix("sha512-") else {
            return Err(ProvenanceError);
        };
        if hash.len() != 88
            || !hash.ends_with("==")
            || !hash.as_bytes()[..86]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(b))
        {
            return Err(ProvenanceError);
        }
        result.push(LockedPublication {
            name: name.to_owned(),
            version,
            resolved,
            integrity,
        });
    }
    Ok(result)
}
