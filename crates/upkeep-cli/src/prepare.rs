//! Consume a bound plan and emit a patch only after isolated resolution succeeds.
use super::{Failure, config_snapshot, digest, plan::revision, resolver};
use cap_std::{ambient_authority, fs::Dir};
use clap::Args as ClapArgs;
use serde::Deserialize;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::Command,
};
use upkeep_core::{Dependency, Ecosystem, planning::same_declaration};

mod azure_run;
mod private_python;
mod selection;
mod transitive;
use super::advisories::leaf;
pub(super) use azure_run::{RunArgs, prepare_run};
pub(super) use selection::{SelectArgs, select_candidates};
use upkeep_edit::{constrain_npm, constrain_python, restore_npm_range, update_pin};

#[derive(ClapArgs)]
pub(super) struct Args {
    /// Repository checkout used to generate the plan.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Saved JSON report from upkeep plan.
    #[arg(long)]
    plan: PathBuf,
    /// Repository-relative manifest path in the selected entry.
    #[arg(
        long,
        required_unless_present = "update_group",
        conflicts_with = "update_group"
    )]
    manifest: Option<PathBuf>,
    /// Declaration group, for example dependencies or project.
    #[arg(
        long,
        required_unless_present = "update_group",
        conflicts_with = "update_group"
    )]
    group: Option<String>,
    /// Normalized package name.
    #[arg(
        long,
        required_unless_present = "update_group",
        conflicts_with = "update_group"
    )]
    package: Option<String>,
    /// Exact proposed release.
    #[arg(
        long,
        required_unless_present = "update_group",
        conflicts_with = "update_group"
    )]
    target: Option<String>,
    /// Prepare every proposed declaration in this configured update group together.
    #[arg(long)]
    update_group: Option<String>,
    /// Local Docker image ID containing the trusted package manager.
    #[arg(long)]
    resolver_image: String,
    /// Runner-owned JSON feed policy outside the checkout.
    #[arg(long)]
    feed_policy: Option<PathBuf>,
    /// Operator-provided offline resolver cache outside the checkout.
    #[arg(long)]
    resolver_cache: PathBuf,
    /// Local immutable Trivy image including its database, required for an advisory plan.
    #[arg(long)]
    scanner_image: Option<String>,
    /// Write structured validation evidence as JSON to stdout.
    #[arg(long)]
    report: bool,
    /// Include verified changed file contents in the JSON report for container delivery.
    #[arg(long, conflicts_with = "report")]
    delivery_report: bool,
    /// New patch file. Existing paths are refused.
    #[arg(long)]
    output: PathBuf,
}
#[derive(Deserialize)]
struct PlannedScan {
    complete: bool,
    report_sha256: String,
}
#[derive(Deserialize)]
struct Report {
    advisory_assessment: Option<PlannedScan>,
    schema_version: u32,
    config_fingerprint: String,
    npm_routes_sha256: Option<String>,
    complete: bool,
    base_revision: Option<String>,
    input_sha256: BTreeMap<PathBuf, String>,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    reported_fix_for: BTreeSet<String>,
    declaration: Dependency,
    feed: Option<String>,
    npm_evidence: Option<NpmEvidence>,
    python_evidence: Option<super::feeds::PythonEvidence>,
    action: String,
    policy: Option<String>,
    target: Option<String>,
    baseline: Option<String>,
    footprint: Option<String>,
    matched_groups: Vec<String>,
    category: Option<String>,
    release_notes: Option<String>,
}

#[derive(Deserialize)]
struct NpmEvidence {
    endpoint_sha256: String,
    publication_sha256: String,
}

fn fail(message: &str) -> Failure {
    Failure::new(5, message)
}
pub(super) fn read(root: &Dir, path: &Path) -> Result<String, Failure> {
    if !root.symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(fail("expected regular input file"));
    }
    let file = root.open(path).map_err(|_| fail("cannot open input"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(fail("expected regular opened input"));
    }
    let mut data = String::new();
    file.take(1024 * 1024 + 1)
        .read_to_string(&mut data)
        .map_err(|_| fail("cannot read UTF-8 input"))?;
    if data.len() > 1024 * 1024 {
        return Err(fail("input exceeds 1 MiB"));
    }
    Ok(data)
}
pub(super) fn verify_inputs(root: &Dir, inputs: &BTreeMap<PathBuf, String>) -> Result<(), Failure> {
    for (path, hash) in inputs {
        if !path.components().all(|c| matches!(c, Component::Normal(_)))
            || digest(&read(root, path)?) != *hash
        {
            return Err(fail("plan input changed"));
        }
    }
    Ok(())
}
fn read_plan(path: &Path) -> Result<Report, Failure> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(fail("plan must be a regular file"));
    }
    let file = fs::File::open(path).map_err(|_| fail("cannot open plan"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(fail("plan must be a regular file"));
    }
    let mut input = Vec::new();
    file.take(32 * 1024 * 1024 + 1)
        .read_to_end(&mut input)
        .map_err(|_| fail("cannot read plan"))?;
    if input.len() > 32 * 1024 * 1024 {
        return Err(fail("plan exceeds 32 MiB"));
    }
    serde_json::from_slice(&input).map_err(|_| fail("invalid update plan"))
}

pub(super) fn run(args: Args, config: Option<PathBuf>) -> Result<(), Failure> {
    if let Some(report) = execute(args, config)? {
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &report)
            .map_err(|_| fail("cannot write preparation evidence"))?;
        writeln!(stdout).map_err(|_| fail("cannot write preparation evidence"))?;
    }
    Ok(())
}

