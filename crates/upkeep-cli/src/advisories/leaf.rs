//! A transitive selection represents the parent's ordinary npm range. It
//! never grants permission to edit the root manifest or introduce overrides.
use super::{Assessment, Failure};
use cap_std::{ambient_authority, fs::Dir};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use upkeep_core::{Dependency, Ecosystem, Inventory, ResolvedPackage};

pub(crate) fn selected(dep: &Dependency) -> bool {
    dep.ecosystem == Ecosystem::Npm && dep.group.starts_with("transitive:")
}

pub(crate) fn matches(record: &ResolvedPackage, dep: &Dependency) -> bool {
    record.declarations.is_empty()
        && record.name == dep.name
        && record.location == format!("node_modules/{}", dep.name)
}

pub(crate) fn declarations(
    path: &Path,
    manifest: &str,
    lock: &str,
) -> Option<BTreeMap<String, Dependency>> {
    let owner: serde_json::Value = serde_json::from_str(manifest).ok()?;
    let tree: serde_json::Value = serde_json::from_str(lock).ok()?;
    if tree.get("lockfileVersion")? != 3
        || tree.get("dependencies").is_some()
        || owner.get("overrides").is_some()
        || owner.get("workspaces").is_some()
    {
        return None;
    }
    let leaves =
        upkeep_registry::npm_provenance::hoisted_leaves(manifest.as_bytes(), lock.as_bytes())
            .ok()?;
    Some(
        leaves
            .into_iter()
            .map(|(name, (parent, range))| {
                let dep = Dependency {
                    manifest: path.to_owned(),
                    ecosystem: Ecosystem::Npm,
                    name: name.clone(),
                    group: format!("transitive:{parent}"),
                    requirement: range.clone(),
                    constraint: Some(range),
                };
                (name, dep)
            })
            .collect(),
    )
}

/// Extend only the planner's working copy after scanner matching has finished.
/// Unsupported graphs stay in the assessment for manual triage.
pub(crate) fn include(
    path: &Path,
    inventory: &mut Inventory,
    scan: &Assessment,
) -> Result<(), Failure> {
    let affected: BTreeSet<_> = scan
        .findings
        .iter()
        .filter(|f| {
            f.match_status == "transitive"
                && !f.reported_fixes.is_empty()
                && f.lockfile.ends_with("package-lock.json")
        })
        .map(|f| (&f.lockfile, &f.name))
        .collect();
    if affected.is_empty() || !scan.complete {
        return Ok(());
    }
    let root = Dir::open_ambient_dir(path, ambient_authority())
        .map_err(|_| Failure::new(4, "cannot open advisory project"))?;
    let mut projects = BTreeMap::new();
    for (lock, _) in &affected {
        if projects.contains_key(*lock) {
            continue;
        }
        let manifest = lock.with_file_name("package.json");
        let read = |file: &Path| {
            let text = crate::prepare::read(&root, file)?;
            if inventory.input_sha256.get(file) != Some(&crate::digest(&text)) {
                return Err(Failure::new(4, "advisory inputs changed during planning"));
            }
            Ok(text)
        };
        let leaves = declarations(&manifest, &read(&manifest)?, &read(lock)?);
        projects.insert((*lock).clone(), leaves.unwrap_or_default());
    }
    for record in &mut inventory.resolved {
        if affected.contains(&(&record.lockfile, &record.name))
            && let Some(dep) = projects
                .get(&record.lockfile)
                .and_then(|d| d.get(&record.name))
            && matches(record, dep)
        {
            inventory.discovery.dependencies.push(dep.clone());
            record.declarations.push(dep.clone());
        }
    }
    Ok(())
}
