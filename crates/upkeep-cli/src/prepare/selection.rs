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
    /// Runner-owned JSON selecting an exact individual or group before applying the limit.
    #[arg(long)]
    approved: Option<PathBuf>,
    /// Include the temporary constrained registry manifest for an approved single-project candidate.
    #[arg(long, requires = "approved")]
    seed_manifest: bool,
    /// Include the exact declaration targets of selected named update groups.
    #[arg(long)]
    group_members: bool,
    /// Prefer configured groups before individual candidates when applying the limit.
    #[arg(long)]
    prefer_groups: bool,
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
    filter_selected(
        &mut candidates,
        args.approved.as_deref(),
        args.limit,
        args.prefer_groups,
    )?;
    let seed_manifest = if args.seed_manifest && !candidates.is_empty() {
        Some(staged_seed_manifest(&checkout, &plan, &candidates[0])?)
    } else {
        None
    };
    write_selections(&plan, &candidates, total, seed_manifest, args.group_members)
}

fn write_selections(
    plan: &Report,
    candidates: &[Selection<'_>],
    total: usize,
    seed_manifest: Option<String>,
    group_members: bool,
) -> Result<(), Failure> {
    let mut report = serde_json::json!({"total": total, "candidates": candidates, "seed_manifest": seed_manifest});
    if group_members {
        report["group_members"] = serde_json::to_value(selected_group_members(plan, candidates)?)
            .map_err(|_| fail("cannot encode selected group members"))?;
    }
    output_line(&serde_json::to_string(&report).map_err(|_| fail("cannot encode selections"))?)
}

fn filter_selected(
    candidates: &mut Vec<Selection<'_>>,
    approved: Option<&Path>,
    limit: u8,
    prefer_groups: bool,
) -> Result<(), Failure> {
    if let Some(path) = approved {
        let requested: ApprovedSelection =
            serde_json::from_slice(&pr_context::read(path, 64 * 1024)?)
                .map_err(|_| fail("invalid approved selection"))?;
        candidates.retain(|candidate| requested.matches(candidate));
    }
    if prefer_groups {
        candidates.sort_by_key(|candidate| !matches!(candidate, Selection::Group { .. }));
    }
    candidates.truncate(usize::from(limit));
    Ok(())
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

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ApprovedSelection {
    Group {
        update_group: String,
    },
    Individual {
        manifest: PathBuf,
        group: String,
        package: String,
        target: String,
    },
}

impl ApprovedSelection {
    fn matches(&self, candidate: &Selection<'_>) -> bool {
        match (self, candidate) {
            (
                Self::Group {
                    update_group: approved,
                },
                Selection::Group { update_group },
            ) => approved == update_group,
            (
                Self::Individual {
                    manifest: approved_manifest,
                    group: approved_group,
                    package: approved_package,
                    target: approved_target,
                },
                Selection::Individual {
                    manifest,
                    group,
                    package,
                    target,
                },
            ) => {
                approved_manifest == manifest
                    && approved_group == group
                    && approved_package == package
                    && approved_target == target
            }
            _ => false,
        }
    }
}

fn selected_group_members<'a>(
    plan: &'a Report,
    candidates: &[Selection<'a>],
) -> Result<BTreeMap<&'a str, Vec<Selection<'a>>>, Failure> {
    let mut groups = BTreeMap::new();
    for candidate in candidates {
        if let Selection::Group { update_group } = candidate {
            let projects = super::select_group(&plan.entries, update_group)?;
            let members = projects
                .into_values()
                .flatten()
                .map(|change| Selection::Individual {
                    manifest: &change.dep.manifest,
                    group: &change.dep.group,
                    package: &change.dep.name,
                    target: change.target,
                })
                .collect();
            groups.insert(*update_group, members);
        }
    }
    Ok(groups)
}

fn group_seed_manifest(checkout: &Path, plan: &Report, name: &str) -> Result<String, Failure> {
    let projects = super::select_group(&plan.entries, name)?;
    if projects.len() != 1 {
        return Err(fail("group seed manifest requires one Python project"));
    }
    let (manifest, changes) = projects
        .into_iter()
        .next()
        .ok_or_else(|| fail("missing approved group"))?;
    let (_, _, ecosystem) = super::project_kind(manifest)?;
    if ecosystem != Ecosystem::Python
        || changes
            .iter()
            .any(|change| change.dep.ecosystem != ecosystem)
    {
        return Err(fail("group seed manifest requires one Python project"));
    }
    let root = Dir::open_ambient_dir(checkout, ambient_authority())
        .map_err(|_| fail("cannot open checkout"))?;
    let mut edited = super::read(&root, manifest)?;
    if plan.input_sha256.get(manifest) != Some(&crate::digest(&edited)) {
        return Err(fail("selected input missing or stale"));
    }
    for change in changes {
        edited = edit_seed_manifest(
            &edited,
            change.dep,
            change.target,
            change.baseline,
            change.lock_only,
        )?;
    }
    Ok(edited)
}

fn staged_seed_manifest(
    checkout: &Path,
    plan: &Report,
    selection: &Selection<'_>,
) -> Result<String, Failure> {
    let (manifest, group, package, target) = match selection {
        Selection::Group { update_group } => {
            return group_seed_manifest(checkout, plan, update_group);
        }
        Selection::Individual {
            manifest,
            group,
            package,
            target,
        } => (manifest, group, package, target),
    };
    let mut entries = plan.entries.iter().filter(|entry| {
        let dep = &entry.declaration;
        dep.manifest == *manifest
            && dep.group == *group
            && dep.name == *package
            && entry.target.as_deref() == Some(*target)
            && entry.policy.as_deref() == Some("propose")
            && entry.action == "update_candidate"
    });
    let entry = entries
        .next()
        .ok_or_else(|| fail("missing approved declaration"))?;
    if entries.next().is_some() {
        return Err(fail("ambiguous seed manifest selection"));
    }
    let (target, baseline, lock_only) = super::eligible_change(entry, false)?;
    let (_, _, ecosystem) = super::project_kind(manifest)?;
    if ecosystem != entry.declaration.ecosystem {
        return Err(fail(
            "seed manifest ecosystem differs from the approved declaration",
        ));
    }
    let root = Dir::open_ambient_dir(checkout, ambient_authority())
        .map_err(|_| fail("cannot open checkout"))?;
    let original = super::read(&root, manifest)?;
    if plan.input_sha256.get(*manifest) != Some(&crate::digest(&original)) {
        return Err(fail("selected input missing or stale"));
    }
    edit_seed_manifest(&original, &entry.declaration, target, baseline, lock_only)
}

fn edit_seed_manifest(
    original: &str,
    dependency: &upkeep_core::Dependency,
    target: &str,
    baseline: &str,
    lock_only: bool,
) -> Result<String, Failure> {
    match (lock_only, dependency.ecosystem) {
        (true, Ecosystem::Python) => upkeep_edit::constrain_python(original, dependency, target),
        (true, Ecosystem::Npm) => upkeep_edit::constrain_npm(original, dependency, target),
        (true, Ecosystem::Cargo) => Err(upkeep_edit::EditError::Invalid),
        (false, _) => upkeep_edit::update_pin(original, dependency, baseline, target),
    }
    .map_err(|error| Failure::new(5, error.to_string()))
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
    fn explicit_approval_is_filtered_before_the_automatic_limit()
    -> Result<(), Box<dyn std::error::Error>> {
        let names: Vec<_> = (0..12).map(|i| format!("package-{i:02}")).collect();
        let mut candidates: Vec<_> = names
            .iter()
            .map(|name| Selection::Individual {
                manifest: Path::new("pyproject.toml"),
                group: "project",
                package: name,
                target: "2.0",
            })
            .collect();
        let directory = tempfile::tempdir()?;
        let approval = directory.path().join("approved.json");
        fs::write(
            &approval,
            serde_json::to_vec(
                &json!({"kind":"individual","manifest":"pyproject.toml","group":"project","package":"package-11","target":"2.0"}),
            )?,
        )?;
        filter_selected(&mut candidates, Some(&approval), 1, false)
            .map_err(|error| error.message)?;
        assert!(matches!(
            candidates.as_slice(),
            [Selection::Individual {
                package: "package-11",
                ..
            }]
        ));
        Ok(())
    }

    #[test]
    fn configured_groups_can_take_priority_before_the_selection_limit() -> Result<(), String> {
        let mut candidates = vec![
            Selection::Individual {
                manifest: Path::new("pyproject.toml"),
                group: "project",
                package: "first",
                target: "2.0",
            },
            Selection::Group {
                update_group: "runtime",
            },
        ];
        filter_selected(&mut candidates, None, 1, true).map_err(|error| error.message)?;
        assert!(matches!(
            candidates.as_slice(),
            [Selection::Group {
                update_group: "runtime"
            }]
        ));
        Ok(())
    }

    #[test]
    fn seed_manifest_reuses_native_edit_for_exact_and_range_updates()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = Path::new("pyproject.toml");
        for (requirement, constraint, footprint) in [
            ("widget==1.0", "==1.0", "manifest_and_lockfile"),
            ("widget>=1,<3", ">=1, <3", "lockfile_only"),
        ] {
            let original = format!("[dependency-groups]\ndev=['{requirement}'] # keep\n");
            fs::write(directory.path().join(path), &original)?;
            let plan: Report = serde_json::from_value(
                json!({"schema_version":1,"config_fingerprint":"","complete":true,
                "input_sha256":{"pyproject.toml": crate::digest(&original)},"entries":[{"declaration":{"manifest":"pyproject.toml","group":"dependency-group:dev","name":"widget","ecosystem":"python","requirement":requirement,"constraint":constraint},"action":"update_candidate","policy":"propose","target":"2.0","baseline":"1.0","footprint":footprint,"matched_groups":[]}]}),
            )?;
            let selection = Selection::Individual {
                manifest: path,
                group: "dependency-group:dev",
                package: "widget",
                target: "2.0",
            };
            let edited = staged_seed_manifest(directory.path(), &plan, &selection)
                .map_err(|error| error.message)?;
            assert!(
                edited.contains("widget==2.0") || edited.contains("widget ==2.0"),
                "{edited}"
            );
            assert!(edited.contains("# keep"));
            assert_eq!(fs::read_to_string(directory.path().join(path))?, original);
        }
        Ok(())
    }

    #[test]
    fn python_group_seed_pins_each_selected_target_in_one_manifest()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = Path::new("pyproject.toml");
        let original = "[project]\ndependencies=['widget>=1,<3', 'other==4.0'] # keep\n";
        fs::write(directory.path().join(path), original)?;
        let proposal = |(name, requirement, constraint), (old, target, footprint)| {
            json!({
              "declaration":{"manifest":"pyproject.toml","group":"project","name":name,"ecosystem":"python","requirement":requirement,"constraint":constraint},
              "action":"update_candidate","policy":"propose","category":"minor","target":target,"baseline":old,"footprint":footprint,"matched_groups":["runtime"]
            })
        };
        let mut plan: Report = serde_json::from_value(
            json!({"schema_version":1,"config_fingerprint":"","complete":true,
            "input_sha256":{"pyproject.toml": crate::digest(original)}, "entries":[
                proposal(("widget","widget>=1,<3",">=1, <3"),("1.0","1.5","lockfile_only")),
                proposal(("widget","widget>=1,<3",">=1, <3"),("1.0","2.0","lockfile_only")),
                proposal(("other","other==4.0","==4.0"),("4.0","4.1","manifest_and_lockfile"))
            ]}),
        )?;
        let selection = Selection::Group {
            update_group: "runtime",
        };
        let members = selected_group_members(
            &plan,
            &[Selection::Group {
                update_group: "runtime",
            }],
        )
        .map_err(|error| error.message)?;
        assert_eq!(
            serde_json::to_value(&members["runtime"])?,
            json!([
                {"kind":"individual","manifest":"pyproject.toml","group":"project","package":"other","target":"4.1"},
                {"kind":"individual","manifest":"pyproject.toml","group":"project","package":"widget","target":"2.0"}
            ])
        );
        let edited = staged_seed_manifest(directory.path(), &plan, &selection)
            .map_err(|error| error.message)?;
        assert!(
            edited.contains("widget==2.0") || edited.contains("widget ==2.0"),
            "{edited}"
        );
        assert!(edited.contains("other==4.1"), "{edited}");
        assert!(edited.contains("# keep"));
        assert_eq!(fs::read_to_string(directory.path().join(path))?, original);
        plan.entries[2].declaration.manifest = PathBuf::from("other/pyproject.toml");
        assert!(staged_seed_manifest(directory.path(), &plan, &selection).is_err());
        Ok(())
    }

    #[test]
    fn npm_seed_manifest_pins_the_approved_target_without_touching_siblings()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = Path::new("package.json");
        let original = r#"{"dependencies":{"widget":"1.0.0","other":"3.0.0"}}"#;
        fs::write(directory.path().join(path), original)?;
        let plan: Report = serde_json::from_value(
            json!({"schema_version":1,"config_fingerprint":"","complete":true,
            "input_sha256":{"package.json": crate::digest(original)}, "entries":[{"declaration":{"manifest":"package.json","group":"dependencies","name":"widget","ecosystem":"npm","requirement":"1.0.0","constraint":"1.0.0"},"action":"update_candidate","policy":"propose","target":"2.0.0","baseline":"1.0.0","footprint":"manifest_and_lockfile","matched_groups":[]}]}),
        )?;
        let selection = Selection::Individual {
            manifest: path,
            group: "dependencies",
            package: "widget",
            target: "2.0.0",
        };
        let edited = staged_seed_manifest(directory.path(), &plan, &selection)
            .map_err(|error| error.message)?;
        assert_eq!(edited, original.replace("1.0.0", "2.0.0"));
        assert_eq!(fs::read_to_string(directory.path().join(path))?, original);
        Ok(())
    }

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