fn execute(
    args: Args,
    config: Option<PathBuf>,
) -> Result<Option<super::pr_context::Prepared>, Failure> {
    let plan = read_plan(&args.plan)?;
    let checkout = bound_checkout(&args, &plan)?;
    let optional_config = config.is_none();
    let config_path = config.unwrap_or_else(|| checkout.join("upkeep.yaml"));
    let check_config = || validate_config(&config_path, optional_config, &plan.config_fingerprint);
    check_config()?;
    let (output_parent, output_path, cache) =
        preparation_paths(&args.output, &args.resolver_cache, &checkout)?;
    let (root, projects) = selected_projects(&args, &checkout, &plan)?;
    let (scratch, security) = resolve_projects(
        &args,
        &plan,
        &projects,
        (&root, &cache, &checkout),
        (&config_path, optional_config),
    )?;
    verify_inputs(&root, &plan.input_sha256)?;
    check_config()?;
    if revision(&checkout) != plan.base_revision {
        return Err(fail("checkout changed during preparation"));
    }
    let patch = publish_patch(scratch.path(), &output_parent, &output_path)?;
    preparation_report(args, &plan, projects, scratch.path(), (security, &patch))
}

fn selected_projects<'a>(
    args: &Args,
    checkout: &Path,
    plan: &'a Report,
) -> Result<(Dir, Projects<'a>), Failure> {
    let root = Dir::open_ambient_dir(checkout, ambient_authority())
        .map_err(|_| fail("cannot open checkout"))?;
    verify_inputs(&root, &plan.input_sha256)?;
    let projects = select(args, &plan.entries)?;
    Ok((root, projects))
}

fn resolve_projects(
    args: &Args,
    plan: &Report,
    projects: &Projects<'_>,
    (root, cache, checkout): (&Dir, &Path, &Path),
    (config_path, optional_config): (&Path, bool),
) -> Result<
    (
        tempfile::TempDir,
        Option<super::pr_context::SecurityEvidence>,
    ),
    Failure,
> {
    let (routing_config, fingerprint) = config_snapshot(config_path, optional_config)?;
    if fingerprint != plan.config_fingerprint {
        return Err(fail("plan configuration changed; regenerate the preview"));
    }
    let policy = super::feeds::Feeds::load(args.feed_policy.as_deref(), checkout)?;
    let routes = verify_routes(projects, plan, &routing_config, &policy)?;
    let scanner = verify_scanner(plan, args.scanner_image.as_deref(), projects)?;
    let scratch = prepare_projects(
        projects,
        root,
        &plan.input_sha256,
        (cache, &args.resolver_image),
        &routes,
    )?;
    let security = scanner
        .map(|(scan, image)| verify_security(scratch.path(), projects, scan, image))
        .transpose()?;
    Ok((scratch, security))
}

fn preparation_report(
    args: Args,
    plan: &Report,
    projects: Projects<'_>,
    scratch: &Path,
    (security, patch): (Option<super::pr_context::SecurityEvidence>, &[u8]),
) -> Result<Option<super::pr_context::Prepared>, Failure> {
    if args.report || args.delivery_report {
        let updates = report_members(projects);
        let files = file_evidence(&updates, &plan.input_sha256, scratch, args.delivery_report)?;
        let report = super::pr_context::Prepared {
            runtime: false,
            security,
            schema_version: 1,
            files,
            base_revision: plan
                .base_revision
                .clone()
                .ok_or_else(|| fail("missing Git revision"))?,
            patch_sha256: super::digest_bytes(patch),
            resolver_image: args.resolver_image,
            update_group: args.update_group,
            updates,
        };
        return Ok(Some(report));
    }
    Ok(None)
}

type Projects<'a> = BTreeMap<&'a Path, Vec<Change<'a>>>;

fn bound_checkout(args: &Args, plan: &Report) -> Result<PathBuf, Failure> {
    let checkout = args
        .path
        .canonicalize()
        .map_err(|_| fail("cannot access checkout"))?;
    if !plan.complete
        || plan.schema_version != 1
        || plan.base_revision.is_none()
        || revision(&checkout) != plan.base_revision
    {
        return Err(fail(
            "preparation requires a complete plan bound to the current Git revision",
        ));
    }
    Ok(checkout)
}

fn validate_config(path: &Path, optional: bool, fingerprint: &str) -> Result<(), Failure> {
    let (_, observed) = config_snapshot(path, optional)?;
    if observed != fingerprint {
        return Err(fail("plan configuration changed; regenerate the preview"));
    }
    Ok(())
}

pub(super) fn preparation_paths(
    output: &Path,
    resolver_cache: &Path,
    checkout: &Path,
) -> Result<(PathBuf, PathBuf, PathBuf), Failure> {
    let output_parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|_| fail("patch output directory must exist"))?;
    if output_parent.starts_with(checkout) || output.exists() {
        return Err(fail("choose a new patch path outside the checkout"));
    }
    let output_path = output_parent.join(
        output
            .file_name()
            .ok_or_else(|| fail("expected a patch filename"))?,
    );
    let cache = resolver_cache
        .canonicalize()
        .map_err(|_| fail("offline resolver cache missing"))?;
    if cache.starts_with(checkout) || checkout.starts_with(&cache) || !cache.is_dir() {
        return Err(fail("use a trusted cache outside the checkout"));
    }
    Ok((output_parent, output_path, cache))
}

struct Routes<'a> {
    entries: &'a [Entry],
    npm: Option<NpmProvenance<'a>>,
    config: &'a upkeep_config::Config,
    policy: &'a super::feeds::Feeds,
}

