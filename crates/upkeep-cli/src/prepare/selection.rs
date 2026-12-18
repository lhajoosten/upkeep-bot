//! Select eligible candidates from a complete, revision-bound plan.
use super::{Report, fail, read_plan, revision, verify_inputs, version_order};
use crate::{Failure, config_snapshot, output_line, pr_context};
use cap_std::{ambient_authority, fs::Dir};
use clap::Args as ClapArgs;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use upkeep_core::Ecosystem;

#[derive(ClapArgs)]
pub(crate) struct SelectArgs {
    /// Checkout whose revision and inputs match the plan.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Complete plan JSON or monitor report.
    #[arg(long)]
    plan: PathBuf,
    /// Maximum number of selections to return.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u8).range(1..=10))]
    limit: u8,
}

pub(crate) fn select_candidates(args: SelectArgs, config: Option<PathBuf>) -> Result<(), Failure> {
    let checkout = args
        .path
        .canonicalize()
        .map_err(|_| fail("cannot access checkout"))?;
    let staging = tempfile::tempdir().map_err(|_| fail("cannot stage plan"))?;
    let (_, plan) = snapshot_plan(&args.plan, staging.path())?;
    validate_run_plan(&plan, &checkout, config.as_deref())?;
    let mut candidates = selections(&plan)?;
    let total = candidates.len();
    candidates.truncate(usize::from(args.limit));
    let report = serde_json::json!({"total": total, "candidates": candidates});
    output_line(&serde_json::to_string(&report).map_err(|_| fail("cannot encode selections"))?)
}

pub(super) fn snapshot_plan(path: &Path, staging: &Path) -> Result<(PathBuf, Report), Failure> {
    let plan_bytes = pr_context::read(path, 32 * 1024 * 1024)?;
    let mut value: serde_json::Value =
        serde_json::from_slice(&plan_bytes).map_err(|_| fail("invalid update plan"))?;
    if let Some(plan) = value.get_mut("plan") {
        value = plan.take();
    }
    let snapshot = staging.join("plan.json");
    fs::write(
        &snapshot,
        serde_json::to_vec(&value).map_err(|_| fail("invalid update plan"))?,
    )
    .map_err(|_| fail("cannot snapshot plan"))?;
    let plan = read_plan(&snapshot)?;
    Ok((snapshot, plan))
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Selection<'a> {
    Group {
        update_group: &'a str,
    },
    Individual {
        manifest: &'a Path,
        group: &'a str,
        package: &'a str,
        target: &'a str,
    },
}

type Individuals<'a> = BTreeMap<(Ecosystem, &'a Path, &'a str, &'a str), (&'a str, bool)>;

fn record_individual<'a>(
    individuals: &mut Individuals<'a>,
    entry: &'a super::Entry,
    advisory: bool,
) -> Result<(), Failure> {
    let dep = &entry.declaration;
    let target = entry
        .target
        .as_deref()
        .ok_or_else(|| fail("proposal missing target"))?;
    use std::collections::btree_map::Entry;
    match individuals.entry((dep.ecosystem, &dep.manifest, &dep.group, &dep.name)) {
        Entry::Vacant(slot) => {
            slot.insert((target, false));
        }
        Entry::Occupied(_) if advisory => {
            return Err(fail(
                "advisory proposals share an ungrouped candidate identity",
            ));
        }
        Entry::Occupied(mut slot) => {
            let (best, tied) = slot.get_mut();
            match version_order(dep.ecosystem, target, best)? {
                Ordering::Greater => (*best, *tied) = (target, false),
                Ordering::Equal => *tied = true,
                Ordering::Less => {}
            }
        }
    }
    Ok(())
}

pub(super) fn selections(plan: &Report) -> Result<Vec<Selection<'_>>, Failure> {
    let mut groups = BTreeSet::new();
    let mut advisory_declarations = BTreeSet::new();
    let mut individuals = Individuals::new();
    for entry in &plan.entries {
        if entry.action != "update_candidate" || entry.policy.as_deref() != Some("propose") {
            continue;
        }
        if plan.advisory_assessment.is_some() {
            if entry.reported_fix_for.is_empty() {
                return Err(fail("advisory proposal lacks remediation evidence"));
            }
            if !advisory_declarations.insert(&entry.declaration) {
                return Err(fail("advisory declaration has multiple proposed targets"));
            }
        }
        match entry.matched_groups.as_slice() {
            [group] => {
                groups.insert(group.as_str());
            }
            [] => {
                record_individual(&mut individuals, entry, plan.advisory_assessment.is_some())?;
            }
            _ => return Err(fail("proposal belongs to multiple update groups")),
        }
    }
    finalize_selections(individuals, groups)
}

