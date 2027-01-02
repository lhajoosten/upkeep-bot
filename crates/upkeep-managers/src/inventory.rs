//! Offline resolution inventory for supported package-manager lockfiles.
use super::{MAX_RECORDS, ScanError, ScanOptions, excluded_path, read_manifest, scan_directory};

use cap_std::fs::Dir;
use node_semver::{Range, Version};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};
use upkeep_core::{Dependency, Diagnostic, DiagnosticCode, Inventory, ResolvedPackage};

#[derive(Deserialize)]
struct Lock {
    #[serde(default)]
    packages: BTreeMap<String, Package>,
}

#[derive(Deserialize)]
struct Package {
    name: Option<String>,
    version: Option<String>,
    #[serde(default)]
    link: bool,
    #[serde(flatten)]
    fields: BTreeMap<String, serde_json::Value>,
}

pub(super) fn issue(path: &Path, code: DiagnosticCode, message: &str) -> Diagnostic {
    Diagnostic {
        manifest: path.to_owned(),
        code,
        message: message.into(),
    }
}

pub(super) fn sha256(input: &str) -> String {
    use std::fmt::Write;
    let hash = ring::digest::digest(&ring::digest::SHA256, input.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in hash.as_ref() {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// Collect declarations and package-lock v2/v3 resolutions without executing a manager.
pub fn inventory(path: &Path, options: ScanOptions) -> Result<Inventory, ScanError> {
    inventory_with_exclusions(path, options, &[])
}

/// Inventory enabled ecosystems while skipping explicit relative files and subtrees.
pub fn inventory_with_exclusions(
    path: &Path,
    options: ScanOptions,
    exclusions: &[PathBuf],
) -> Result<Inventory, ScanError> {
    let (root_path, root) = super::open_root(path)?;
    inventory_at(root_path, root, options, exclusions, &Default::default())
}

pub(super) fn inventory_at(
    root_path: PathBuf,
    root: Dir,
    options: ScanOptions,
    exclusions: &[PathBuf],
    owners: &std::collections::BTreeSet<PathBuf>,
) -> Result<Inventory, ScanError> {
    let mut input_sha256 = BTreeMap::new();
    let mut excluded_manifests = std::collections::BTreeSet::new();
    let mut excluded_manifests_omitted = 0;
    let mut manifest_candidates = std::collections::BTreeSet::new();
    let discovery = scan_directory(
        &root,
        root_path,
        options,
        exclusions,
        (
            |path| {
                excluded_manifests.insert(path);
                if excluded_manifests.len() > super::MAX_MANIFESTS {
                    excluded_manifests.pop_last();
                    excluded_manifests_omitted += 1;
                }
            },
            |path| !owners.contains(path) && manifest_candidates.insert(path.to_owned()),
            |path, body| {
                input_sha256.insert(path.to_owned(), sha256(body));
            },
        ),
    )?;
    let mut result = Inventory {
        excluded_manifests: excluded_manifests.into_iter().collect(),
        manifest_candidates,
        excluded_manifests_omitted,
        discovery,
        input_sha256,
        ..Inventory::default()
    };
    if !options.python {
        result
            .excluded_ecosystems
            .push(upkeep_core::Ecosystem::Python);
    }
    if !options.npm {
        result.excluded_ecosystems.push(upkeep_core::Ecosystem::Npm);
    }
    for manifest in &result.discovery.manifests {
        let mut note = |diagnostic| {
            result.diagnostics.push(upkeep_core::InventoryDiagnostic {
                owner: manifest.clone(),
                diagnostic,
            })
        };
        let python = manifest.file_name().is_some_and(|n| n == "pyproject.toml");
        let lockfile = manifest.with_file_name(if python {
            "uv.lock"
        } else {
            "package-lock.json"
        });
        if excluded_path(&lockfile, exclusions) {
            note(issue(
                &lockfile,
                DiagnosticCode::MissingLockfile,
                "adjacent lockfile excluded by configuration; resolution ownership unresolved",
            ));
            continue;
        }
        if !inspect_lockfile(&root, manifest, &lockfile, exclusions, &mut note) {
            continue;
        }
        result.lockfiles.push(lockfile.clone());
        let deps = result
            .discovery
            .dependencies
            .iter()
            .filter(|d| d.manifest == *manifest)
            .collect::<Vec<_>>();
        let records = read_manifest(&root, &lockfile)
            .map_err(|(code, msg)| issue(&lockfile, code, msg))
            .and_then(|body| {
                result.input_sha256.insert(lockfile.clone(), sha256(&body));
                let remaining = MAX_RECORDS.saturating_sub(result.resolved.len());
                let manifest_body = read_manifest(&root, manifest)
                    .map_err(|(code, msg)| issue(manifest, code, msg))?;
                if result.input_sha256.get(manifest) != Some(&sha256(&manifest_body)) {
                    return Err(issue(
                        manifest,
                        DiagnosticCode::Filesystem,
                        "manifest changed during inventory",
                    ));
                }
                if python {
                    super::uv_inventory::parse(&lockfile, &body, &manifest_body, &deps, remaining)
                } else {
                    parse(&lockfile, &body, &manifest_body, &deps, remaining)
                }
            });
        match records {
            Ok(records) => result.resolved.extend(records),
            Err(error) => note(error),
        }
    }
    result.lockfiles.sort();
    result.diagnostics.sort();
    result.resolved.sort();
    Ok(result)
}

fn competing_lockfile(
    root: &Dir,
    adjacent: &Path,
    exclusions: &[PathBuf],
    note: &mut impl FnMut(Diagnostic),
) -> bool {
    if excluded_path(adjacent, exclusions) {
        note(issue(
            adjacent,
            DiagnosticCode::Unsupported,
            "possible competing lockfile excluded by configuration; resolution owner is unverified",
        ));
        return true;
    }
    match root.symlink_metadata(adjacent) {
        Ok(_) => note(issue(
            adjacent,
            DiagnosticCode::Unsupported,
            "unsupported or competing lockfile; resolution owner is unverified",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        Err(_) => note(issue(
            adjacent,
            DiagnosticCode::Filesystem,
            "cannot inspect possible lockfile",
        )),
    }
    true
}

fn inspect_lockfile(
    root: &Dir,
    manifest: &Path,
    lockfile: &Path,
    exclusions: &[PathBuf],
    note: &mut impl FnMut(Diagnostic),
) -> bool {
    let other_formats: &[&str] = if lockfile.file_name().is_some_and(|name| name == "uv.lock") {
        &["poetry.lock", "pdm.lock", "pylock.toml"]
    } else {
        &[
            "npm-shrinkwrap.json",
            "yarn.lock",
            "pnpm-lock.yaml",
            "bun.lock",
            "bun.lockb",
        ]
    };
    let mut conflict = false;
    for file in other_formats {
        let adjacent = manifest.with_file_name(file);
        conflict |= competing_lockfile(root, &adjacent, exclusions, note);
    }
    if conflict {
        return false;
    }
    match root.symlink_metadata(lockfile) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            note(issue(
                manifest,
                DiagnosticCode::MissingLockfile,
                "no supported adjacent lockfile; resolution ownership unresolved",
            ));
            return false;
        }
        Err(_) => {
            note(issue(
                lockfile,
                DiagnosticCode::Filesystem,
                "cannot inspect lockfile",
            ));
            return false;
        }
        Ok(_) => {}
    }
    true
}

fn parse(
    path: &Path,
    body: &str,
    manifest_body: &str,
    deps: &[&Dependency],
    remaining: usize,
) -> Result<Vec<ResolvedPackage>, Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let (owner, lock) = read_lock(path, body, remaining)?;
    verify_owner(path, &owner, manifest_body)?;
    let mut direct = direct_dependencies(path, &owner, &lock, deps)?;
    let mut records = Vec::new();
    for (location, package) in lock.packages {
        let name = installation_name(path, &location, &package)?;
        let version = package
            .version
            .ok_or_else(|| invalid("installed package has no exact version"))?;
        let parsed =
            Version::parse(&version).map_err(|_| invalid("invalid installed npm version"))?;
        let declarations = direct.remove(&location).unwrap_or_default();
        for dep in &declarations {
            let range = Range::parse(dep.constraint.as_deref().unwrap_or("*"))
                .map_err(|_| invalid("invalid npm constraint"))?;
            if !parsed.satisfies(&range) {
                return Err(invalid("locked version does not satisfy declaration"));
            }
        }
        records.push(ResolvedPackage {
            lockfile: path.to_owned(),
            name: name.to_owned(),
            location,
            version,
            declarations,
        });
    }
    if !direct.is_empty() {
        return Err(invalid(
            "declared dependency missing from lockfile packages",
        ));
    }
    Ok(records)
}

fn read_lock(path: &Path, body: &str, remaining: usize) -> Result<(Package, Lock), Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    #[derive(Deserialize)]
    struct LockVersion {
        #[serde(rename = "lockfileVersion")]
        version: u32,
    }
    let version: LockVersion =
        serde_json::from_str(body).map_err(|_| invalid("invalid npm lockfile"))?;
    if !matches!(version.version, 2 | 3) {
        return Err(issue(
            path,
            DiagnosticCode::Unsupported,
            "supported npm lockfile versions are 2 and 3",
        ));
    }
    let mut lock: Lock = serde_json::from_str(body).map_err(|_| invalid("invalid npm lockfile"))?;
    let owner = lock
        .packages
        .remove("")
        .ok_or_else(|| invalid("missing root package record"))?;
    if lock.packages.len() > remaining {
        return Err(issue(
            path,
            DiagnosticCode::Limit,
            "resolved package record limit exceeded",
        ));
    }
    Ok((owner, lock))
}

fn verify_owner(path: &Path, owner: &Package, manifest_body: &str) -> Result<(), Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let manifest: serde_json::Value =
        serde_json::from_str(manifest_body).map_err(|_| invalid("invalid npm manifest"))?;
    for key in ["name", "version"] {
        let manifest_value = manifest.get(key).and_then(|v| v.as_str());
        let root_value = if key == "name" {
            owner.name.as_deref()
        } else {
            owner.version.as_deref()
        };
        if manifest_value.is_some() && root_value.is_some() && manifest_value != root_value {
            return Err(invalid(
                "lockfile root package identity differs from manifest",
            ));
        }
    }
    let peer_meta = manifest.get("peerDependenciesMeta");
    if peer_meta != owner.fields.get("peerDependenciesMeta") {
        return Err(invalid(
            "lockfile optional peer metadata differs from manifest",
        ));
    }
    Ok(())
}

