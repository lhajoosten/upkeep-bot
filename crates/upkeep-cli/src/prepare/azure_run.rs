//! Produce a bounded, immutable delivery artifact from a trusted plan.

use super::{Args, Report, execute, fail, read_plan, revision, verify_inputs, version_order};
use crate::{Failure, azure, config_snapshot, digest_bytes, pr_context};
use cap_std::{ambient_authority, fs::Dir};
use clap::Args as ClapArgs;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use upkeep_core::Ecosystem;

/// Prepare a bounded, immutable Azure run from an existing trusted plan.
#[derive(ClapArgs)]
pub(crate) struct RunArgs {
    /// Checkout whose revision and inputs match the plan.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Complete plan JSON, or a complete monitor JSON containing a plan.
    #[arg(long)]
    plan: PathBuf,
    /// Local immutable Docker resolver image ID.
    #[arg(long)]
    resolver_image: String,
    /// Runner-owned offline cache outside the checkout.
    #[arg(long)]
    resolver_cache: PathBuf,
    /// Local immutable Trivy image containing the approved vulnerability database.
    #[arg(long)]
    scanner_image: Option<String>,
    /// Runner-owned feed policy, if required by the plan.
    #[arg(long)]
    feed_policy: Option<PathBuf>,
    /// Maximum candidate slots available to the Azure run, from 0 to 100.
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
    creation_budget: u8,
    /// Reserve slots for confirmed advisory remediations before ordinary updates.
    #[arg(long)]
    security_first: bool,
    /// New artifact directory outside the checkout.
    #[arg(long)]
    output: PathBuf,
}

pub(crate) fn prepare_run(args: RunArgs, config: Option<PathBuf>) -> Result<(), Failure> {
    let checkout = args
        .path
        .canonicalize()
        .map_err(|_| fail("cannot access checkout"))?;
    let (output, staging) = stage_run(&args, &checkout)?;
    let (snapshot, plan) = snapshot_plan(&args.plan, staging.path())?;
    validate_run_plan(&plan, &checkout, config.as_deref())?;
    verify_scanner(&plan, &args)?;
    let target_path = checkout.join(".upkeep/azure.json");
    let target = stage_target(&checkout, &target_path, staging.path(), &plan)?;
    let run = RunPreparation {
        args: &args,
        checkout: &checkout,
        config: config.as_deref(),
        staging: staging.path(),
        snapshot: &snapshot,
    };
    let candidates = run.prepare_candidates(&plan, target.len())?;
    validate_run_plan(&plan, &checkout, config.as_deref())?;
    if pr_context::read(&target_path, 64 * 1024)? != target {
        return Err(fail("Azure target changed during preparation"));
    }
    let manifest = azure::RunManifest {
        target: "/workspace/.upkeep/azure.json".into(),
        target_sha256: digest_bytes(&target),
        path: "/workspace".into(),
        creation_budget: usize::from(args.creation_budget),
        security_first: args.security_first,
        candidates,
    };
    let manifest =
        serde_json::to_vec_pretty(&manifest).map_err(|_| fail("cannot encode Azure run"))?;
    publish_artifact(staging.path(), &output, &manifest)
}

fn stage_run(args: &RunArgs, checkout: &Path) -> Result<(PathBuf, tempfile::TempDir), Failure> {
    let parent = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|_| fail("artifact parent must exist"))?;
    if parent.starts_with(checkout) || args.output.exists() {
        return Err(fail("choose a new artifact directory outside the checkout"));
    }
    let output = parent.join(
        args.output
            .file_name()
            .ok_or_else(|| fail("expected artifact directory name"))?,
    );
    let staging = tempfile::tempdir_in(&parent).map_err(|_| fail("cannot stage run"))?;
    Ok((output, staging))
}