struct ProjectRoutes<'a> {
    npm: Option<&'a NpmProvenance<'a>>,
    python: Option<private_python::Index>,
}

impl Routes<'_> {
    fn project(&self, entries: &[Change], cache: &Path) -> Result<ProjectRoutes<'_>, Failure> {
        let python = entries[0].dep.ecosystem == Ecosystem::Python;
        let index = if python && self.config.has_private_feeds("python") {
            Some(private_python::Index::new(
                entries,
                self.entries,
                self.config,
                self.policy,
                cache,
            )?)
        } else {
            None
        };
        Ok(ProjectRoutes {
            npm: if python { None } else { self.npm.as_ref() },
            python: index,
        })
    }
}

fn verify_routes<'a>(
    projects: &Projects<'_>,
    plan: &'a Report,
    routing_config: &'a upkeep_config::Config,
    policy: &'a super::feeds::Feeds,
) -> Result<Routes<'a>, Failure> {
    let needs_proof = routing_config.has_private_feeds("npm")
        || projects
            .values()
            .flatten()
            .any(|change| leaf::selected(change.dep));
    let npm_provenance = if needs_proof
        && projects
            .values()
            .flatten()
            .any(|e| e.dep.ecosystem == Ecosystem::Npm)
    {
        let planned_routes = plan
            .npm_routes_sha256
            .as_deref()
            .ok_or_else(|| fail("plan lacks trusted npm feed evidence"))?;
        let current_routes = super::feeds::npm_routes_identity(routing_config, policy)
            .map_err(|_| fail("cannot verify npm feed routes"))?;
        if planned_routes != current_routes {
            return Err(fail("npm feed routes changed since planning"));
        }
        Some(NpmProvenance::new(routing_config, policy)?)
    } else {
        None
    };
    Ok(Routes {
        entries: &plan.entries,
        npm: npm_provenance,
        config: routing_config,
        policy,
    })
}

fn verify_scanner<'a>(
    plan: &'a Report,
    image: Option<&'a str>,
    projects: &Projects<'_>,
) -> Result<Option<(&'a PlannedScan, &'a str)>, Failure> {
    let scanner = match (&plan.advisory_assessment, image) {
        (Some(scan), Some(image))
            if scan.complete
                && scan.report_sha256.len() == 64
                && scan.report_sha256.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Some((scan, image))
        }
        (Some(_), None) => {
            return Err(fail(
                "advisory preparation requires --scanner-image containing Trivy and its database",
            ));
        }
        (None, None) => None,
        _ => {
            return Err(fail(
                "scanner verification requires a complete advisory plan",
            ));
        }
    };
    if projects
        .values()
        .flatten()
        .any(|c| c.advisories.is_empty() == scanner.is_some())
    {
        return Err(fail("selected changes and advisory evidence disagree"));
    }
    Ok(scanner)
}

fn prepare_projects(
    projects: &Projects<'_>,
    root: &Dir,
    hashes: &BTreeMap<PathBuf, String>,
    (cache, image): (&Path, &str),
    routes: &Routes,
) -> Result<tempfile::TempDir, Failure> {
    let scratch = tempfile::tempdir().map_err(|_| fail("cannot create isolated copy"))?;
    for (manifest, entries) in projects {
        prepare_project(
            (manifest, entries),
            (root, hashes),
            scratch.path(),
            (cache, image),
            &routes.project(entries, cache)?,
        )?;
    }
    Ok(scratch)
}

pub(super) fn publish_patch(
    scratch: &Path,
    output_parent: &Path,
    output_path: &Path,
) -> Result<Vec<u8>, Failure> {
    let patch = Command::new("git")
        .current_dir(scratch)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .args([
            "diff",
            "--no-index",
            "--no-color",
            "--no-prefix",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--",
            "a",
            "b",
        ])
        .output()
        .map_err(|_| fail("cannot render patch"))?;
    if patch.status.code() != Some(1) || patch.stdout.is_empty() {
        return Err(fail("expected a nonempty verified patch"));
    }
    let mut output =
        tempfile::NamedTempFile::new_in(output_parent).map_err(|_| fail("cannot stage patch"))?;
    output
        .write_all(&patch.stdout)
        .map_err(|_| fail("cannot write patch"))?;
    output
        .persist_noclobber(output_path)
        .map_err(|_| fail("cannot publish patch to the requested local path"))?;
    Ok(patch.stdout)
}

fn report_members(projects: Projects<'_>) -> Vec<super::pr_context::Member> {
    projects
        .into_values()
        .flatten()
        .map(|c| {
            let lockfile = c.dep.manifest.with_file_name(match c.dep.ecosystem {
                Ecosystem::Npm => "package-lock.json",
                Ecosystem::Python => "uv.lock",
                Ecosystem::Cargo => "Cargo.lock",
            });
            super::pr_context::Member {
                declaration: c.dep.clone(),
                baseline: c.baseline.into(),
                target: c.target.into(),
                category: c.category.into(),
                release_notes: c.notes.and_then(upkeep_registry::review_link),
                lockfile,
                lockfile_only: c.lock_only,
            }
        })
        .collect()
}

