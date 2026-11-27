//! Read a single-project uv v1 lockfile and trace direct declarations through its root edges.
use super::{inventory::issue, read_manifest};
use cap_std::fs::Dir;
use pep508_rs::{
    PackageName,
    pep440_rs::{Version, VersionSpecifiers},
};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};
use upkeep_core::{Dependency, Diagnostic, DiagnosticCode, ResolvedPackage};

#[derive(Deserialize)]
struct Lock {
    version: u32,
    #[serde(default)]
    revision: u32,
    package: Vec<Package>,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Package {
    name: PackageName,
    version: Version,
    source: BTreeMap<String, String>,
    #[serde(default)]
    dependencies: Vec<Edge>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, Vec<Edge>>,
}
#[derive(Deserialize)]
struct Edge {
    name: PackageName,
    version: Option<Version>,
}

pub(super) fn parse(
    root: &Dir,
    path: &Path,
    body: &str,
    deps: &[&Dependency],
    remaining: usize,
) -> Result<Vec<ResolvedPackage>, Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let unsupported = |msg| issue(path, DiagnosticCode::Unsupported, msg);
    let lock: Lock = toml::from_str(body).map_err(|_| invalid("invalid uv.lock"))?;
    if lock.version != 1 || lock.revision > 5 {
        return Err(unsupported("unsupported uv lockfile version"));
    }
    if lock.package.len().saturating_sub(1) > remaining {
        return Err(issue(
            path,
            DiagnosticCode::Limit,
            "resolved package record limit exceeded",
        ));
    }
    let manifest = path.with_file_name("pyproject.toml");
    let contents =
        read_manifest(root, &manifest).map_err(|(code, msg)| issue(&manifest, code, msg))?;
    let project: toml::Table =
        toml::from_str(&contents).map_err(|_| invalid("cannot verify Python project identity"))?;
    let owner_name: PackageName = project
        .get("project")
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid("missing Python project identity"))?;
    let is_root = |p: &Package| {
        ["editable", "virtual"]
            .iter()
            .any(|k| p.source.get(*k).is_some_and(|s| s == "."))
    };
    let mut roots = lock.package.iter().filter(|p| is_root(p));
    let owner = roots
        .next()
        .ok_or_else(|| unsupported("uv.lock has no adjacent project owner"))?;
    if roots.next().is_some() || owner.name != owner_name {
        return Err(invalid("uv.lock owner differs from the project"));
    }
    if let Some(declared_version) = project
        .get("project")
        .and_then(|p| p.get("version"))
        .and_then(|v| v.as_str())
        && declared_version.parse::<Version>().ok().as_ref() != Some(&owner.version)
    {
        return Err(invalid("uv.lock project version differs from the manifest"));
    }
    let declared: std::collections::BTreeSet<_> = deps
        .iter()
        .map(|d| (d.group.as_str(), d.name.as_str()))
        .collect();
    for edge in &owner.dependencies {
        if !declared.contains(&("project", edge.name.as_ref())) {
            return Err(invalid("uv.lock has a stale root dependency"));
        }
    }
    for (extra, edges) in &owner.optional_dependencies {
        let group = format!("optional:{extra}");
        if edges
            .iter()
            .any(|edge| !declared.contains(&(group.as_str(), edge.name.as_ref())))
        {
            return Err(invalid("uv.lock has stale optional dependencies"));
        }
    }
    let mut associations = 0usize;
    let mut records: BTreeMap<&PackageName, BTreeMap<&Version, Vec<Dependency>>> = BTreeMap::new();
    for p in lock.package.iter().filter(|p| !is_root(p)) {
        if !p.source.contains_key("registry") {
            return Err(unsupported("non-registry or workspace package in uv.lock"));
        }
        if records
            .entry(&p.name)
            .or_default()
            .insert(&p.version, Vec::new())
            .is_some()
        {
            return Err(unsupported("uv.lock has ambiguous package sources"));
        }
    }
    for dep in deps {
        let edges = if dep.group == "project" {
            Some(&owner.dependencies)
        } else {
            dep.group
                .strip_prefix("optional:")
                .and_then(|g| owner.optional_dependencies.get(g))
        };
        let edges = edges.ok_or_else(|| invalid("uv.lock lacks the declaration group"))?;
        let range: VersionSpecifiers = dep
            .constraint
            .as_deref()
            .unwrap_or("")
            .parse()
            .map_err(|_| invalid("invalid Python constraint"))?;
        let mut matched = false;
        for edge in edges.iter().filter(|edge| edge.name.as_ref() == dep.name) {
            let versions = records
                .get_mut(&edge.name)
                .ok_or_else(|| invalid("uv.lock references an absent package"))?;
            let version = match &edge.version {
                Some(v) => v,
                None if versions.len() == 1 => versions
                    .keys()
                    .next()
                    .copied()
                    .ok_or_else(|| invalid("missing locked version"))?,
                None => {
                    return Err(unsupported(
                        "uv.lock dependency edge has an ambiguous version",
                    ));
                }
            };
            let declarations = versions
                .get_mut(version)
                .ok_or_else(|| invalid("uv.lock references an absent package version"))?;
            if !range.contains(version) {
                return Err(invalid(
                    "locked Python version does not satisfy declaration",
                ));
            }
            if !declarations.contains(dep) {
                associations += 1;
                if associations > remaining {
                    return Err(issue(
                        path,
                        DiagnosticCode::Limit,
                        "resolution association limit exceeded",
                    ));
                }
                declarations.push((*dep).clone());
            }
            matched = true;
        }
        if !matched {
            return Err(invalid("uv.lock owner lacks a declared dependency"));
        }
    }
    Ok(records
        .into_iter()
        .flat_map(|(name, versions)| {
            versions
                .into_iter()
                .map(move |(version, declarations)| ResolvedPackage {
                    lockfile: path.to_owned(),
                    location: format!("{name}=={version}"),
                    name: name.to_string(),
                    version: version.to_string(),
                    declarations,
                })
        })
        .collect())
}
