//! Offline inventory of pnpm v9 workspaces and standalone projects.
use super::{
    MAX_RECORDS, MAX_REQUIREMENT_BYTES, inventory::sha256, npm::valid_name, read_manifest,
};
use cap_std::fs::Dir;
use js_semver::{Range, Version};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use thiserror::Error;

mod inputs;
use inputs::{Lock, Manifest, Resolution, Workspace};

/// A complete inventory bound to the exact bytes of all participating inputs.
#[derive(Debug, Serialize)]
pub struct PnpmInventory {
    /// Portable paths to root and selected package manifests.
    pub manifests: Vec<String>,
    /// Direct declarations, including local workspace edges.
    pub dependencies: Vec<PnpmDependency>,
    /// Lowercase SHA-256 by portable relative path, including workspace and lock.
    pub input_sha256: BTreeMap<String, String>,
}

/// One declaration matched to a pnpm importer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PnpmDependency {
    /// Relative path to the declaring package.json.
    pub manifest: String,
    /// Dependency section.
    pub group: String,
    /// Declared package name.
    pub name: String,
    /// Exact declaration including any protocol.
    pub requirement: String,
    /// Effective range or workspace selector without its protocol.
    pub constraint: String,
    /// Exact locked version, or local package version for a workspace edge.
    pub version: String,
    /// Catalog owner, including "default" for catalog:.
    pub catalog: Option<String>,
    /// Relative path to the local target manifest. Never a registry update.
    pub workspace: Option<String>,
}

/// Incomplete inventories fail atomically without echoing untrusted input.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PnpmError {
    /// A required file could not be read safely.
    #[error("cannot read complete pnpm workspace within scan boundary and limits")]
    Discovery,
    /// Unsupported or invalid workspace configuration.
    #[error("invalid pnpm-workspace.yaml, unsupported package patterns or ambiguous catalogs")]
    Workspace,
    /// Invalid or unsupported declarations.
    #[error("invalid package.json, duplicate package identity or unsupported pnpm requirement")]
    Manifest,
    /// Missing or inconsistent importer resolution.
    #[error(
        "invalid or stale pnpm-lock.yaml, expected v9 importers matching workspace declarations"
    )]
    Lock,
    /// Inconsistent workspace edge.
    #[error("workspace dependency must link to the matching local package and version")]
    Link,
}

type Result<T> = std::result::Result<T, PnpmError>;

/// Discover a pnpm workspace without invoking pnpm, fetching dependencies or writing files.
/// Unsupported protocols and inconsistent lock data abort the entire inventory.
pub fn pnpm_inventory(root: &Path) -> Result<PnpmInventory> {
    let (path, dir) = super::open_root(root).map_err(|_| PnpmError::Discovery)?;
    inventory_at(path, dir, &[])
}
pub(super) fn inventory_at(
    path: std::path::PathBuf,
    dir: Dir,
    exclusions: &[std::path::PathBuf],
) -> Result<PnpmInventory> {
    if [
        "package.json",
        "pnpm-lock.yaml",
        "pnpm-workspace.yaml",
        ".npmrc",
    ]
    .iter()
    .any(|p| super::excluded_path(Path::new(p), exclusions))
    {
        return Err(PnpmError::Discovery);
    }
    let mut hashes = BTreeMap::new();
    let (workspace, paths) = workspace_inputs(path, &dir, &mut hashes, exclusions)?;
    optional_npmrc(&dir, &mut hashes)?;
    let lock = Lock::parse(&read(&dir, "pnpm-lock.yaml", &mut hashes)?)?;
    let mut manifests = BTreeMap::new();
    let mut bytes = 0;
    for file in &paths {
        let contents = read(&dir, file, &mut hashes)?;
        bytes += contents.len();
        if bytes > 32 * 1024 * 1024 {
            return Err(PnpmError::Discovery);
        }
        let manifest = Manifest::parse(&contents)?;
        manifests.insert(importer(file), manifest);
    }
    let dependencies = resolve(&workspace, &lock, &manifests)?;
    Ok(PnpmInventory {
        manifests: paths,
        dependencies,
        input_sha256: hashes,
    })
}