fn file_evidence(
    updates: &[super::pr_context::Member],
    inputs: &BTreeMap<PathBuf, String>,
    scratch: &Path,
    delivery_report: bool,
) -> Result<BTreeMap<PathBuf, super::pr_context::FileEvidence>, Failure> {
    let mut files = BTreeMap::new();
    for m in updates {
        for path in [&m.declaration.manifest, &m.lockfile] {
            if files.contains_key(path) {
                continue;
            }
            let before = inputs
                .get(path)
                .ok_or_else(|| fail("missing preparation input"))?
                .clone();
            let body = fs::read_to_string(scratch.join("b").join(path))
                .map_err(|_| fail("cannot read verified output"))?;
            let after = super::digest_bytes(body.as_bytes());
            let content = (delivery_report && before != after).then_some(body);
            files.insert(
                path.clone(),
                super::pr_context::FileEvidence {
                    before,
                    after,
                    content,
                },
            );
        }
    }
    Ok(files)
}

fn verify_security(
    scratch: &Path,
    projects: &BTreeMap<&Path, Vec<Change<'_>>>,
    plan: &PlannedScan,
    scanner: &str,
) -> Result<super::pr_context::SecurityEvidence, Failure> {
    let scan = |side: &str| {
        let work = scratch.join(side);
        let file =
            tempfile::NamedTempFile::new().map_err(|_| fail("cannot stage scanner report"))?;
        resolver::scan(&work, scanner, file.path())?;
        let inventory = upkeep_managers::inventory(&work, upkeep_managers::ScanOptions::default())
            .map_err(|_| fail("cannot inventory staged scanner inputs"))?;
        let assessed = super::advisories::assess(file.path(), &inventory)
            .map_err(|_| fail("cannot import staged scanner result"))?;
        if !assessed.complete {
            return Err(fail("scanner coverage of staged inputs is incomplete"));
        }
        Ok(assessed)
    };
    let before = scan("a")?;
    let after = scan("b")?;
    let checks = projects
        .values()
        .flatten()
        .map(|change| change.verify_remediation(&before, &after))
        .collect::<Result<_, _>>()?;
    let unresolved_findings = Some(after.unresolved());
    Ok(super::pr_context::SecurityEvidence {
        scanner_image: scanner.to_owned(),
        planning_report_sha256: plan.report_sha256.clone(),
        before_sha256: before.report_sha256,
        after_sha256: after.report_sha256,
        checks,
        unresolved_findings,
    })
}

struct Change<'a> {
    advisories: &'a BTreeSet<String>,
    dep: &'a Dependency,
    feed: Option<&'a str>,
    npm_evidence: Option<&'a NpmEvidence>,
    category: &'a str,
    notes: Option<&'a str>,
    target: &'a str,
    baseline: &'a str,
    lock_only: bool,
}

impl Change<'_> {
    fn verify_remediation(
        &self,
        before: &super::advisories::Assessment,
        after: &super::advisories::Assessment,
    ) -> Result<super::pr_context::Remediation, Failure> {
        let lockfile = self.dep.manifest.with_file_name(match self.dep.ecosystem {
            Ecosystem::Npm => "package-lock.json",
            Ecosystem::Python => "uv.lock",
            Ecosystem::Cargo => "Cargo.lock",
        });
        let expected = before.verified_targets(&lockfile, self.dep, self.baseline, self.target)?;
        if !self
            .advisories
            .iter()
            .all(|id| expected.contains(id.as_str()))
        {
            return Err(fail(
                "fresh baseline scan does not confirm the selected advisory and target",
            ));
        }
        let remaining = after.remaining(&lockfile, &self.dep.name);
        if !remaining.is_disjoint(self.advisories) {
            return Err(fail("a selected advisory persists after resolution"));
        }
        Ok(super::pr_context::Remediation {
            package: self.dep.name.clone(),
            lockfile,
            baseline: self.baseline.to_owned(),
            target: self.target.to_owned(),
            cleared: self.advisories.clone(),
            remaining,
        })
    }
}

fn version_order(
    ecosystem: Ecosystem,
    candidate: &str,
    baseline: &str,
) -> Result<std::cmp::Ordering, Failure> {
    upkeep_core::planning::compare_versions(ecosystem, candidate, baseline)
        .ok_or_else(|| fail("invalid plan version"))
}

fn matches_selection(args: &Args, e: &Entry) -> bool {
    let dep = &e.declaration;
    match &args.update_group {
        Some(group) => e.matched_groups.iter().any(|g| g == group),
        None => {
            args.manifest.as_ref() == Some(&dep.manifest)
                && args.group.as_ref() == Some(&dep.group)
                && args.package.as_ref() == Some(&dep.name)
                && e.target == args.target
        }
    }
}

fn eligible_change(e: &Entry, grouped: bool) -> Result<(&str, &str, bool), Failure> {
    let dep = &e.declaration;
    if e.action != "update_candidate"
        || e.policy.as_deref() != Some("propose")
        || e.matched_groups.len() != usize::from(grouped)
    {
        return Err(fail("selection includes an ambiguous or ineligible update"));
    }
    let target = e.target.as_deref().ok_or_else(|| fail("missing target"))?;
    let baseline = e
        .baseline
        .as_deref()
        .ok_or_else(|| fail("missing baseline"))?;
    let lock_only = match e.footprint.as_deref() {
        Some("lockfile_only") => true,
        Some("manifest_and_lockfile") => false,
        _ => return Err(fail("unsupported edit footprint")),
    };
    if !version_order(dep.ecosystem, target, baseline)?.is_gt() {
        return Err(fail("expected a strictly newer release"));
    }
    Ok((target, baseline, lock_only))
}

fn supersedes(
    previous: &Change<'_>,
    target: &str,
    baseline: &str,
    lock_only: bool,
    grouped: bool,
) -> Result<bool, Failure> {
    if previous.baseline != baseline
        || previous.lock_only != lock_only
        || previous.target == target
        || !grouped
    {
        return Err(fail("ambiguous update plan"));
    }
    Ok(version_order(previous.dep.ecosystem, target, previous.target)?.is_gt())
}

