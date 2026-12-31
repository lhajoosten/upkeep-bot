//! Bounded, offline inventory of committed Cargo workspace and lockfile declarations.
use super::{inventory::sha256, open_root, read_manifest};
use cap_std::fs::Dir;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};
use toml::{Table, Value};
use upkeep_core::portable_path;

const MAX_INPUTS: usize = 512;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const SECTIONS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// Cargo inventory failures omit untrusted requirement strings and URLs.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CargoError {
    /// A bounded repository-relative manifest cannot be opened.
    #[error("cannot read bounded Cargo workspace inputs")]
    Input,
    /// Unsupported or ambiguous workspace or dependency declarations.
    #[error("unsupported or ambiguous Cargo workspace declaration")]
    Manifest,
    /// An unsupported lockfile origin or ambiguous registry package was found.
    #[error("invalid or unsupported Cargo.lock registry resolution")]
    Lock,
}

type Result<T> = std::result::Result<T, CargoError>;

/// One verified registry declaration and its resolved version.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct CargoDependency {
    /// Repository-relative file that owns the declared dependency.
    #[serde(serialize_with = "portable_path::path")]
    pub manifest: PathBuf,
    /// Exact TOML table path, preserving target-specific section names.
    pub group: Vec<String>,
    /// Alias used in the manifest.
    pub alias: String,
    /// Registry package identity.
    pub name: String,
    /// Cargo requirement, including any exact pin or range syntax.
    pub requirement: String,
    /// Resolved registry version.
    pub version: String,
}

/// Complete Cargo workspace evidence. Paths are relative to the repository.
#[derive(Debug, Serialize)]
pub struct CargoInventory {
    /// Manifest files included in the resolved workspace and path graph.
    #[serde(serialize_with = "portable_path::paths")]
    pub manifests: Vec<PathBuf>,
    /// Registry declarations bound to the workspace lockfile.
    pub dependencies: Vec<CargoDependency>,
    /// Digests for every manifest and the workspace lock.
    #[serde(serialize_with = "portable_path::map")]
    pub input_sha256: BTreeMap<PathBuf, String>,
    /// Repository-relative workspace lockfile.
    #[serde(serialize_with = "portable_path::path")]
    pub lockfile: PathBuf,
    /// Exact Rust toolchain channel when pinned in the repository.
    pub toolchain: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Lock {
    version: u8,
    #[serde(default)]
    package: Vec<Locked>,
}

#[derive(Debug, Deserialize)]
struct Locked {
    name: String,
    version: String,
    source: Option<String>,
    checksum: Option<String>,
    #[serde(default)]
    dependencies: Vec<String>,
    replace: Option<String>,
}

impl Locked {
    fn validate(&self) -> Result<()> {
        if !valid_name(&self.name)
            || Version::parse(&self.version).is_err()
            || self.replace.is_some()
        {
            return Err(CargoError::Lock);
        }
        match self.source.as_deref() {
            None if self.checksum.is_none() => Ok(()),
            Some("registry+https://github.com/rust-lang/crates.io-index")
                if self.checksum.as_ref().is_some_and(|checksum| {
                    checksum.len() == 64 && checksum.bytes().all(|b| b.is_ascii_hexdigit())
                }) =>
            {
                Ok(())
            }
            _ => Err(CargoError::Lock),
        }
    }
}

impl Lock {
    fn parse(text: &str) -> Result<Self> {
        let lock: Self = toml::from_str(text).map_err(|_| CargoError::Lock)?;
        if !matches!(lock.version, 3 | 4) || lock.package.len() > super::MAX_RECORDS {
            return Err(CargoError::Lock);
        }
        let mut keys = BTreeSet::new();
        for package in &lock.package {
            package.validate()?;
            if !keys.insert((&package.name, &package.version, &package.source)) {
                return Err(CargoError::Lock);
            }
        }
        Ok(lock)
    }