fn optional_npmrc(dir: &Dir, hashes: &mut BTreeMap<String, String>) -> Result<()> {
    match dir.symlink_metadata(".npmrc") {
        Ok(_) => {
            read(dir, ".npmrc", hashes)?;
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(PnpmError::Discovery),
    }
}

fn workspace_inputs(
    path: std::path::PathBuf,
    dir: &Dir,
    hashes: &mut BTreeMap<String, String>,
    exclusions: &[std::path::PathBuf],
) -> Result<(Workspace, Vec<String>)> {
    match dir.symlink_metadata("pnpm-workspace.yaml") {
        Ok(_) => {
            let workspace = Workspace::parse(&read(dir, "pnpm-workspace.yaml", hashes)?)?;
            let paths = workspace.discover(path, dir, exclusions)?;
            Ok((workspace, paths))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            verify_standalone(dir)?;
            Ok((Workspace::standalone(), vec!["package.json".into()]))
        }
        Err(_) => Err(PnpmError::Discovery),
    }
}

/// Verify that the explicit workspace definition is safe for offline preparation.
/// Inventory accepts additional data-only settings that may enable side effects in pnpm.
pub fn pnpm_preparation_workspace(text: &str) -> Result<()> {
    if pnpm_workspace_requires_skill_control(text)? {
        return Err(PnpmError::Workspace);
    }
    Ok(())
}

/// Validate the strict workspace shape and report whether preparation must disable skill linking.
pub fn pnpm_workspace_requires_skill_control(text: &str) -> Result<bool> {
    Ok(Workspace::parse(text)?.requires_skill_control())
}

/// Ensure every locked package has a canonical public-registry identity and integrity.
/// Unlike inventory this validates transitive and package-manager lock entries too.
pub fn pnpm_preparation_lock(text: &str) -> Result<()> {
    Lock::validate_preparation(text)
}

fn verify_standalone(dir: &Dir) -> Result<()> {
    for competing in [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ] {
        match dir.symlink_metadata(competing) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(PnpmError::Lock),
        }
    }
    Ok(())
}

fn read(dir: &Dir, file: &str, hashes: &mut BTreeMap<String, String>) -> Result<String> {
    let text = read_manifest(dir, Path::new(file)).map_err(|_| PnpmError::Discovery)?;
    hashes.insert(file.to_owned(), sha256(&text));
    Ok(text)
}

fn importer(file: &str) -> &str {
    file.strip_suffix("/package.json").unwrap_or(".")
}

fn file_name(path: &str) -> String {
    if path == "." {
        "package.json".into()
    } else {
        format!("{path}/package.json")
    }
}

struct Context<'a> {
    workspace: &'a Workspace,
    lock: &'a Lock,
    locals: BTreeMap<&'a str, (&'a str, &'a Manifest)>,
}

fn resolve(
    workspace: &Workspace,
    lock: &Lock,
    manifests: &BTreeMap<&str, Manifest>,
) -> Result<Vec<PnpmDependency>> {
    if !lock
        .importers
        .keys()
        .map(String::as_str)
        .eq(manifests.keys().copied())
    {
        return Err(PnpmError::Lock);
    }
    let mut locals = BTreeMap::new();
    for (&path, package) in manifests {
        if let Some(name) = package.name.as_deref()
            && locals.insert(name, (path, package)).is_some()
        {
            return Err(PnpmError::Manifest);
        }
    }
    let context = Context {
        workspace,
        lock,
        locals,
    };
    let mut records = Vec::new();
    for (&path, package) in manifests {
        context.collect(path, package, &mut records)?;
    }
    context.check_catalogs(&records)?;
    Ok(records)
}