fn select<'a>(args: &Args, entries: &'a [Entry]) -> Result<Projects<'a>, Failure> {
    select_matching(entries, args.update_group.is_some(), |entry| {
        matches_selection(args, entry)
    })
}

fn select_group<'a>(entries: &'a [Entry], group: &str) -> Result<Projects<'a>, Failure> {
    select_matching(entries, true, |entry| {
        entry.matched_groups.iter().any(|name| name == group)
    })
}

fn select_matching<'a>(
    entries: &'a [Entry],
    grouped: bool,
    matches: impl Fn(&Entry) -> bool,
) -> Result<Projects<'a>, Failure> {
    let mut chosen: BTreeMap<&Dependency, Change> = BTreeMap::new();
    for e in entries {
        let dep = &e.declaration;
        if !matches(e) {
            continue;
        }
        let (target, baseline, lock_only) = eligible_change(e, grouped)?;
        if let Some(previous) = chosen.get(dep)
            && !supersedes(previous, target, baseline, lock_only, grouped)?
        {
            continue;
        }
        chosen.insert(
            dep,
            Change {
                advisories: &e.reported_fix_for,
                dep,
                feed: e.feed.as_deref(),
                npm_evidence: e.npm_evidence.as_ref(),
                category: e
                    .category
                    .as_deref()
                    .ok_or_else(|| fail("missing update category"))?,
                notes: e.release_notes.as_deref(),
                target,
                baseline,
                lock_only,
            },
        );
    }
    if chosen.is_empty() {
        return Err(fail("selected change missing from plan"));
    }
    let mut projects = BTreeMap::new();
    for change in chosen.into_values() {
        projects
            .entry(change.dep.manifest.as_path())
            .or_insert_with(Vec::new)
            .push(change);
    }
    Ok(projects)
}

fn other_direct_versions(
    inventory: &upkeep_core::Inventory,
    changes: &[Change],
) -> BTreeMap<Dependency, Vec<String>> {
    let mut versions = BTreeMap::<Dependency, Vec<String>>::new();
    for record in &inventory.resolved {
        for dep in &record.declarations {
            if !changes.iter().any(|c| same_declaration(dep, c.dep)) {
                versions
                    .entry(dep.clone())
                    .or_default()
                    .push(record.version.clone());
            }
        }
    }
    for installed in versions.values_mut() {
        installed.sort();
    }
    versions
}

