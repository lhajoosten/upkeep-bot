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
    project: Project,
}
#[derive(Deserialize)]
struct Project {
    #[serde(default)]
    dependencies: Vec<toml::Spanned<String>>,
    #[serde(rename = "optional-dependencies", default)]
    optional: BTreeMap<String, Vec<toml::Spanned<String>>>,
}
pub(super) fn replacement(
    contents: &str,
    dep: &Dependency,
    baseline: &str,
    target: &str,
) -> Result<(Range<usize>, String), EditError> {
    let doc: Manifest = toml::from_str(contents).map_err(|_| EditError::Invalid)?;
    let group = if dep.group == "project" {
        &doc.project.dependencies
    } else {
        dep.group
            .strip_prefix("optional:")
            .and_then(|name| doc.project.optional.get(name))
            .ok_or(EditError::Stale)?
    };
    let mut matches = group.iter().filter(|r| r.get_ref() == &dep.requirement);
    let item = matches.next().ok_or(EditError::Stale)?;
    if matches.next().is_some() {
        return Err(EditError::Stale);
    }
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
    let item_span = item.span();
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
