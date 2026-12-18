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
        if metadata.len() > crate::MAX_NPM_METADATA_BYTES {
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
            || !publication.matches_dependencies(&self.dependencies)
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

impl Publication {
    fn matches_dependencies(&self, dependencies: &BTreeMap<String, String>) -> bool {
        &self.dependencies == dependencies
            && self.optional_dependencies.is_empty()
            && self.peer_dependencies.is_empty()
            && self.bundle_dependencies.is_none()
            && self.bundled_dependencies.is_none()
    }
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

fn package_segment(part: &str) -> Result<&str, ProvenanceError> {
    let valid = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    };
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
    Ok(name)
}

fn package_name(path: &str) -> Result<&str, ProvenanceError> {
    let mut remaining = path;
    loop {
        let part = remaining
            .strip_prefix("node_modules/")
            .ok_or(ProvenanceError)?;
        let name = package_segment(part)?;
        let tail = &part[name.len()..];
        if tail.is_empty() {
            return Ok(name);
        }
        remaining = tail.strip_prefix('/').ok_or(ProvenanceError)?;
    }
}

fn verify_tarball_url(resolved: &str) -> Result<(), ProvenanceError> {
    let url = url::Url::parse(resolved).map_err(|_| ProvenanceError)?;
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
    Ok(())
}

fn verify_integrity(integrity: &str) -> Result<(), ProvenanceError> {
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
    Ok(())
}

impl LockEntry {
    fn into_publication(self, path: String) -> Result<LockedPublication, ProvenanceError> {
        let name = package_name(&path)?;
        let unsupported_flags = [
            self.link,
            self.optional,
            self.dev_optional,
            self.peer,
            self.extraneous,
            self.bundled,
            self.in_bundle,
        ];
        if unsupported_flags.contains(&Some(true))
            || !self.optional_dependencies.is_empty()
            || !self.peer_dependencies.is_empty()
            || self.name.as_deref().is_some_and(|n| n != name)
        {
            return Err(ProvenanceError);
        }
        let version = self.version.ok_or(ProvenanceError)?;
        node_semver::Version::parse(&version).map_err(|_| ProvenanceError)?;
        let resolved = self.resolved.ok_or(ProvenanceError)?;
        verify_tarball_url(&resolved)?;
        let integrity = self.integrity.ok_or(ProvenanceError)?;
        verify_integrity(&integrity)?;
        Ok(LockedPublication {
            name: name.to_owned(),
            path,
            version,
            resolved,
            integrity,
            dependencies: self.dependencies,
            dev: self.dev.unwrap_or(false),
        })
    }
}

impl LegacyEntry {
    fn matches(&self, record: &LockedPublication) -> bool {
        self.version == record.version
            && self.resolved == record.resolved
            && self.integrity == record.integrity
            && self.requires == record.dependencies
            && self.dev.unwrap_or(false) == record.dev
            && ![
                self.link,
                self.optional,
                self.dev_optional,
                self.peer,
                self.extraneous,
                self.bundled,
                self.in_bundle,
            ]
            .contains(&Some(true))
    }
}

// npm v2 duplicates the package graph. Require a one-to-one match between the
// legacy tree and the path-indexed entries, including nested installations.
fn verify_legacy(
    records: &[LockedPublication],
    dependencies: Option<&BTreeMap<String, LegacyEntry>>,
) -> Result<(), ProvenanceError> {
    let paths: BTreeMap<&str, &LockedPublication> =
        records.iter().map(|r| (r.path.as_str(), r)).collect();
    let mut pending: Vec<(String, &LegacyEntry)> = dependencies
        .into_iter()
        .flat_map(|deps| {
            deps.iter()
                .map(|(name, entry)| (format!("node_modules/{name}"), entry))
        })
        .collect();
    let mut visited = BTreeSet::new();
    while let Some((path, entry)) = pending.pop() {
        let record = paths.get(path.as_str()).ok_or(ProvenanceError)?;
        if !visited.insert(path.clone()) || !entry.matches(record) {
            return Err(ProvenanceError);
        }
        for (name, child) in &entry.dependencies {
            pending.push((format!("{path}/node_modules/{name}"), child));
        }
    }
    if visited.len() != records.len() {
        return Err(ProvenanceError);
    }
    Ok(())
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
        result.push(entry.into_publication(path)?);
    }
    if lock.lockfile_version == 2 {
        verify_legacy(&result, lock.dependencies.as_ref())?;
    }
    Ok(result)
}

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