    fn local(&self, name: &str, version: &str) -> Result<&Locked> {
        self.package
            .iter()
            .find(|p| p.source.is_none() && p.name == name && p.version == version)
            .ok_or(CargoError::Lock)
    }

    fn resolved(
        &self,
        owner: &Locked,
        dependency: &str,
        requirement: &str,
        allow_absent: bool,
    ) -> Result<Option<String>> {
        let constraint = VersionReq::parse(requirement).map_err(|_| CargoError::Manifest)?;
        let mut matches = BTreeSet::new();
        let mut found = false;
        for edge in &owner.dependencies {
            let mut fields = edge.split_ascii_whitespace();
            if fields.next() != Some(dependency) {
                continue;
            }
            found = true;
            let version = edge_version(fields)?;
            matches.extend(self.matching_registry(dependency, version, &constraint));
        }
        if !found && allow_absent {
            return Ok(None);
        }
        if matches.len() != 1 {
            return Err(CargoError::Lock);
        }
        Ok(matches.pop_first().cloned())
    }

    fn matching_registry<'a>(
        &'a self,
        name: &'a str,
        version: Option<&str>,
        constraint: &VersionReq,
    ) -> impl Iterator<Item = &'a String> {
        self.package
            .iter()
            .filter(move |package| {
                package.source.is_some()
                    && package.name == name
                    && version.is_none_or(|v| v == package.version)
                    && Version::parse(&package.version).is_ok_and(|v| constraint.matches(&v))
            })
            .map(|package| &package.version)
    }
}

fn edge_version<'a>(mut fields: impl Iterator<Item = &'a str>) -> Result<Option<&'a str>> {
    let version = fields.next();
    let source = fields.next();
    if fields.next().is_some()
        || source.is_some_and(|s| s != "(registry+https://github.com/rust-lang/crates.io-index)")
    {
        return Err(CargoError::Lock);
    }
    Ok(version)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Normalize a literal repository-relative path, allowing internal parent traversal only for local paths.
fn normalize(parent: &Path, child: &Path) -> Result<PathBuf> {
    let mut path = parent.to_path_buf();
    for component in child.components() {
        match component {
            Component::CurDir => (),
            Component::ParentDir if path.pop() => (),
            Component::Normal(name)
                if name.to_str().is_some_and(|s| {
                    !s.starts_with('.')
                        && !s.contains(['\\', '*', '?', '[', ']'])
                        && !s.chars().any(char::is_control)
                }) =>
            {
                path.push(name)
            }
            _ => return Err(CargoError::Input),
        }
    }
    if path.components().count() > super::MAX_DEPTH {
        return Err(CargoError::Input);
    }
    Ok(path)
}

struct Inputs<'a> {
    exclusions: &'a [PathBuf],
    dir: &'a Dir,
    hashes: BTreeMap<PathBuf, String>,
    total: usize,
}

impl Inputs<'_> {
    fn read(&mut self, path: &Path) -> Result<String> {
        if super::excluded_path(path, self.exclusions)
            || self.hashes.len() >= MAX_INPUTS
            || self.hashes.contains_key(path)
        {
            return Err(CargoError::Input);
        }
        for parent in path
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
        {
            if !self.dir.symlink_metadata(parent).is_ok_and(|m| m.is_dir()) {
                return Err(CargoError::Input);
            }
        }
        let text = read_manifest(self.dir, path).map_err(|_| CargoError::Input)?;
        self.total += text.len();
        if self.total > MAX_BYTES {
            return Err(CargoError::Input);
        }
        self.hashes.insert(path.into(), sha256(&text));
        Ok(text)
    }

    fn manifest(&mut self, path: &Path) -> Result<Table> {
        let text = self.read(path)?;
        let table: Table = toml::from_str(&text).map_err(|_| CargoError::Manifest)?;
        if ["patch", "replace"]
            .iter()
            .any(|key| table.contains_key(*key))
        {
            return Err(CargoError::Manifest);
        }
        Ok(table)
    }
}