// Feed credentials stay in the host process; the network-disabled resolver gets only
// a generated, credential-free npm configuration and the operator's seed cache.
struct NpmProvenance<'a> {
    routing: &'a upkeep_config::Config,
    policy: &'a super::feeds::Feeds,
    config: tempfile::NamedTempFile,
    metadata: RefCell<BTreeMap<String, Vec<u8>>>,
}
impl<'a> NpmProvenance<'a> {
    fn new(
        routing: &'a upkeep_config::Config,
        policy: &'a super::feeds::Feeds,
    ) -> Result<Self, Failure> {
        let (default, routes) = routing.npm_resolver_routes();
        let mut config = tempfile::NamedTempFile::new()
            .map_err(|_| fail("cannot stage resolver configuration"))?;
        writeln!(
            config,
            "registry={}/",
            policy.npm_endpoint(default)?.trim_end_matches('/')
        )
        .map_err(|_| fail("cannot stage resolver configuration"))?;
        for (key, alias) in routes {
            if let Some(scope) = key.strip_suffix("/*") {
                writeln!(
                    config,
                    "{scope}:registry={}/",
                    policy.npm_endpoint(alias)?.trim_end_matches('/')
                )
                .map_err(|_| fail("cannot stage resolver configuration"))?;
            } else {
                let effective = key
                    .strip_prefix('@')
                    .and_then(|s| s.split_once('/'))
                    .and_then(|(scope, _)| routes.get(&format!("@{scope}/*")))
                    .map_or(default, String::as_str);
                if alias != effective {
                    return Err(fail(
                        "npm exact-package route cannot be represented by the resolver",
                    ));
                }
            }
        }
        Ok(Self {
            routing,
            policy,
            config,
            metadata: RefCell::new(BTreeMap::new()),
        })
    }
    fn with_metadata<T>(
        &self,
        name: &str,
        f: impl FnOnce(&[u8]) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        if !self.metadata.borrow().contains_key(name) {
            if self.metadata.borrow().len() >= 256 {
                return Err(fail("npm publication evidence exceeds limits"));
            }
            let feed = self
                .routing
                .feed("npm", name)
                .map_err(|_| fail("ambiguous npm feed route"))?;
            let body = self.policy.fetch(feed, "npm", name)?;
            let mut cache = self.metadata.borrow_mut();
            if cache.values().map(Vec::len).sum::<usize>() + body.len() > 32 * 1024 * 1024 {
                return Err(fail("npm publication evidence exceeds limits"));
            }
            cache.insert(name.to_owned(), body);
        }
        let cache = self.metadata.borrow();
        f(cache
            .get(name)
            .ok_or_else(|| fail("missing npm publication evidence"))?)
    }
    fn verify_selected(&self, changes: &[Change<'_>]) -> Result<(), Failure> {
        for change in changes {
            let feed = self
                .routing
                .feed("npm", &change.dep.name)
                .map_err(|_| fail("ambiguous npm feed route"))?;
            let evidence = change
                .npm_evidence
                .ok_or_else(|| fail("plan lacks trusted npm publication evidence"))?;
            if change.feed != Some(feed)
                || super::digest(&self.policy.npm_endpoint(feed)?) != evidence.endpoint_sha256
            {
                return Err(fail("npm feed identity changed since planning"));
            }
            self.with_metadata(&change.dep.name, |body| {
                if super::feeds::npm_publication_identity(&change.dep.name, change.target, body)?
                    != evidence.publication_sha256
                {
                    return Err(fail("npm publication changed since planning"));
                }
                Ok(())
            })?;
        }
        Ok(())
    }
    fn verify_lock(&self, manifest: &str, lock: &str) -> Result<(), Failure> {
        let records = upkeep_registry::npm_provenance::locked_publications(lock.as_bytes())
            .map_err(|_| fail("npm lock contains unverifiable publication"))?;
        upkeep_registry::npm_provenance::verify_dependency_graph(
            &records,
            manifest.as_bytes(),
            lock.as_bytes(),
        )
        .map_err(|_| fail("npm lock dependency graph cannot be verified"))?;
        for record in records {
            self.with_metadata(record.name(), |body| {
                record
                    .verify(body)
                    .map_err(|_| fail("npm lock publication does not match approved feed"))
            })?;
        }
        Ok(())
    }
}

fn prepare_project(
    (manifest, changes): (&Path, &[Change]),
    (root, hashes): (&Dir, &BTreeMap<PathBuf, String>),
    scratch: &Path,
    resolver_inputs: (&Path, &str),
    routes: &ProjectRoutes,
) -> Result<(), Failure> {
    let (filename, lockname, ecosystem) = project_kind(manifest)?;
    let (original, original_lock) =
        verified_inputs((manifest, lockname), root, hashes, routes, changes)?;
    let isolated = tempfile::tempdir().map_err(|_| fail("cannot create isolated project"))?;
    let work = isolated.path();
    let project = ResolverProject {
        work,
        filename,
        lockname,
        ecosystem,
    };
    let seed = transitive::seed(&original, &original_lock, changes, routes.npm)?;
    let (initial, direct) = project.stage(&original, &original_lock, changes, seed.as_ref())?;
    let edited = edit_manifest(&original, &initial, direct, ecosystem)?;
    let dir = project.resolve_changes(&edited, direct, resolver_inputs, routes)?;
    verify_inventory(&initial, &inventory(work)?, direct, ecosystem)?;
    let final_lock = verified_lock(&dir, lockname, routes, &edited)?;
    transitive::verify(seed, &final_lock)?;
    stage_patch(
        scratch,
        manifest,
        lockname,
        (&original, &original_lock),
        (&edited, &final_lock),
    )
}

fn verified_lock(
    dir: &Dir,
    lockname: &str,
    routes: &ProjectRoutes,
    edited: &str,
) -> Result<String, Failure> {
    let final_lock = read(dir, Path::new(lockname))?;
    if let Some(provenance) = routes.npm {
        provenance.verify_lock(edited, &final_lock)?;
    }
    if let Some(index) = &routes.python {
        index.after.verify(edited, &final_lock)?;
    }
    Ok(final_lock)
}

fn project_kind(manifest: &Path) -> Result<(&'static str, &'static str, Ecosystem), Failure> {
    if !manifest
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(fail("invalid manifest path"));
    }
    Ok(match manifest.file_name().and_then(|n| n.to_str()) {
        Some("package.json") => ("package.json", "package-lock.json", Ecosystem::Npm),
        Some("pyproject.toml") => ("pyproject.toml", "uv.lock", Ecosystem::Python),
        _ => return Err(fail("unsupported manifest path")),
    })
}

fn verified_inputs(
    (manifest, lockname): (&Path, &str),
    root: &Dir,
    hashes: &BTreeMap<PathBuf, String>,
    routes: &ProjectRoutes,
    changes: &[Change],
) -> Result<(String, String), Failure> {
    let lockfile = manifest.with_file_name(lockname);
    let sealed = |path: &Path| {
        let bytes = read(root, path)?;
        if hashes.get(path) != Some(&digest(&bytes)) {
            return Err(fail("selected input missing or stale"));
        }
        Ok(bytes)
    };
    let original = sealed(manifest)?;
    let original_lock = sealed(&lockfile)?;
    if let Some(index) = &routes.python {
        index.before.verify(&original, &original_lock)?;
    }
    if let Some(provenance) = routes.npm {
        provenance.verify_lock(&original, &original_lock)?;
        provenance.verify_selected(changes)?;
    }
    Ok((original, original_lock))
}

fn stage_input(work: &Path, name: &str, body: &str) -> Result<(), Failure> {
    fs::write(work.join(name), body).map_err(|_| fail("cannot stage resolver input"))
}

fn inventory(work: &Path) -> Result<upkeep_core::Inventory, Failure> {
    upkeep_managers::inventory(work, upkeep_managers::ScanOptions::default())
        .map_err(|_| fail("cannot verify resolved inventory"))
}

fn edit_manifest(
    original: &str,
    initial: &upkeep_core::Inventory,
    changes: &[Change],
    ecosystem: Ecosystem,
) -> Result<String, Failure> {
    let mut edited = original.to_owned();
    for change in changes {
        let dep = change.dep;
        verify_baseline(initial, change, ecosystem)?;
        if !change.lock_only {
            edited = update_pin(&edited, dep, change.baseline, change.target)
                .map_err(|e| Failure::new(5, e.to_string()))?;
        }
    }
    Ok(edited)
}

