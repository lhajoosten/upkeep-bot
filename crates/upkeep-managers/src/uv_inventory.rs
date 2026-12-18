//! Read a single-project uv v1 lockfile and trace direct declarations through its root edges.
use super::inventory::issue;
use pep508_rs::{
    ExtraName, MarkerTree, PackageName, Requirement,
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
    optional_dependencies: BTreeMap<ExtraName, Vec<Edge>>,
    #[serde(default)]
    dev_dependencies: BTreeMap<String, Vec<Edge>>,
    #[serde(default)]
    metadata: Metadata,
}
#[derive(Deserialize)]
struct Edge {
    name: PackageName,
    version: Option<Version>,
    #[serde(default, deserialize_with = "marker")]
    marker: MarkerTree,
}

#[derive(Default, Deserialize)]
struct Metadata {
    #[serde(default, rename = "requires-dist")]
    requirements: Vec<LockedRequirement>,
    #[serde(default, rename = "requires-dev")]
    dev_requirements: BTreeMap<String, Vec<LockedRequirement>>,
}

#[derive(Deserialize)]
struct LockedRequirement {
    name: PackageName,
    #[serde(default)]
    extras: std::collections::BTreeSet<ExtraName>,
    #[serde(default)]
    specifier: VersionSpecifiers,
    #[serde(default, deserialize_with = "marker")]
    marker: MarkerTree,
}

fn marker<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<MarkerTree, D::Error> {
    let raw = String::deserialize(deserializer)?;
    if raw.len() > super::MAX_REQUIREMENT_BYTES || raw.matches('(').count() > 32 {
        return Err(serde::de::Error::custom(
            "lockfile marker exceeds parser limits",
        ));
    }
    raw.parse()
        .map_err(|_| serde::de::Error::custom("invalid lockfile marker"))
}

pub(super) fn parse(
    path: &Path,
    body: &str,
    manifest_body: &str,
    deps: &[&Dependency],
    remaining: usize,
) -> Result<Vec<ResolvedPackage>, Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let lock = read_lock(path, body, remaining)?;
    let project: toml::Table = toml::from_str(manifest_body)
        .map_err(|_| invalid("cannot verify Python project identity"))?;
    let owner = project_owner(path, &lock, &project)?;
    let environment = python_environment(path, &project)?;
    check_root_edges(path, owner, deps)?;
    let mut associations_left = remaining;
    let mut records = registry_records(path, &lock)?;
    check_regular_groups(
        path,
        owner,
        deps,
        &environment,
        &mut records,
        &mut associations_left,
    )?;
    check_dev_groups(
        path,
        owner,
        &project,
        deps,
        &environment,
        &mut records,
        &mut associations_left,
    )?;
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

fn check_regular_groups(
    path: &Path,
    owner: &Package,
    deps: &[&Dependency],
    environment: &MarkerTree,
    records: &mut Records<'_>,
    associations_left: &mut usize,
) -> Result<(), Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let mut matched_requirements = std::collections::BTreeSet::new();
    for dep in deps
        .iter()
        .filter(|dep| !dep.group.starts_with("dependency-group:"))
    {
        let (index, range, marker) = match_requirement(path, &owner.metadata.requirements, dep)?;
        matched_requirements.insert(index);
        if marker.is_disjoint(environment) {
            continue;
        }
        associate_edges(
            path,
            regular_edges(path, owner, dep)?,
            dep,
            &range,
            &marker,
            records,
            associations_left,
        )?;
    }
    if matched_requirements.len() != owner.metadata.requirements.len() {
        return Err(invalid("uv.lock contains stale declaration metadata"));
    }
    Ok(())
}

fn read_lock(path: &Path, body: &str, remaining: usize) -> Result<Lock, Diagnostic> {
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
    Ok(lock)
}

fn is_root(package: &Package) -> bool {
    ["editable", "virtual"]
        .iter()
        .any(|k| package.source.get(*k).is_some_and(|s| s == "."))
}