impl Context<'_> {
    fn collect(
        &self,
        path: &str,
        package: &Manifest,
        records: &mut Vec<PnpmDependency>,
    ) -> Result<()> {
        let importer = self.lock.importers.get(path).ok_or(PnpmError::Lock)?;
        let mut names = BTreeSet::new();
        for (group, declared, locked) in [
            (
                "dependencies",
                &package.dependencies,
                &importer.dependencies,
            ),
            (
                "devDependencies",
                &package.dev_dependencies,
                &importer.dev_dependencies,
            ),
            (
                "optionalDependencies",
                &package.optional_dependencies,
                &importer.optional_dependencies,
            ),
        ] {
            if !declared.keys().eq(locked.keys()) {
                return Err(PnpmError::Lock);
            }
            for (name, spec) in declared {
                if records.len() >= MAX_RECORDS || !names.insert(name) {
                    return Err(PnpmError::Manifest);
                }
                let resolution = locked.get(name).ok_or(PnpmError::Lock)?;
                records.push(self.resolve_one(path, group, (name, spec), resolution)?);
            }
        }
        Ok(())
    }

    fn resolve_one(
        &self,
        path: &str,
        group: &str,
        (name, spec): (&str, &str),
        locked: &Resolution,
    ) -> Result<PnpmDependency> {
        if !valid_name(name) || name.len() + spec.len() > MAX_REQUIREMENT_BYTES {
            return Err(PnpmError::Manifest);
        }
        if spec != locked.specifier {
            return Err(PnpmError::Lock);
        }
        let mut item = PnpmDependency {
            manifest: file_name(path),
            name: name.into(),
            group: group.into(),
            requirement: spec.into(),
            constraint: spec.into(),
            version: String::new(),
            catalog: None,
            workspace: None,
        };
        if let Some(selector) = spec.strip_prefix("workspace:") {
            self.link(path, &mut item, selector, locked)?;
        } else {
            self.registry(&mut item, locked)?;
        }
        Ok(item)
    }

    fn link(
        &self,
        path: &str,
        item: &mut PnpmDependency,
        selector: &str,
        locked: &Resolution,
    ) -> Result<()> {
        let &(target, package) = self.locals.get(item.name.as_str()).ok_or(PnpmError::Link)?;
        let version = package.version.as_deref().ok_or(PnpmError::Link)?;
        if path == target || locked.version != format!("link:{}", relative(path, target)) {
            return Err(PnpmError::Link);
        }
        if !matches!(selector, "*" | "^" | "~") && !satisfies(selector, version) {
            return Err(PnpmError::Link);
        }
        item.constraint = selector.into();
        item.workspace = Some(file_name(target));
        item.version = version.into();
        Ok(())
    }

    fn registry(&self, item: &mut PnpmDependency, locked: &Resolution) -> Result<()> {
        let name = &item.name;
        let version = self.lock.registry_version(name, &locked.version)?;
        if let Some(key) = item.requirement.strip_prefix("catalog:") {
            let key = if key.is_empty() { "default" } else { key };
            let constraint = self
                .workspace
                .catalogs
                .get(key)
                .and_then(|c| c.get(name))
                .ok_or(PnpmError::Workspace)?;
            let entry = self
                .lock
                .catalogs
                .get(key)
                .and_then(|c| c.get(name))
                .ok_or(PnpmError::Lock)?;
            if entry.specifier != *constraint || entry.version != version {
                return Err(PnpmError::Lock);
            }
            item.catalog = Some(key.into());
            item.constraint = constraint.clone();
        }
        if !satisfies(&item.constraint, version) {
            return Err(PnpmError::Lock);
        }
        item.version = version.into();
        Ok(())
    }

    fn check_catalogs(&self, records: &[PnpmDependency]) -> Result<()> {
        let used: BTreeSet<_> = records
            .iter()
            .filter_map(|r| Some((r.catalog.as_ref()?, &r.name)))
            .collect();
        for (key, catalog) in &self.lock.catalogs {
            if catalog.is_empty() || catalog.keys().any(|name| !used.contains(&(key, name))) {
                return Err(PnpmError::Lock);
            }
        }
        Ok(())
    }
}

fn parse_range(range: &str) -> Option<Range> {
    if range.trim().is_empty()
        || range.len() > MAX_REQUIREMENT_BYTES
        || range.contains([':', '/', '@'])
    {
        return None;
    }
    Range::parse(range).ok()
}

fn satisfies(range: &str, version: &str) -> bool {
    let (Some(range), Ok(parsed)) = (parse_range(range), Version::parse(version)) else {
        return false;
    };
    parsed.to_string() == version && range.satisfies(&parsed)
}

// Compare against a canonical link computed only from discovered workspace paths.
// Never use a lockfile link as a filesystem path.
fn relative(from: &str, to: &str) -> String {
    let parts = |s: &str| {
        s.split('/')
            .filter(|p| *p != ".")
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (source, target) = (parts(from), parts(to));
    let common = source
        .iter()
        .zip(&target)
        .take_while(|(a, b)| a == b)
        .count();
    std::iter::repeat_n("..", source.len() - common)
        .chain(target[common..].iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join("/")
}