fn snapshot_plan(path: &Path, staging: &Path) -> Result<(PathBuf, Report), Failure> {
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

fn verify_scanner(plan: &Report, args: &RunArgs) -> Result<(), Failure> {
    match (
        plan.advisory_assessment.is_some(),
        args.scanner_image.is_some(),
    ) {
        (true, false) => return Err(fail("advisory run requires --scanner-image")),
        (false, true) => return Err(fail("scanner verification requires an advisory plan")),
        _ => {}
    }
    if let Some(image) = &args.scanner_image
        && !crate::resolver::valid_image_id(image)
    {
        return Err(fail(
            "scanner image must be a locally installed immutable sha256 image ID",
        ));
    }
    if let Some(scan) = &plan.advisory_assessment
        && (!scan.complete
            || scan.report_sha256.len() != 64
            || !scan.report_sha256.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(fail(
            "scanner verification requires a complete advisory plan",
        ));
    }
    Ok(())
}

fn stage_target(
    checkout: &Path,
    target_path: &Path,
    staging: &Path,
    plan: &Report,
) -> Result<Vec<u8>, Failure> {
    if !fs::symlink_metadata(checkout.join(".upkeep")).is_ok_and(|m| m.is_dir()) {
        return Err(fail("Azure target directory must be a regular directory"));
    }
    let target = pr_context::read(target_path, 64 * 1024)?;
    azure::validate_target(&target)?;
    let target_snapshot = staging.join("target.json");
    fs::write(&target_snapshot, &target).map_err(|_| fail("cannot stage target"))?;
    let base = plan
        .base_revision
        .as_deref()
        .filter(|revision| revision.len() == 40)
        .ok_or_else(|| fail("Azure Repos requires a SHA-1 base commit"))?;
    check_committed_target(checkout, base, &target_snapshot)?;
    Ok(target)
}

struct RunPreparation<'a> {
    args: &'a RunArgs,
    checkout: &'a Path,
    config: Option<&'a Path>,
    staging: &'a Path,
    snapshot: &'a Path,
}

impl RunPreparation<'_> {
    fn prepare_candidates(
        &self,
        plan: &Report,
        target_bytes: usize,
    ) -> Result<Vec<azure::RunCandidate>, Failure> {
        let selections = selections(plan)?;
        let mut candidates = Vec::new();
        let mut sources = BTreeSet::new();
        let mut total = target_bytes;
        for (index, selection) in selections.into_iter().enumerate() {
            let (source, candidate) = self.prepare_candidate(index, selection, &mut total)?;
            if !sources.insert(source) {
                return Err(fail("duplicate Azure run candidate identity"));
            }
            candidates.push(candidate);
        }
        Ok(candidates)
    }

    fn prepare_candidate(
        &self,
        index: usize,
        selection: Selection<'_>,
        total: &mut usize,
    ) -> Result<(String, azure::RunCandidate), Failure> {
        let patch_name = format!("candidate-{index}.patch");
        let report_name = format!("candidate-{index}.json");
        let patch_path = self.staging.join(&patch_name);
        let report_path = self.staging.join(&report_name);
        let report = execute(
            self.candidate_args(selection, &patch_path),
            self.config.map(Path::to_owned),
        )?
        .ok_or_else(|| fail("missing preparation report"))?;
        let report_bytes = serde_json::to_vec_pretty(&report)
            .map_err(|_| fail("cannot encode preparation report"))?;
        let patch = pr_context::read(&patch_path, 16 * 1024 * 1024)?;
        if report_bytes.len() > 1024 * 1024 {
            return Err(fail("preparation report exceeds 1 MiB"));
        }
        *total += report_bytes.len() + patch.len();
        if *total > 64 * 1024 * 1024 {
            return Err(fail("Azure run evidence limit exceeded"));
        }
        fs::write(&report_path, &report_bytes)
            .map_err(|_| fail("cannot stage preparation report"))?;
        let source = azure::preflight(
            self.staging.join("target.json"),
            self.checkout.to_owned(),
            report_path,
            patch_path,
        )?;
        Ok((
            source,
            azure::RunCandidate {
                report: format!("/evidence/{report_name}").into(),
                report_sha256: digest_bytes(&report_bytes),
                patch: format!("/evidence/{patch_name}").into(),
                patch_sha256: digest_bytes(&patch),
            },
        ))
    }

    fn candidate_args(&self, selection: Selection<'_>, patch_path: &Path) -> Args {
        let args = self.args;
        let (group, manifest, declaration_group, package, target) = match selection {
            Selection::Group(group) => (Some(group.into()), None, None, None, None),
            Selection::Individual {
                manifest,
                group,
                package,
                target,
            } => (
                None,
                Some(manifest.into()),
                Some(group.into()),
                Some(package.into()),
                Some(target.into()),
            ),
        };
        Args {
            path: self.checkout.to_owned(),
            plan: self.snapshot.to_owned(),
            manifest,
            group: declaration_group,
            package,
            target,
            update_group: group,
            resolver_image: args.resolver_image.clone(),
            feed_policy: args.feed_policy.clone(),
            resolver_cache: args.resolver_cache.clone(),
            scanner_image: args.scanner_image.clone(),
            report: false,
            delivery_report: true,
            output: patch_path.to_owned(),
        }
    }
}