fn direct_dependencies(
    path: &Path,
    owner: &Package,
    lock: &Lock,
    deps: &[&Dependency],
) -> Result<BTreeMap<String, Vec<Dependency>>, Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let peer_meta = owner.fields.get("peerDependenciesMeta");
    let optional: std::collections::BTreeSet<_> = deps
        .iter()
        .filter(|d| d.group == "optionalDependencies")
        .map(|d| d.name.as_str())
        .collect();
    let deps = deps
        .iter()
        .copied()
        .filter(|d| d.group != "dependencies" || !optional.contains(d.name.as_str()))
        .collect::<Vec<_>>();
    for group in [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ] {
        if let Some(value) = owner.fields.get(group) {
            let locked = value
                .as_object()
                .ok_or_else(|| invalid("invalid root dependency group"))?;
            if locked.len() != deps.iter().filter(|d| d.group == group).count() {
                return Err(invalid("lockfile declarations differ from the manifest"));
            }
        }
    }
    let mut direct: BTreeMap<String, Vec<Dependency>> = BTreeMap::new();
    for dep in deps {
        if owner
            .fields
            .get(&dep.group)
            .and_then(|g| g.get(&dep.name))
            .and_then(|v| v.as_str())
            != Some(dep.requirement.as_str())
        {
            return Err(invalid("lockfile declarations differ from the manifest"));
        }
        if dep.group == "peerDependencies"
            && peer_meta
                .and_then(|v| v.get(&dep.name))
                .and_then(|v| v.get("optional"))
                .and_then(|v| v.as_bool())
                == Some(true)
            && !lock
                .packages
                .contains_key(&format!("node_modules/{}", dep.name))
        {
            continue;
        }
        direct
            .entry(format!("node_modules/{}", dep.name))
            .or_default()
            .push(dep.clone());
    }
    Ok(direct)
}

fn installation_name<'a>(
    path: &Path,
    location: &'a str,
    package: &Package,
) -> Result<&'a str, Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    if package.link || !location.starts_with("node_modules/") {
        return Err(issue(
            path,
            DiagnosticCode::Unsupported,
            "workspace and linked records require separate ownership verification",
        ));
    }
    if let Some(source) = package.fields.get("resolved")
        && !source
            .as_str()
            .is_some_and(|s| s.starts_with("https://") || s.starts_with("http://"))
    {
        return Err(issue(
            path,
            DiagnosticCode::Unsupported,
            "non-registry npm package source",
        ));
    }
    let chain = location
        .strip_prefix("node_modules/")
        .ok_or_else(|| invalid("invalid installation path"))?
        .split("/node_modules/");
    let mut name = "";
    for part in chain {
        if !super::npm::valid_name(part) {
            return Err(invalid("invalid installation path"));
        }
        name = part;
    }
    if package.name.as_deref().is_some_and(|n| n != name) {
        return Err(issue(
            path,
            DiagnosticCode::Unsupported,
            "invalid or aliased installation identity",
        ));
    }
    Ok(name)
}