fn project_owner<'a>(
    path: &Path,
    lock: &'a Lock,
    project: &toml::Table,
) -> Result<&'a Package, Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let unsupported = |msg| issue(path, DiagnosticCode::Unsupported, msg);
    let owner_name: PackageName = project
        .get("project")
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid("missing Python project identity"))?;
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
    Ok(owner)
}

fn python_environment(path: &Path, project: &toml::Table) -> Result<MarkerTree, Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let mut environment = MarkerTree::TRUE;
    let requires: VersionSpecifiers = project
        .get("project")
        .and_then(|p| p.get("requires-python"))
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .parse()
        .map_err(|_| invalid("invalid requires-python"))?;
    for specifier in requires.iter() {
        environment.and(MarkerTree::expression(
            pep508_rs::MarkerExpression::Version {
                key: pep508_rs::MarkerValueVersion::PythonFullVersion,
                specifier: specifier.clone(),
            },
        ));
    }
    Ok(environment)
}

fn check_root_edges(path: &Path, owner: &Package, deps: &[&Dependency]) -> Result<(), Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let mut declared = std::collections::BTreeSet::new();
    for dep in deps {
        let group = match dep.group.strip_prefix("optional:") {
            Some(s) => format!(
                "optional:{}",
                s.parse::<ExtraName>()
                    .map_err(|_| invalid("invalid extra name"))?
            ),
            None => dep.group.clone(),
        };
        declared.insert((group, dep.name.as_str()));
    }
    for edge in &owner.dependencies {
        if !declared.contains(&("project".into(), edge.name.as_ref())) {
            return Err(invalid("uv.lock has a stale root dependency"));
        }
    }
    for (extra, edges) in &owner.optional_dependencies {
        let group = format!("optional:{extra}");
        if edges
            .iter()
            .any(|edge| !declared.contains(&(group.clone(), edge.name.as_ref())))
        {
            return Err(invalid("uv.lock has stale optional dependencies"));
        }
    }
    Ok(())
}

type Versions<'a> = BTreeMap<&'a Version, Vec<Dependency>>;
type Records<'a> = BTreeMap<&'a PackageName, Versions<'a>>;

fn registry_records<'a>(path: &Path, lock: &'a Lock) -> Result<Records<'a>, Diagnostic> {
    let unsupported = |msg| issue(path, DiagnosticCode::Unsupported, msg);
    let mut records = Records::new();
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
    Ok(records)
}

fn match_requirement(
    path: &Path,
    requirements: &[LockedRequirement],
    dep: &Dependency,
) -> Result<(usize, VersionSpecifiers, MarkerTree), Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let range: VersionSpecifiers = dep
        .constraint
        .as_deref()
        .unwrap_or("")
        .parse()
        .map_err(|_| invalid("invalid Python constraint"))?;
    let req: Requirement = dep
        .requirement
        .parse()
        .map_err(|_| invalid("invalid Python declaration"))?;
    let mut declared_marker = req.marker.clone();
    if let Some(extra) = dep.group.strip_prefix("optional:") {
        let extra: ExtraName = extra.parse().map_err(|_| invalid("invalid extra name"))?;
        declared_marker.and(
            format!("extra == '{extra}'")
                .parse()
                .map_err(|_| invalid("invalid optional group marker"))?,
        );
    }
    let extras = req.extras.into_iter().collect();
    let index = requirements
        .iter()
        .position(|r| {
            r.name == req.name
                && r.extras == extras
                && r.specifier == range
                && r.marker == declared_marker
        })
        .ok_or_else(|| invalid("uv.lock declaration metadata differs from the manifest"))?;
    Ok((index, range, req.marker))
}