// Determine ties only after comparing every target. A later higher version
// can resolve a tie between two lower-precedence candidates.
fn finalize_selections<'a>(
    individuals: Individuals<'a>,
    groups: BTreeSet<&'a str>,
) -> Result<Vec<Selection<'a>>, Failure> {
    let mut selected = Vec::new();
    for ((_, manifest, group, package), (target, tied)) in individuals {
        if tied {
            return Err(fail("ambiguous proposal target"));
        }
        selected.push(Selection::Individual {
            manifest,
            group,
            package,
            target,
        });
    }
    selected.extend(
        groups
            .into_iter()
            .map(|update_group| Selection::Group { update_group }),
    );
    Ok(selected)
}

pub(super) fn validate_run_plan(
    plan: &Report,
    checkout: &Path,
    config: Option<&Path>,
) -> Result<(), Failure> {
    if !plan.complete
        || plan.schema_version != 1
        || plan.base_revision.is_none()
        || revision(checkout) != plan.base_revision
    {
        return Err(fail(
            "preparation requires a complete plan bound to the current Git revision",
        ));
    }
    let path = config
        .map(Path::to_path_buf)
        .unwrap_or_else(|| checkout.join("upkeep.yaml"));
    let (_, fingerprint) = config_snapshot(&path, config.is_none())?;
    if fingerprint != plan.config_fingerprint {
        return Err(fail("plan configuration changed; regenerate the preview"));
    }
    let root = Dir::open_ambient_dir(checkout, ambient_authority())
        .map_err(|_| fail("cannot open checkout"))?;
    verify_inputs(&root, &plan.input_sha256)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grouped_advisories_keep_distinct_python_markers() -> serde_json::Result<()> {
        let proposal = |marker, target| {
            json!({
                "declaration": {
                    "manifest": "pyproject.toml",
                    "group": "project",
                    "name": "widget",
                    "ecosystem": "python",
                    "requirement": format!("widget; sys_platform {marker}")
                },
                "action": "update_candidate",
                "policy": "propose",
                "target": target,
                "matched_groups": ["security"],
                "reported_fix_for": ["TEST-FIX"]
            })
        };
        let mut plan: Report = serde_json::from_value(json!({
            "schema_version": 1,
            "config_fingerprint": "",
            "complete": true,
            "input_sha256": {},
            "advisory_assessment": {"complete": true, "report_sha256": "a".repeat(64)},
            "entries": [proposal("== 'linux'", "2.0"), proposal("!= 'linux'", "1.5")]
        }))?;
        assert!(matches!(
            selections(&plan).as_deref(),
            Ok([Selection::Group {
                update_group: "security"
            }])
        ));
        for entry in &mut plan.entries {
            entry.matched_groups.clear();
        }
        assert!(
            matches!(selections(&plan), Err(error) if error.message.contains("ungrouped candidate identity"))
        );
        Ok(())
    }

    #[test]
    fn only_a_tie_at_the_highest_precedence_blocks_selection() -> serde_json::Result<()> {
        let proposal = |target| {
            json!({
                "declaration": {
                    "manifest":"package.json", "group":"dependencies", "name":"widget",
                    "ecosystem":"npm", "requirement":"1.0.0"
                },
                "action":"update_candidate","policy":"propose","target":target,"matched_groups":[]
            })
        };
        let mut plan: Report = serde_json::from_value(json!({
            "schema_version":1,"config_fingerprint":"","complete":true,"input_sha256":{},
            "entries":[proposal("1.1.0+a"),proposal("1.1.0+b")]
        }))?;
        assert!(
            matches!(selections(&plan),Err(error) if error.message.contains("ambiguous proposal target"))
        );
        plan.entries
            .push(serde_json::from_value(proposal("1.2.0"))?);
        assert!(matches!(
            selections(&plan).as_deref(),
            Ok([Selection::Individual {
                target: "1.2.0",
                ..
            }])
        ));
        plan.entries.reverse();
        assert!(matches!(
            selections(&plan).as_deref(),
            Ok([Selection::Individual {
                target: "1.2.0",
                ..
            }])
        ));
        Ok(())
    }
}