fn verify_baseline(
    initial: &upkeep_core::Inventory,
    change: &Change,
    ecosystem: Ecosystem,
) -> Result<(), Failure> {
    let dep = change.dep;
    let matching: Vec<_> = initial
        .resolved
        .iter()
        .filter(|r| {
            r.declarations.iter().any(|d| {
                d.name == dep.name
                    && d.group == dep.group
                    && d.requirement == dep.requirement
                    && d.constraint == dep.constraint
            })
        })
        .collect();
    if dep.ecosystem != ecosystem
        || !initial.complete()
        || matching.len() != 1
        || super::advisories::version(ecosystem, &matching[0].version)?
            != super::advisories::version(ecosystem, change.baseline)?
    {
        return Err(fail("declaration or resolved baseline differs from plan"));
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ResolverProject<'a> {
    work: &'a Path,
    filename: &'a str,
    lockname: &'a str,
    ecosystem: Ecosystem,
}
impl ResolverProject<'_> {
    fn stage<'a>(
        self,
        original: &str,
        lock: &str,
        changes: &'a [Change<'a>],
        seed: Option<&serde_json::Value>,
    ) -> Result<(upkeep_core::Inventory, &'a [Change<'a>]), Failure> {
        stage_input(self.work, self.filename, original)?;
        stage_input(self.work, self.lockname, lock)?;
        let initial = inventory(self.work)?;
        if let Some(tree) = seed {
            stage_input(self.work, self.lockname, &tree.to_string())?;
            // The seeded lock already contains the only selected leaf. npm must
            // accept it as-is without temporarily pinning a direct dependency.
            return Ok((initial, &[]));
        }
        Ok((initial, changes))
    }

    fn resolve_changes(
        self,
        edited: &str,
        changes: &[Change],
        resolver_inputs: (&Path, &str),
        routes: &ProjectRoutes,
    ) -> Result<Dir, Failure> {
        let Self {
            work,
            filename,
            ecosystem,
            ..
        } = self;
        let ranges: Vec<_> = changes.iter().filter(|c| c.lock_only).collect();
        let provisional = self.constrain_ranges(edited, &ranges)?;
        stage_input(work, filename, &provisional)?;
        let resolve = || {
            resolver::resolve(
                work,
                (
                    routes
                        .python
                        .as_ref()
                        .map_or(resolver_inputs.0, |p| p.cache.as_path()),
                    resolver_inputs.1,
                ),
                ecosystem,
                routes.npm.map(|p| p.config.path()),
                routes.python.as_ref().map(|p| p.endpoint.as_str()),
            )
        };
        resolve()?;
        let dir = Dir::open_ambient_dir(work, ambient_authority())
            .map_err(|_| fail("cannot validate resolver output"))?;
        if read(&dir, Path::new(filename))? != provisional {
            return Err(fail("resolver changed manifest unexpectedly"));
        }
        if !ranges.is_empty() {
            self.restore_ranges(&dir, edited, ranges)?;
            resolve()?;
        }
        self.verify_output(&dir, edited)?;
        Ok(dir)
    }

    fn constrain_ranges(self, edited: &str, ranges: &[&Change]) -> Result<String, Failure> {
        let mut provisional = edited.to_owned();
        for change in ranges {
            provisional = match self.ecosystem {
                Ecosystem::Npm => constrain_npm(&provisional, change.dep, change.target),
                Ecosystem::Python => constrain_python(&provisional, change.dep, change.target),
                Ecosystem::Cargo => Err(upkeep_edit::EditError::Invalid),
            }
            .map_err(|e| Failure::new(5, e.to_string()))?;
        }
        Ok(provisional)
    }

    fn restore_ranges(self, dir: &Dir, edited: &str, ranges: Vec<&Change>) -> Result<(), Failure> {
        let mut lock = read(dir, Path::new(self.lockname))?;
        for change in ranges
            .into_iter()
            .filter(|_| self.ecosystem == Ecosystem::Npm)
        {
            lock = restore_npm_range(&lock, change.dep, change.target)
                .map_err(|e| Failure::new(5, e.to_string()))?;
        }
        stage_input(self.work, self.filename, edited)?;
        stage_input(self.work, self.lockname, &lock)?;
        Ok(())
    }

    fn verify_output(self, dir: &Dir, edited: &str) -> Result<(), Failure> {
        if read(dir, Path::new(self.filename))? != edited
            || fs::read_dir(self.work)
                .map_err(|_| fail("cannot verify isolated files"))?
                .count()
                != 2
        {
            return Err(fail("unexpected resolver output"));
        }
        Ok(())
    }
}

fn verify_inventory(
    initial: &upkeep_core::Inventory,
    final_state: &upkeep_core::Inventory,
    changes: &[Change],
    ecosystem: Ecosystem,
) -> Result<(), Failure> {
    if !final_state.complete()
        || !changes.iter().all(|c| {
            let matching: Vec<_> = final_state
                .resolved
                .iter()
                .filter(|r| r.declarations.iter().any(|d| same_declaration(d, c.dep)))
                .collect();
            matching.len() == 1
                && super::advisories::version(ecosystem, &matching[0].version).ok()
                    == super::advisories::version(ecosystem, c.target).ok()
                && super::advisories::version(ecosystem, c.target).is_ok()
        })
    {
        return Err(fail("resolver did not produce every planned version"));
    }
    if other_direct_versions(initial, changes) != other_direct_versions(final_state, changes) {
        return Err(fail("resolver changed an unselected direct dependency"));
    }
    Ok(())
}