fn check_committed_target(
    checkout: &Path,
    base: &str,
    target_snapshot: &Path,
) -> Result<(), Failure> {
    let git = |arguments: &[&std::ffi::OsStr]| {
        Command::new("git")
            .current_dir(checkout)
            .arg("--no-optional-locks")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .args(arguments)
            .output()
            .map_err(|_| fail("cannot check Azure target"))
    };
    let object = git(&[
        "hash-object".as_ref(),
        "--no-filters".as_ref(),
        target_snapshot.as_os_str(),
    ])?;
    let tree = git(&[
        "ls-tree".as_ref(),
        base.as_ref(),
        "--".as_ref(),
        ".upkeep/azure.json".as_ref(),
    ])?;
    let expected = format!(
        " blob {}\t.upkeep/azure.json\n",
        String::from_utf8_lossy(&object.stdout).trim()
    );
    if !object.status.success()
        || !tree.status.success()
        || tree
            .stdout
            .strip_prefix(b"100644")
            .or_else(|| tree.stdout.strip_prefix(b"100755"))
            != Some(expected.as_bytes())
    {
        return Err(fail(
            "Azure target must be a committed regular file matching the current Git revision",
        ));
    }
    Ok(())
}

enum Selection<'a> {
    Group(&'a str),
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

fn selections(plan: &Report) -> Result<Vec<Selection<'_>>, Failure> {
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
    if individuals.len() + groups.len() > 10 {
        return Err(fail("Azure run preparation exceeds 10 candidates"));
    }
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
    selected.extend(groups.into_iter().map(Selection::Group));
    Ok(selected)
}

fn publish_artifact(staging: &Path, output: &Path, manifest: &[u8]) -> Result<(), Failure> {
    // Create the destination exclusively; run.json is always installed last.
    fs::create_dir(output).map_err(|_| fail("cannot create artifact directory"))?;
    let mut published = Vec::new();
    let publish = (|| {
        for entry in fs::read_dir(staging).map_err(|_| fail("cannot read staged evidence"))? {
            let entry = entry.map_err(|_| fail("cannot read staged evidence"))?;
            let name = entry.file_name();
            if name.to_string_lossy().starts_with("candidate-") {
                let path = output.join(name);
                fs::rename(entry.path(), &path)
                    .map_err(|_| fail("cannot publish staged evidence"))?;
                published.push(path);
            }
        }
        let mut run =
            tempfile::NamedTempFile::new_in(output).map_err(|_| fail("cannot stage run"))?;
        run.write_all(manifest)
            .map_err(|_| fail("cannot stage run"))?;
        run.persist_noclobber(output.join("run.json"))
            .map_err(|_| fail("cannot publish run"))?;
        Ok(())
    })();
    if publish.is_err() {
        for path in published {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(output);
    }
    publish
}

fn validate_run_plan(plan: &Report, checkout: &Path, config: Option<&Path>) -> Result<(), Failure> {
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
            Ok([Selection::Group("security")])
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