impl Root {
    fn has_unsupported_edges(&self) -> bool {
        !self.optional_dependencies.is_empty()
            || !self.peer_dependencies.is_empty()
            || self.bundle_dependencies.is_some()
            || self.bundled_dependencies.is_some()
    }
}

fn verified_root(manifest: &[u8], lock: &[u8]) -> Result<Root, ProvenanceError> {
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
        || manifest.has_unsupported_edges()
        || root.has_unsupported_edges()
    {
        return Err(ProvenanceError);
    }
    Ok(root)
}

// npm resolves the nearest installed copy. Stop at that version even when
// only a higher ancestor would satisfy the requested range.
fn resolve_dependency<'a>(
    paths: &BTreeMap<&str, &'a LockedPublication>,
    mut parent: Option<&str>,
    name: &str,
    requirement: &str,
) -> Result<&'a LockedPublication, ProvenanceError> {
    let root = format!("node_modules/{name}");
    if package_name(&root)? != name {
        return Err(ProvenanceError);
    }
    while let Some(base) = parent {
        let candidate = format!("{base}/{root}");
        if let Some(record) = paths.get(candidate.as_str()) {
            check_requirement(record, requirement)?;
            return Ok(record);
        }
        parent = base
            .rsplit_once("/node_modules/")
            .map(|(ancestor, _)| ancestor);
    }
    let record = paths.get(root.as_str()).ok_or(ProvenanceError)?;
    check_requirement(record, requirement)?;
    Ok(record)
}

/// Verify root declarations, ordinary dependency edges and reachability.
///
/// Optional, peer, bundled, alias and non-registry dependencies are unsupported.
pub fn verify_dependency_graph(
    records: &[LockedPublication],
    manifest: &[u8],
    lock: &[u8],
) -> Result<(), ProvenanceError> {
    let root = verified_root(manifest, lock)?;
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
        let record = resolve_dependency(&paths, None, name, requirement)?;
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
            let resolved = resolve_dependency(&paths, Some(&record.path), name, requirement)?;
            pending.push((resolved, dev));
        }
    }
    verify_reachability(records, &production, &development)
}

fn verify_reachability(
    records: &[LockedPublication],
    production: &BTreeSet<&str>,
    development: &BTreeSet<&str>,
) -> Result<(), ProvenanceError> {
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

/// Identify hoisted leaves with a single incoming edge from a direct dependency.
/// The returned value is the parent name and its original range. Publication
/// identity still needs to be verified against the trusted registry.
pub fn hoisted_leaves(
    manifest: &[u8],
    lock: &[u8],
) -> Result<BTreeMap<String, (String, String)>, ProvenanceError> {
    let records = locked_publications(lock)?;
    if records.len() > 256 {
        return Err(ProvenanceError);
    }
    verify_dependency_graph(&records, manifest, lock)?;
    let root = verified_root(manifest, lock)?;

    let mut incoming = BTreeMap::<_, Vec<_>>::new();
    let mut count = BTreeMap::<_, usize>::new();
    for record in &records {
        *count.entry(&record.name).or_default() += 1;
        for (child, requirement) in &record.dependencies {
            incoming
                .entry(child)
                .or_default()
                .push((record, requirement));
        }
    }
    let mut leaves = BTreeMap::new();
    for child in &records {
        let Some([(parent, range)]) = incoming.get(&child.name).map(Vec::as_slice) else {
            continue;
        };
        if count.get(&child.name) == Some(&1) && root.supports_leaf(parent, child, range) {
            leaves.insert(child.name.clone(), (parent.name.clone(), (*range).clone()));
        }
    }
    Ok(leaves)
}

impl Root {
    fn supports_leaf(
        &self,
        parent: &LockedPublication,
        child: &LockedPublication,
        range: &str,
    ) -> bool {
        let direct = |name: &str| {
            self.dependencies.contains_key(name) || self.dev_dependencies.contains_key(name)
        };
        !direct(&child.name)
            && child.dependencies.is_empty()
            && child.path == format!("node_modules/{}", child.name)
            && direct(&parent.name)
            && parent.path == format!("node_modules/{}", parent.name)
            && node_semver::Version::parse(range.trim_start_matches('=')).is_err()
    }
}