fn stage_patch(
    scratch: &Path,
    manifest: &Path,
    lockname: &str,
    before: (&str, &str),
    after: (&str, &str),
) -> Result<(), Failure> {
    for (side, manifest_data, lock_data) in [("a", before.0, before.1), ("b", after.0, after.1)] {
        let path = scratch.join(side).join(manifest);
        let parent = path.parent().ok_or_else(|| fail("invalid manifest path"))?;
        fs::create_dir_all(parent)
            .and_then(|()| fs::write(&path, manifest_data))
            .and_then(|()| fs::write(parent.join(lockname), lock_data))
            .map_err(|_| fail("cannot stage verified patch"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::unwrap_used)]
    fn security_gate_checks_the_claimed_fix_and_rejects_persisting_advisories() {
        use serde_json::json;
        let root = tempfile::tempdir().unwrap();
        let dep = Dependency {
            manifest: "package.json".into(),
            group: "dependencies".into(),
            name: "widget".into(),
            ecosystem: Ecosystem::Npm,
            requirement: "1.0.0".into(),
            constraint: Some("1.0.0".into()),
        };
        let scan = |installed: &str, advisories: &[(&str, &str)]| {
            fs::write(
                root.path().join("package.json"),
                json!({"dependencies":{"widget":installed}}).to_string(),
            )
            .unwrap();
            fs::write(root.path().join("package-lock.json"), json!({"lockfileVersion":3,"packages":{"":{"dependencies":{"widget":installed}},"node_modules/widget":{"version":installed}}}).to_string()).unwrap();
            let report = root.path().join("trivy.json");
            let findings: Vec<_> = advisories.iter().map(|(id,fix)| json!({"PkgName":"widget","InstalledVersion":installed,"Severity":"HIGH","VulnerabilityID":id,"FixedVersion":fix})).collect();
            fs::write(&report,json!({"SchemaVersion":2,"ArtifactType":"filesystem","Results":[{"Class":"lang-pkgs","Type":"npm","Target":"package-lock.json","Packages":[{"Name":"widget","Version":installed}],"Vulnerabilities":findings}]}).to_string()).unwrap();
            let inventory =
                upkeep_managers::inventory(root.path(), upkeep_managers::ScanOptions::default())
                    .unwrap();
            let assessment = crate::advisories::assess(&report, &inventory).ok().unwrap();
            assert!(assessment.complete);
            assessment
        };
        let ids = BTreeSet::from([String::from("TEST-1")]);
        let change = Change {
            advisories: &ids,
            dep: &dep,
            feed: None,
            npm_evidence: None,
            baseline: "1.0.0",
            target: "1.0.1",
            category: "patch",
            notes: None,
            lock_only: false,
        };
        let before = scan("1.0.0", &[("TEST-1", "1.0.1"), ("TEST-2", "2.0.0")]);
        let after = scan("1.0.1", &[("TEST-2", "2.0.0")]);
        let verified = change.verify_remediation(&before, &after).ok().unwrap();
        assert_eq!(verified.cleared, ids);
        assert_eq!(verified.remaining, BTreeSet::from([String::from("TEST-2")]));
        let persistent = scan("1.0.1", &[("TEST-1", "1.0.2")]);
        assert!(
            change
                .verify_remediation(&before, &persistent)
                .err()
                .unwrap()
                .message
                .contains("persists")
        );
        let stale = scan("1.0.0", &[("TEST-1", "1.0.2")]);
        assert!(
            change
                .verify_remediation(&stale, &after)
                .err()
                .unwrap()
                .message
                .contains("baseline")
        );
    }
    #[test]
    fn npm_scope_config_uses_approved_endpoints_and_refuses_exact_overrides()
    -> Result<(), Box<dyn std::error::Error>> {
        let checkout = tempfile::tempdir()?;
        let policy_file = tempfile::NamedTempFile::new()?;
        fs::write(
            policy_file.path(),
            r#"{"feeds":{"internal":{"ecosystem":"npm","endpoint":"https://private.example/registry","authorization_env":"PRIVATE_TOKEN"}}}"#,
        )?;
        let policy = super::super::feeds::Feeds::load(Some(policy_file.path()), checkout.path())
            .map_err(|_| "invalid policy")?;
        let config = upkeep_config::Config::parse(
            "version: 1\nfeeds:\n  npm:\n    packages:\n      '@team/*': internal\n",
        )?;
        let staged = NpmProvenance::new(&config, &policy).map_err(|_| "invalid resolver routes")?;
        let npmrc = fs::read_to_string(staged.config.path())?;
        assert!(npmrc.contains("registry=https://registry.npmjs.org/"));
        assert!(npmrc.contains("@team:registry=https://private.example/registry/"));
        assert!(!npmrc.contains("PRIVATE_TOKEN"));
        let exact = upkeep_config::Config::parse(
            "version: 1\nfeeds:\n  npm:\n    packages:\n      widget: internal\n",
        )?;
        assert!(NpmProvenance::new(&exact, &policy).is_err());
        Ok(())
    }

    #[test]
    fn staged_patch_never_replaces_an_existing_file() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        for (dir, bytes) in [("a", "old"), ("b", "new")] {
            fs::create_dir(temp.path().join(dir))?;
            fs::write(temp.path().join(dir).join("package.json"), bytes)?;
        }
        let output = temp.path().join("change.patch");
        fs::write(&output, "keep")?;
        assert!(
            matches!(publish_patch(temp.path(),temp.path(),&output),Err(error) if error.message.contains("cannot publish patch"))
        );
        assert_eq!(fs::read_to_string(output)?, "keep");
        Ok(())
    }
}