fn table<'a>(table: &'a Table, key: &str) -> Result<Option<&'a Table>> {
    table
        .get(key)
        .map(|v| v.as_table().ok_or(CargoError::Manifest))
        .transpose()
}

fn sections(manifest: &Table) -> Result<Vec<(Vec<String>, &Table)>> {
    let mut result = Vec::new();
    for key in SECTIONS {
        if let Some(section) = table(manifest, key)? {
            result.push((vec![key.into()], section));
        }
    }
    for (target, value) in table(manifest, "target")?.into_iter().flatten() {
        let target_table = value.as_table().ok_or(CargoError::Manifest)?;
        for key in SECTIONS {
            if let Some(section) = table(target_table, key)? {
                result.push((vec!["target".into(), target.clone(), key.into()], section));
            }
        }
    }
    Ok(result)
}

fn inherited(value: &Value) -> bool {
    value
        .as_table()
        .and_then(|t| t.get("workspace"))
        .and_then(Value::as_bool)
        == Some(true)
}

fn workspace_dependency<'a>(value: &'a Value, alias: &str, root: &'a Table) -> Result<&'a Value> {
    if inherited(value) {
        let workspace = table(root, "workspace")?.ok_or(CargoError::Manifest)?;
        let deps = table(workspace, "dependencies")?.ok_or(CargoError::Manifest)?;
        return deps.get(alias).ok_or(CargoError::Manifest);
    }
    Ok(value)
}

fn local_path(value: &Value) -> Result<Option<&str>> {
    let Some(detail) = value.as_table() else {
        return Ok(None);
    };
    if ["git", "registry", "registry-index", "branch", "tag", "rev"]
        .iter()
        .any(|key| detail.contains_key(*key))
    {
        return Err(CargoError::Manifest);
    }
    detail
        .get("path")
        .map(|v| v.as_str().ok_or(CargoError::Manifest))
        .transpose()
}

fn workspace_members(root: &Table, workspace: &Path) -> Result<Vec<PathBuf>> {
    let Some(config) = table(root, "workspace")? else {
        return Ok(Vec::new());
    };
    let Some(members) = config.get("members") else {
        return Ok(Vec::new());
    };
    members
        .as_array()
        .ok_or(CargoError::Manifest)?
        .iter()
        .map(|member| {
            let member = member.as_str().ok_or(CargoError::Manifest)?;
            normalize(workspace, Path::new(member)).map(|path| path.join("Cargo.toml"))
        })
        .collect()
}

fn path_dependencies(
    manifest: &Path,
    contents: &Table,
    root: &Table,
    workspace: &Path,
) -> Result<Vec<PathBuf>> {
    let mut result = Vec::new();
    for (_, section) in sections(contents)? {
        for (alias, value) in section {
            let dependency = workspace_dependency(value, alias, root)?;
            let Some(path) = local_path(dependency)? else {
                continue;
            };
            let parent = if inherited(value) {
                workspace
            } else {
                manifest.parent().ok_or(CargoError::Manifest)?
            };
            result.push(normalize(parent, Path::new(path))?.join("Cargo.toml"));
        }
    }
    Ok(result)
}

fn load_manifests(inputs: &mut Inputs<'_>, workspace: &Path) -> Result<BTreeMap<PathBuf, Table>> {
    let root_path = workspace.join("Cargo.toml");
    let root = inputs.manifest(&root_path)?;
    let mut pending = workspace_members(&root, workspace)?;
    pending.extend(path_dependencies(&root_path, &root, &root, workspace)?);
    let mut manifests = BTreeMap::new();
    while let Some(path) = pending.pop() {
        if path == root_path || manifests.contains_key(&path) {
            continue;
        }
        let contents = inputs.manifest(&path)?;
        if contents.contains_key("workspace") {
            return Err(CargoError::Manifest);
        }
        pending.extend(path_dependencies(&path, &contents, &root, workspace)?);
        if pending.len() > super::MAX_RECORDS {
            return Err(CargoError::Input);
        }
        manifests.insert(path, contents);
    }
    manifests.insert(root_path, root);
    Ok(manifests)
}