fn check_dev_groups(
    path: &Path,
    owner: &Package,
    project: &toml::Table,
    deps: &[&Dependency],
    environment: &MarkerTree,
    records: &mut Records<'_>,
    associations_left: &mut usize,
) -> Result<(), Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let groups = super::python_groups::parse(project).map_err(invalid)?;
    for key in owner
        .dev_dependencies
        .keys()
        .chain(owner.metadata.dev_requirements.keys())
    {
        let normalized = key
            .parse::<ExtraName>()
            .map_err(|_| invalid("invalid uv dependency group name"))?;
        if normalized.as_ref() != key || !groups.declared.contains_key(&normalized) {
            return Err(invalid("uv.lock has a stale dependency group"));
        }
    }
    let mut by_group: BTreeMap<&str, Vec<&Dependency>> = BTreeMap::new();
    for dep in deps {
        if let Some(group) = dep.group.strip_prefix("dependency-group:") {
            by_group.entry(group).or_default().push(dep);
        }
    }
    for (name, members) in &groups.members {
        let declarations: Vec<_> = members
            .iter()
            .flat_map(|member| {
                let group = &groups.declared[member];
                by_group
                    .get(group.name.as_str())
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        let requirements = owner
            .metadata
            .dev_requirements
            .get(name.as_ref())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let edges = owner
            .dev_dependencies
            .get(name.as_ref())
            .map(Vec::as_slice)
            .unwrap_or_default();
        verify_dev_group(
            path,
            &declarations,
            requirements,
            edges,
            environment,
            records,
            associations_left,
        )?;
    }
    Ok(())
}

fn verify_dev_group(
    path: &Path,
    declarations: &[&Dependency],
    requirements: &[LockedRequirement],
    edges: &[Edge],
    environment: &MarkerTree,
    records: &mut Records<'_>,
    associations_left: &mut usize,
) -> Result<(), Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    if edges.iter().any(|edge| {
        !declarations
            .iter()
            .any(|dep| dep.name == edge.name.as_ref())
    }) {
        return Err(invalid("uv.lock has a stale dependency group edge"));
    }
    let mut matched = std::collections::BTreeSet::new();
    for dep in declarations {
        let (index, range, marker) = match_requirement(path, requirements, dep)?;
        matched.insert(index);
        if !marker.is_disjoint(environment) {
            associate_edges(
                path,
                edges,
                dep,
                &range,
                &marker,
                records,
                associations_left,
            )?;
        }
    }
    if matched.len() != requirements.len() {
        return Err(invalid("uv.lock has stale dependency group metadata"));
    }
    Ok(())
}

fn regular_edges<'a>(
    path: &Path,
    owner: &'a Package,
    dep: &Dependency,
) -> Result<&'a [Edge], Diagnostic> {
    let edges = if dep.group == "project" {
        Some(&owner.dependencies)
    } else {
        dep.group
            .strip_prefix("optional:")
            .and_then(|g| g.parse::<ExtraName>().ok())
            .and_then(|g| owner.optional_dependencies.get(&g))
    };
    edges.map(Vec::as_slice).ok_or_else(|| {
        issue(
            path,
            DiagnosticCode::InvalidManifest,
            "uv.lock lacks the declaration group",
        )
    })
}

fn associate_edges(
    path: &Path,
    edges: &[Edge],
    dep: &Dependency,
    range: &VersionSpecifiers,
    marker: &MarkerTree,
    records: &mut Records<'_>,
    associations_left: &mut usize,
) -> Result<(), Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let mut matched = false;
    for edge in edges
        .iter()
        .filter(|edge| edge.name.as_ref() == dep.name && !edge.marker.is_disjoint(marker))
    {
        let declarations = edge_declarations(path, edge, range, records)?;
        if !declarations.contains(dep) {
            *associations_left = associations_left.checked_sub(1).ok_or_else(|| {
                issue(
                    path,
                    DiagnosticCode::Limit,
                    "resolution association limit exceeded",
                )
            })?;
            declarations.push(dep.clone());
        }
        matched = true;
    }
    if !matched {
        return Err(invalid("uv.lock owner lacks a declared dependency"));
    }
    Ok(())
}

fn edge_declarations<'a>(
    path: &Path,
    edge: &Edge,
    range: &VersionSpecifiers,
    records: &'a mut Records<'_>,
) -> Result<&'a mut Vec<Dependency>, Diagnostic> {
    let invalid = |msg| issue(path, DiagnosticCode::InvalidManifest, msg);
    let unsupported = |msg| issue(path, DiagnosticCode::Unsupported, msg);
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
    Ok(declarations)
}
