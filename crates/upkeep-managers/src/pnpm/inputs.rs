//! Strict parsers and workspace selection for pnpm inventory.
use super::{BTreeMap, Dir, MAX_REQUIREMENT_BYTES, Path, PnpmError, Result, Version, valid_name};
use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, Visitor},
};
use std::{fmt, path::PathBuf};

type Map<V> = BTreeMap<String, V>;

fn documents<'a, T: Deserialize<'a>>(text: &'a str) -> Result<Vec<T>> {
    let options = serde_saphyr::options! {
        with_snippet: false,
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
        reject_unsupported_tags: true,
        budget: serde_saphyr::budget! {
            max_depth: 32, max_aliases: 0, max_documents: 2,
            max_events: 150_000, max_total_scalar_bytes: 1024 * 1024,
        },
    };
    serde_saphyr::from_str_multiple_with_options::<T, _>(text, options).map_err(|_| PnpmError::Lock)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Workspace {
    #[serde(default)]
    packages: Vec<String>,
    catalog: Option<Map<String>>,
    #[serde(default)]
    pub catalogs: Map<Map<String>>,
    #[serde(rename = "allowBuilds")]
    _allow_builds: Option<Map<bool>>,
    #[serde(rename = "engineStrict")]
    _engine_strict: Option<bool>,
    #[serde(rename = "saveExact")]
    _save_exact: Option<bool>,
    #[serde(rename = "minimumReleaseAgeExclude")]
    _minimum_release_age_exclude: Option<Vec<String>>,
    permissions: Option<Map<Permission>>,
    skills: Option<Skills>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Permission {
    #[serde(rename = "build")]
    _build: Option<bool>,
    #[serde(rename = "skills")]
    _skills: Option<SkillPermission>,
}

impl Permission {
    fn valid(&self) -> bool {
        self._skills.as_ref().is_none_or(|skill| match skill {
            SkillPermission::All(true | false) => true,
            SkillPermission::Selected(names) => names.iter().all(|name| literal(name)),
        })
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SkillPermission {
    All(bool),
    Selected(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Skills {
    #[serde(rename = "dirs")]
    _dirs: Option<Vec<String>>,
}

impl Workspace {
    pub fn standalone() -> Self {
        Self {
            packages: Vec::new(),
            catalog: None,
            catalogs: Map::new(),
            _allow_builds: None,
            _engine_strict: None,
            _save_exact: None,
            _minimum_release_age_exclude: None,
            permissions: None,
            skills: None,
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        let docs = documents::<Self>(text).map_err(|_| PnpmError::Workspace)?;
        let [mut workspace]: [Self; 1] = docs.try_into().map_err(|_| PnpmError::Workspace)?;
        if let Some(default) = workspace.catalog.take()
            && workspace
                .catalogs
                .insert("default".into(), default)
                .is_some()
        {
            return Err(PnpmError::Workspace);
        }
        if workspace.packages.len() > 128
            || !workspace
                .packages
                .iter()
                .all(|pattern| valid_pattern(pattern))
            || !workspace
                .permissions
                .as_ref()
                .is_none_or(|permissions| permissions.values().all(Permission::valid))
            || !workspace.catalogs.iter().all(|(key, entries)| {
                literal(key)
                    && entries
                        .iter()
                        .all(|(name, spec)| valid_name(name) && super::parse_range(spec).is_some())
            })
        {
            return Err(PnpmError::Workspace);
        }
        Ok(workspace)
    }

    pub fn requires_skill_control(&self) -> bool {
        // Approved skills may be linked independently of lifecycle scripts.
        self.permissions.is_some() || self.skills.is_some()
    }

    pub fn discover(
        &self,
        root: PathBuf,
        directory: &Dir,
        exclusions: &[PathBuf],
    ) -> Result<Vec<String>> {
        if self.packages.iter().all(|pattern| pattern == ".") {
            return Ok(vec!["package.json".into()]);
        }
        let report = crate::walk_manifests(
            directory,
            root,
            exclusions,
            |path| (path.ends_with("package.json") && self.selected(path)).then_some(()),
            |path, (), report| report.manifests.push(path),
        )
        .map_err(|_| PnpmError::Discovery)?;
        if !report.diagnostics.is_empty()
            || !report
                .manifests
                .iter()
                .any(|p| p == Path::new("package.json"))
        {
            return Err(PnpmError::Discovery);
        }
        report.manifests.iter().map(|path| portable(path)).collect()
    }

    fn selected(&self, path: &Path) -> bool {
        let parts: Vec<_> = path
            .parent()
            .into_iter()
            .flat_map(Path::iter)
            .filter_map(|s| s.to_str())
            .collect();
        if parts.is_empty() {
            return true;
        }
        let mut selected = false;
        for pattern in &self.packages {
            if matches_path(pattern.trim_start_matches('!'), &parts) {
                if pattern.starts_with('!') {
                    return false;
                }
                selected = true;
            }
        }
        selected
    }
}

fn portable(path: &Path) -> Result<String> {
    let parts: Vec<_> = path.iter().filter_map(|p| p.to_str()).collect();
    let file = parts.join("/");
    if file.len() > MAX_REQUIREMENT_BYTES || !parts.iter().all(|part| literal(part)) {
        return Err(PnpmError::Discovery);
    }
    Ok(file)
}

fn literal(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
}

fn valid_pattern(pattern: &str) -> bool {
    let pattern = pattern.strip_prefix('!').unwrap_or(pattern);
    if pattern == "." {
        return true;
    }
    pattern.len() <= 512
        && pattern.split('/').filter(|p| *p == "**").count() <= 1
        && pattern
            .split('/')
            .all(|segment| matches!(segment, "*" | "**") || literal(segment))
}

// One globstar permits linear prefix and suffix matching without backtracking.
fn matches_path(pattern: &str, path: &[&str]) -> bool {
    let mut parts = pattern.split('/');
    let mut remaining = path.iter();
    for part in parts.by_ref() {
        if part == "**" {
            return parts
                .rev()
                .all(|p| remaining.next_back().is_some_and(|s| p == "*" || p == *s));
        }
        if !remaining.next().is_some_and(|s| part == "*" || part == *s) {
            return false;
        }
    }
    remaining.next().is_none()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Manifest {
    pub name: Option<String>,
    pub version: Option<String>,
    #[serde(default, deserialize_with = "unique")]
    pub dependencies: Map<String>,
    #[serde(default, deserialize_with = "unique")]
    pub dev_dependencies: Map<String>,
    #[serde(default, deserialize_with = "unique")]
    pub optional_dependencies: Map<String>,
    #[serde(flatten)]
    other: Map<IgnoredAny>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(text).map_err(|_| PnpmError::Manifest)?;
        if manifest
            .name
            .as_deref()
            .is_some_and(|name| !valid_name(name))
            || manifest.version.as_ref().is_some_and(|v| !canonical(v))
            || ["peerDependencies", "overrides", "resolutions", "pnpm"]
                .iter()
                .any(|k| manifest.other.contains_key(*k))
        {
            return Err(PnpmError::Manifest);
        }
        Ok(manifest)
    }
}

// serde_json's normal map deserializer silently accepts the last duplicate.
fn unique<'de, D: Deserializer<'de>>(de: D) -> std::result::Result<Map<String>, D::Error> {
    struct Unique;
    impl<'de> Visitor<'de> for Unique {
        type Value = Map<String>;
        fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt.write_str("a mapping of unique dependency names")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut items = Map::new();
            while let Some((key, value)) = map.next_entry()? {
                if items.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate dependency"));
                }
            }
            Ok(items)
        }
    }
    de.deserialize_map(Unique)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resolution {
    pub specifier: String,
    pub version: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct Importer {
    pub dependencies: Map<Resolution>,
    pub dev_dependencies: Map<Resolution>,
    pub optional_dependencies: Map<Resolution>,
    package_manager_dependencies: Option<Map<Resolution>>,
    config_dependencies: Option<Map<IgnoredAny>>,
}

#[derive(Deserialize)]
struct LockedPackage {
    resolution: Map<String>,
}

fn canonical(version: &str) -> bool {
    Version::parse(version).is_ok_and(|v| v.to_string() == version)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Lock {
    lockfile_version: String,
    pub importers: Map<Importer>,
    #[serde(default)]
    pub catalogs: Map<Map<Resolution>>,
    #[serde(default)]
    packages: Map<LockedPackage>,
    #[serde(default)]
    snapshots: Map<Map<IgnoredAny>>,
    #[serde(rename = "settings")]
    _settings: Option<Map<IgnoredAny>>,
}

impl Lock {
    pub fn parse(text: &str) -> Result<Self> {
        let mut docs = documents::<Self>(text)?;
        if docs.iter().any(|d| d.lockfile_version != "9.0") {
            return Err(PnpmError::Lock);
        }
        let lock = docs.pop().ok_or(PnpmError::Lock)?;
        // pnpm 12 prepends a separate package manager lock, never an arbitrary importer set.
        if !docs.iter().all(Self::is_manager_lock)
            || lock.importers.values().any(|i| {
                i.package_manager_dependencies.is_some() || i.config_dependencies.is_some()
            })
        {
            return Err(PnpmError::Lock);
        }
        Ok(lock)
    }

    pub fn validate_preparation(text: &str) -> Result<()> {
        Self::parse(text)?;
        for document in documents::<Self>(text)? {
            for identity in document.packages.keys() {
                let (name, version) = identity.rsplit_once('@').ok_or(PnpmError::Lock)?;
                document.registry_package(name, version)?;
            }
        }
        Ok(())
    }

    fn is_manager_lock(&self) -> bool {
        let Some(root) = self.importers.get(".") else {
            return false;
        };
        self.importers.len() == 1
            && self.catalogs.is_empty()
            && root.dependencies.is_empty()
            && root.dev_dependencies.is_empty()
            && root.optional_dependencies.is_empty()
            && root.config_dependencies.as_ref().is_none_or(Map::is_empty)
            && root
                .package_manager_dependencies
                .as_ref()
                .is_some_and(|m| m.len() == 1 && m.contains_key("pnpm"))
    }

    pub fn registry_version<'a>(&self, name: &str, snapshot: &'a str) -> Result<&'a str> {
        if snapshot.len() > MAX_REQUIREMENT_BYTES
            || !self.snapshots.contains_key(&format!("{name}@{snapshot}"))
        {
            return Err(PnpmError::Lock);
        }
        let split = snapshot.find('(').unwrap_or(snapshot.len());
        let (version, suffix) = snapshot.split_at(split);
        self.registry_package(name, version)?;
        if !self.validate_peers(suffix, 0)?.is_empty() {
            return Err(PnpmError::Lock);
        }
        Ok(version)
    }

    // Nested peer contexts retain the exact outer snapshot identity. Validate
    // every named registry package and reject opaque or unbalanced suffixes.
    fn validate_peers<'a>(&self, mut suffix: &'a str, depth: u8) -> Result<&'a str> {
        while let Some(peer) = suffix.strip_prefix('(') {
            if depth >= 32 {
                return Err(PnpmError::Lock);
            }
            let end = peer.find(['(', ')']).ok_or(PnpmError::Lock)?;
            let (identity, nested) = peer.split_at(end);
            let (name, version) = identity.rsplit_once('@').ok_or(PnpmError::Lock)?;
            self.registry_package(name, version)?;
            suffix = self
                .validate_peers(nested, depth + 1)?
                .strip_prefix(')')
                .ok_or(PnpmError::Lock)?;
        }
        Ok(suffix)
    }

    fn registry_package(&self, name: &str, version: &str) -> Result<()> {
        if !valid_name(name) || !canonical(version) {
            return Err(PnpmError::Lock);
        }
        let package = self
            .packages
            .get(&format!("{name}@{version}"))
            .ok_or(PnpmError::Lock)?;
        let integrity = package.resolution.get("integrity").ok_or(PnpmError::Lock)?;
        // Inventory validates the source shape, not the digest of unrequested package bytes.
        if package.resolution.len() != 1
            || !integrity
                .split_once('-')
                .is_some_and(|(algorithm, digest)| {
                    matches!(algorithm, "sha512" | "sha384" | "sha256" | "sha1")
                        && !digest.is_empty()
                        && digest
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c))
                })
        {
            return Err(PnpmError::Lock);
        }
        Ok(())
    }
}
