//! Validate npm lock entries against metadata obtained from their approved feed.
//!
//! Callers must fetch metadata from the runner-approved route for each package;
//! a repository-supplied catalog is not an authority for this check.
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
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
    path: String,
    name: String,
    version: String,
    resolved: String,
    integrity: String,
    dependencies: BTreeMap<String, String>,
    dev: bool,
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
        let publication: Publication = serde_json::from_value(
            metadata
                .versions
                .get(&self.version)
                .ok_or(ProvenanceError)?
                .clone(),
        )
        .map_err(|_| ProvenanceError)?;
        if metadata.name != self.name
            || publication.dist.tarball != self.resolved
            || publication.dist.integrity != self.integrity
            || publication.dependencies != self.dependencies
            || !publication.optional_dependencies.is_empty()
            || !publication.peer_dependencies.is_empty()
            || publication.bundle_dependencies.is_some()
            || publication.bundled_dependencies.is_some()
        {
            return Err(ProvenanceError);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Metadata {
    name: String,
    versions: BTreeMap<String, serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Publication {
    dist: Distribution,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, String>,
    #[serde(default)]
    peer_dependencies: BTreeMap<String, String>,
    bundle_dependencies: Option<serde_json::Value>,
    bundled_dependencies: Option<serde_json::Value>,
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
    dependencies: Option<BTreeMap<String, LegacyEntry>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyEntry {
    version: String,
    resolved: String,
    integrity: String,
    #[serde(default)]
    requires: BTreeMap<String, String>,
    #[serde(default)]
    dependencies: BTreeMap<String, LegacyEntry>,
    dev: Option<bool>,
    optional: Option<bool>,
    extraneous: Option<bool>,
    dev_optional: Option<bool>,
    peer: Option<bool>,
    bundled: Option<bool>,
    link: Option<bool>,
    in_bundle: Option<bool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockEntry {
    name: Option<String>,
    version: Option<String>,
    resolved: Option<String>,
    integrity: Option<String>,
    link: Option<bool>,
    dev: Option<bool>,
    optional: Option<bool>,
    dev_optional: Option<bool>,
    peer: Option<bool>,
    extraneous: Option<bool>,
    bundled: Option<bool>,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, String>,
    #[serde(default)]
    peer_dependencies: BTreeMap<String, String>,
    in_bundle: Option<bool>,
}

fn package_name(path: &str) -> Result<&str, ProvenanceError> {
    let valid = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    };
    let mut remaining = path;
    loop {
        let part = remaining
            .strip_prefix("node_modules/")
            .ok_or(ProvenanceError)?;
        let length = if let Some(scoped) = part.strip_prefix('@') {
            let (scope, package_and_tail) = scoped.split_once('/').ok_or(ProvenanceError)?;
            let package = package_and_tail.split('/').next().ok_or(ProvenanceError)?;
            if !valid(scope) || !valid(package) {
                return Err(ProvenanceError);
            }
            1 + scope.len() + 1 + package.len()
        } else {
            let name = part.split('/').next().ok_or(ProvenanceError)?;
            if !valid(name) {
                return Err(ProvenanceError);
            }
            name.len()
        };
        let name = &part[..length];
        if name.len() > 214 {
            return Err(ProvenanceError);
        }
        match part.get(length..) {
            Some("") => return Ok(name),
            Some(tail) => remaining = tail.strip_prefix('/').ok_or(ProvenanceError)?,
            None => return Err(ProvenanceError),
        }
    }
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
        if entry.link.unwrap_or(false)
            || entry.optional.unwrap_or(false)
            || entry.dev_optional.unwrap_or(false)
            || entry.peer.unwrap_or(false)
            || entry.extraneous.unwrap_or(false)
            || entry.bundled.unwrap_or(false)
            || entry.in_bundle.unwrap_or(false)
            || !entry.optional_dependencies.is_empty()
            || !entry.peer_dependencies.is_empty()
            || entry.name.as_deref().is_some_and(|n| n != name)
        {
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
            path: path.clone(),
            name: name.to_owned(),
            version,
            resolved,
            integrity,
            dependencies: entry.dependencies,
            dev: entry.dev.unwrap_or(false),
        });
    }
    if lock.lockfile_version == 2 {
        let paths: BTreeMap<&str, &LockedPublication> =
            result.iter().map(|r| (r.path.as_str(), r)).collect();
        let mut pending: Vec<(String, &LegacyEntry)> = lock
            .dependencies
            .as_ref()
            .into_iter()
            .flat_map(|deps| {
                deps.iter()
                    .map(|(name, entry)| (format!("node_modules/{name}"), entry))
            })
            .collect();
        let mut visited = BTreeSet::new();
        while let Some((path, entry)) = pending.pop() {
            let record = paths.get(path.as_str()).ok_or(ProvenanceError)?;
            if !visited.insert(path.clone())
                || entry.version != record.version
                || entry.resolved != record.resolved
                || entry.integrity != record.integrity
                || entry.requires != record.dependencies
                || entry.dev.unwrap_or(false) != record.dev
                || entry.optional.unwrap_or(false)
                || entry.extraneous.unwrap_or(false)
                || entry.dev_optional.unwrap_or(false)
                || entry.peer.unwrap_or(false)
                || entry.bundled.unwrap_or(false)
                || entry.link.unwrap_or(false)
                || entry.in_bundle.unwrap_or(false)
            {
                return Err(ProvenanceError);
            }
            for (name, child) in &entry.dependencies {
                pending.push((format!("{path}/node_modules/{name}"), child));
            }
        }
        if visited.len() != result.len() {
            return Err(ProvenanceError);
        }
    }
    Ok(result)
}

/// Verify root declarations, ordinary dependency edges and reachability.
///
/// Optional, peer, bundled, alias and non-registry dependencies are unsupported.
pub fn verify_dependency_graph(
    records: &[LockedPublication],
    manifest: &[u8],
    lock: &[u8],
) -> Result<(), ProvenanceError> {
    #[derive(Default, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Root {
        #[serde(default)]
        dependencies: BTreeMap<String, String>,
        #[serde(default)]
        dev_dependencies: BTreeMap<String, String>,
        #[serde(default)]
        optional_dependencies: BTreeMap<String, String>,
        #[serde(default)]
        peer_dependencies: BTreeMap<String, String>,
        bundle_dependencies: Option<serde_json::Value>,
        bundled_dependencies: Option<serde_json::Value>,
    }
    if manifest.len() > 1024 * 1024 || lock.len() > 1024 * 1024 {
        return Err(ProvenanceError);
    }
    let manifest: Root = serde_json::from_slice(manifest).map_err(|_| ProvenanceError)?;
    let lock: serde_json::Value = serde_json::from_slice(lock).map_err(|_| ProvenanceError)?;
    let root: Root = serde_json::from_value(
        lock.get("packages")
            .and_then(|p| p.get(""))
            .ok_or(ProvenanceError)?
            .clone(),
    )
    .map_err(|_| ProvenanceError)?;
    if manifest.dependencies != root.dependencies
        || manifest.dev_dependencies != root.dev_dependencies
        || !manifest.optional_dependencies.is_empty()
        || !manifest.peer_dependencies.is_empty()
        || !root.optional_dependencies.is_empty()
        || !root.peer_dependencies.is_empty()
        || manifest.bundle_dependencies.is_some()
        || manifest.bundled_dependencies.is_some()
        || root.bundle_dependencies.is_some()
        || root.bundled_dependencies.is_some()
    {
        return Err(ProvenanceError);
    }
    let paths: BTreeMap<&str, &LockedPublication> =
        records.iter().map(|r| (r.path.as_str(), r)).collect();
    let mut pending = Vec::new();
    let mut production = BTreeSet::new();
    let mut development = BTreeSet::new();
    for (name, requirement, dev) in root
        .dependencies
        .iter()
        .map(|(n, r)| (n, r, false))
        .chain(root.dev_dependencies.iter().map(|(n, r)| (n, r, true)))
    {
        let path = format!("node_modules/{name}");
        if package_name(&path)? != name {
            return Err(ProvenanceError);
        }
        let record = *paths.get(path.as_str()).ok_or(ProvenanceError)?;
        check_requirement(record, requirement)?;
        pending.push((record, dev));
    }
    while let Some((record, dev)) = pending.pop() {
        let visited = if dev {
            &mut development
        } else {
            &mut production
        };
        if !visited.insert(record.path.as_str()) {
            continue;
        }
        for (name, requirement) in &record.dependencies {
            if package_name(&format!("node_modules/{name}"))? != name {
                return Err(ProvenanceError);
            }
            let mut base = record.path.as_str();
            let resolved = loop {
                let candidate = format!("{base}/node_modules/{name}");
                if let Some(found) = paths.get(candidate.as_str()) {
                    break *found;
                }
                match base.rsplit_once("/node_modules/") {
                    Some((parent, _)) => base = parent,
                    None => {
                        let root = format!("node_modules/{name}");
                        break *paths.get(root.as_str()).ok_or(ProvenanceError)?;
                    }
                }
            };
            check_requirement(resolved, requirement)?;
            pending.push((resolved, dev));
        }
    }
    for record in records {
        let in_production = production.contains(record.path.as_str());
        let in_development = development.contains(record.path.as_str());
        if (!in_production && !in_development) || record.dev != (!in_production && in_development) {
            return Err(ProvenanceError);
        }
    }
    Ok(())
}

fn check_requirement(record: &LockedPublication, requirement: &str) -> Result<(), ProvenanceError> {
    let range = node_semver::Range::parse(requirement).map_err(|_| ProvenanceError)?;
    let version = node_semver::Version::parse(&record.version).map_err(|_| ProvenanceError)?;
    if !version.satisfies(&range) {
        return Err(ProvenanceError);
    }
    Ok(())
}