fn package_identity<'a>(
    manifest: &'a Table,
    workspace: &'a Table,
) -> Result<Option<(&'a str, &'a str)>> {
    let Some(package) = table(manifest, "package")? else {
        return Ok(None);
    };
    let name = package
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| valid_name(s))
        .ok_or(CargoError::Manifest)?;
    let version = package.get("version").ok_or(CargoError::Manifest)?;
    let version = if inherited(version) {
        let root = table(workspace, "workspace")?.ok_or(CargoError::Manifest)?;
        table(root, "package")?
            .and_then(|p| p.get("version"))
            .ok_or(CargoError::Manifest)?
    } else {
        version
    };
    let version = version
        .as_str()
        .filter(|v| Version::parse(v).is_ok())
        .ok_or(CargoError::Manifest)?;
    Ok(Some((name, version)))
}

fn registry_requirement<'a>(
    alias: &'a str,
    value: &'a Value,
) -> Result<Option<(&'a str, &'a str)>> {
    if local_path(value)?.is_some() {
        return Ok(None);
    }
    let (name, requirement) = if let Some(requirement) = value.as_str() {
        (alias, requirement)
    } else {
        let detail = value.as_table().ok_or(CargoError::Manifest)?;
        let name = detail
            .get("package")
            .map(|v| v.as_str().ok_or(CargoError::Manifest))
            .transpose()?
            .unwrap_or(alias);
        let version = detail
            .get("version")
            .and_then(Value::as_str)
            .ok_or(CargoError::Manifest)?;
        (name, version)
    };
    if !valid_name(alias)
        || !valid_name(name)
        || requirement.len() > super::MAX_REQUIREMENT_BYTES
        || VersionReq::parse(requirement).is_err()
    {
        return Err(CargoError::Manifest);
    }
    Ok(Some((name, requirement)))
}

fn external_dependency(path: &Path, root_path: &Path, root: &Table) -> bool {
    path != root_path
        && (!root.contains_key("workspace")
            || !path.starts_with(root_path.parent().unwrap_or(Path::new(""))))
}

fn allow_absent(value: &Value, group: &[String], external: bool) -> bool {
    external
        && (group
            .last()
            .is_some_and(|group| group == "dev-dependencies")
            || value.get("optional").and_then(Value::as_bool) == Some(true))
}

fn resolve_manifest(
    path: &Path,
    manifest: &Table,
    root_path: &Path,
    root: &Table,
    lock: &Lock,
) -> Result<Vec<CargoDependency>> {
    let Some((name, version)) = package_identity(manifest, root)? else {
        return Ok(Vec::new());
    };
    let context = ResolutionContext {
        owner: lock.local(name, version)?,
        lock,
        path,
        root_path,
        root,
        external: external_dependency(path, root_path, root),
    };
    let mut result = Vec::new();
    for (group, section) in sections(manifest)? {
        for (alias, value) in section {
            if let Some(dep) = context.dependency(&group, alias, value)? {
                result.push(dep);
            }
        }
    }
    Ok(result)
}

struct ResolutionContext<'a> {
    owner: &'a Locked,
    lock: &'a Lock,
    path: &'a Path,
    root_path: &'a Path,
    root: &'a Table,
    external: bool,
}

impl ResolutionContext<'_> {
    fn dependency(
        &self,
        group: &[String],
        alias: &str,
        value: &Value,
    ) -> Result<Option<CargoDependency>> {
        let spec = workspace_dependency(value, alias, self.root)?;
        let Some((name, requirement)) = registry_requirement(alias, spec)? else {
            return Ok(None);
        };
        let Some(version) = self.lock.resolved(
            self.owner,
            name,
            requirement,
            allow_absent(value, group, self.external),
        )?
        else {
            return Ok(None);
        };
        let (manifest, group) = if inherited(value) {
            (
                self.root_path.into(),
                vec!["workspace".into(), "dependencies".into()],
            )
        } else {
            (self.path.into(), group.to_vec())
        };
        Ok(Some(CargoDependency {
            manifest,
            group,
            alias: alias.into(),
            name: name.into(),
            requirement: requirement.into(),
            version,
        }))
    }
}

