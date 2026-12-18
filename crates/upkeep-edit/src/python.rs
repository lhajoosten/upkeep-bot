use crate::EditError;
use pep508_rs::{
    Requirement, VersionOrUrl,
    pep440_rs::{Operator, Version},
};
use serde::Deserialize;
use std::{collections::BTreeMap, ops::Range};
use upkeep_core::Dependency;

#[derive(Deserialize)]
struct Manifest {
    project: Option<Project>,
    #[serde(default, rename = "dependency-groups")]
    dependency_groups: BTreeMap<String, Vec<toml::Spanned<toml::Value>>>,
}
#[derive(Deserialize)]
struct Project {
    #[serde(default)]
    dependencies: Vec<toml::Spanned<String>>,
    #[serde(rename = "optional-dependencies", default)]
    optional: BTreeMap<String, Vec<toml::Spanned<String>>>,
}
fn declaration_span(contents: &str, dep: &Dependency) -> Result<Range<usize>, EditError> {
    let doc: Manifest = toml::from_str(contents).map_err(|_| EditError::Invalid)?;
    if let Some(name) = dep.group.strip_prefix("dependency-group:") {
        let group = doc.dependency_groups.get(name).ok_or(EditError::Stale)?;
        let mut matches = group
            .iter()
            .filter(|r| r.get_ref().as_str() == Some(dep.requirement.as_str()));
        let item = matches.next().ok_or(EditError::Stale)?;
        if matches.next().is_some() {
            return Err(EditError::Stale);
        }
        return Ok(item.span());
    }
    let project = doc.project.ok_or(EditError::Stale)?;
    let group = if dep.group == "project" {
        &project.dependencies
    } else {
        dep.group
            .strip_prefix("optional:")
            .and_then(|name| project.optional.get(name))
            .ok_or(EditError::Stale)?
    };
    let mut matches = group.iter().filter(|r| r.get_ref() == &dep.requirement);
    let item = matches.next().ok_or(EditError::Stale)?;
    if matches.next().is_some() {
        return Err(EditError::Stale);
    }
    Ok(item.span())
}

/// Pin one declaration in the temporary resolver manifest while retaining its extras and marker.
pub fn constrain_python(
    contents: &str,
    dep: &Dependency,
    target: &str,
) -> Result<String, EditError> {
    let span = declaration_span(contents, dep)?;
    let mut requirement: Requirement = dep.requirement.parse().map_err(|_| EditError::Invalid)?;
    let version: Version = target.parse().map_err(|_| EditError::Version)?;
    if requirement.name.as_ref() != dep.name
        || match &requirement.version_or_url {
            Some(VersionOrUrl::VersionSpecifier(specs)) => !specs.contains(&version),
            Some(VersionOrUrl::Url(_)) => true,
            None => false,
        }
    {
        return Err(EditError::Stale);
    }
    requirement.version_or_url = Some(VersionOrUrl::VersionSpecifier(
        format!("=={version}")
            .parse()
            .map_err(|_| EditError::Version)?,
    ));
    let literal = toml::Value::String(requirement.to_string()).to_string();
    let mut edited = contents.to_owned();
    edited.replace_range(span, &literal);
    Ok(edited)
}

fn validated_baseline(
    dep: &Dependency,
    baseline: &str,
    target: &str,
) -> Result<Version, EditError> {
    let req: Requirement = dep.requirement.parse().map_err(|_| EditError::Invalid)?;
    if req.name.as_ref() != dep.name {
        return Err(EditError::Stale);
    }
    let Some(VersionOrUrl::VersionSpecifier(specs)) = req.version_or_url else {
        return Err(EditError::Version);
    };
    let [specifier] = &specs[..] else {
        return Err(EditError::Version);
    };
    let old: Version = baseline.parse().map_err(|_| EditError::Version)?;
    if specifier.operator() != &Operator::Equal
        || specifier.version() != &old
        || target.parse::<Version>().map_err(|_| EditError::Version)? <= old
    {
        return Err(EditError::Version);
    }
    Ok(old)
}

pub(super) fn replacement(
    contents: &str,
    dep: &Dependency,
    baseline: &str,
    target: &str,
) -> Result<(Range<usize>, String), EditError> {
    let old = validated_baseline(dep, baseline, target)?;
    let item_span = declaration_span(contents, dep)?;
    let raw = contents.get(item_span.clone()).ok_or(EditError::Invalid)?;
    let requirement = raw.split(';').next().ok_or(EditError::Invalid)?;
    let (_, after) = requirement.split_once("==").ok_or(EditError::Invalid)?;
    let version = after.trim_start();
    let len = version
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || b".!+-_".contains(b))
        .count();
    if version[..len].parse::<Version>().ok().as_ref() != Some(&old) {
        return Err(EditError::Stale);
    }
    let start = item_span.start + requirement.len() - version.len();
    Ok((start..start + len, target.into()))
}