fn toolchain(inputs: &mut Inputs<'_>, workspace: &Path) -> Result<Option<String>> {
    for directory in workspace.ancestors() {
        let plain = directory.join("rust-toolchain");
        let toml = directory.join("rust-toolchain.toml");
        let mut present = Vec::new();
        for path in [plain, toml] {
            match inputs.dir.symlink_metadata(&path) {
                Ok(_) => present.push(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err(CargoError::Input),
            }
        }
        match &present[..] {
            [] => continue,
            [path] => {
                let text = inputs.read(path)?;
                return parse_toolchain(path, &text);
            }
            _ => return Err(CargoError::Manifest),
        }
    }
    Ok(None)
}

fn parse_toolchain(path: &Path, text: &str) -> Result<Option<String>> {
    let channel = if path.ends_with("rust-toolchain.toml") {
        let doc: Table = toml::from_str(text).map_err(|_| CargoError::Manifest)?;
        let configured = table(&doc, "toolchain")?.ok_or(CargoError::Manifest)?;
        if configured.contains_key("path") {
            return Err(CargoError::Manifest);
        }
        configured
            .get("channel")
            .and_then(Value::as_str)
            .ok_or(CargoError::Manifest)?
            .to_owned()
    } else {
        text.trim().to_owned()
    };
    if channel == "stable" {
        return Ok(None);
    }
    let version = Version::parse(&channel).map_err(|_| CargoError::Manifest)?;
    if !version.pre.is_empty() || !version.build.is_empty() || version.to_string() != channel {
        return Err(CargoError::Manifest);
    }
    Ok(Some(channel))
}

fn collect_dependencies(
    manifests: &BTreeMap<PathBuf, Table>,
    root_path: &Path,
    lock: &Lock,
) -> Result<BTreeSet<CargoDependency>> {
    let root = manifests.get(root_path).ok_or(CargoError::Manifest)?;
    let mut dependencies = BTreeSet::new();
    for (path, manifest) in manifests {
        dependencies.extend(resolve_manifest(path, manifest, root_path, root, lock)?);
        if dependencies.len() > super::MAX_RECORDS {
            return Err(CargoError::Input);
        }
    }
    // Inherited declarations must resolve to one version across all member consumers.
    let mut owners = BTreeSet::new();
    for dep in &dependencies {
        if !owners.insert((&dep.manifest, &dep.group, &dep.alias)) {
            return Err(CargoError::Lock);
        }
    }
    Ok(dependencies)
}

/// Read an explicitly selected root or nested Cargo workspace with no process or registry I/O.
pub fn cargo_inventory(repo: &Path, workspace: &Path) -> Result<CargoInventory> {
    let workspace = normalize(Path::new(""), workspace)?;
    let (_, dir) = open_root(repo).map_err(|_| CargoError::Input)?;
    inventory_at(&dir, &workspace, &[])
}
pub(super) fn inventory_at(
    dir: &Dir,
    workspace: &Path,
    exclusions: &[PathBuf],
) -> Result<CargoInventory> {
    let mut inputs = Inputs {
        dir,
        exclusions,
        hashes: BTreeMap::new(),
        total: 0,
    };
    let lockfile = workspace.join("Cargo.lock");
    let lock = Lock::parse(&inputs.read(&lockfile)?)?;
    let toolchain = toolchain(&mut inputs, workspace)?;
    let manifests = load_manifests(&mut inputs, workspace)?;
    let root_path = workspace.join("Cargo.toml");
    let dependencies = collect_dependencies(&manifests, &root_path, &lock)?;
    Ok(CargoInventory {
        manifests: manifests.into_keys().collect(),
        dependencies: dependencies.into_iter().collect(),
        input_sha256: inputs.hashes,
        lockfile,
        toolchain,
    })
}
