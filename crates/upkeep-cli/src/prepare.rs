//! Consume a bound plan and emit a patch only after isolated resolution succeeds.
use super::{Failure, plan::revision, resolver};
use cap_std::{ambient_authority, fs::Dir};
use clap::Args as ClapArgs;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::Command,
};
use upkeep_core::{Dependency, Ecosystem};
use upkeep_edit::{constrain_npm, restore_npm_range, update_pin};

#[derive(ClapArgs)]
pub(super) struct Args {
    /// Repository checkout used to generate the plan.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Saved JSON report from upkeep plan.
    #[arg(long)]
    plan: PathBuf,
    /// Repository-relative manifest path in the selected entry.
    #[arg(long)]
    manifest: PathBuf,
    /// Declaration group, for example dependencies or project.
    #[arg(long)]
    group: String,
    /// Normalized package name.
    #[arg(long)]
    package: String,
    /// Exact proposed release.
    #[arg(long)]
    target: String,
    /// Local Docker image ID containing the trusted package manager.
    #[arg(long)]
    resolver_image: String,
    /// Operator-provided offline resolver cache outside the checkout.
    #[arg(long)]
    resolver_cache: PathBuf,
    /// New patch file. Existing paths are refused.
    #[arg(long)]
    output: PathBuf,
}
#[derive(Deserialize)]
struct Report {
    schema_version: u32,
    complete: bool,
    base_revision: Option<String>,
    input_sha256: BTreeMap<PathBuf, String>,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    declaration: Dependency,
    action: String,
    policy: Option<String>,
    target: Option<String>,
    baseline: Option<String>,
    footprint: Option<String>,
    matched_groups: Vec<String>,
}

fn fail(message: &str) -> Failure {
    Failure::new(5, message)
}
fn read(root: &Dir, path: &Path) -> Result<String, Failure> {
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
fn digest(data: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, data.as_bytes())
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}
fn read_plan(path: &Path) -> Result<Report, Failure> {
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
    if config.is_some() {
        return Err(fail(
            "prepare consumes the policy decision in the selected plan",
        ));
    }
    let plan = read_plan(&args.plan)?;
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
    let output_parent = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|_| fail("patch output directory must exist"))?;
    if output_parent.starts_with(&checkout) || args.output.exists() {
        return Err(fail("choose a new patch path outside the checkout"));
    }
    let cache = args
        .resolver_cache
        .canonicalize()
        .map_err(|_| fail("offline resolver cache missing"))?;
    if cache.starts_with(&checkout) || !cache.is_dir() {
        return Err(fail("use a trusted cache outside the checkout"));
    }
    let mut matches = plan.entries.iter().filter(|e| {
        e.declaration.manifest == args.manifest
            && e.declaration.name == args.package
            && e.declaration.group == args.group
            && e.target.as_deref() == Some(&args.target)
    });
    let entry = matches
        .next()
        .ok_or_else(|| fail("selected change missing from plan"))?;
    if matches.next().is_some()
        || entry.action != "update_candidate"
        || entry.policy.as_deref() != Some("propose")
        || !entry.matched_groups.is_empty()
    {
        return Err(fail("select one individually proposed update"));
    }
    let dep = &entry.declaration;
    if !args
        .manifest
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(fail("invalid manifest path"));
    }
    let (filename, lockname) = match dep.ecosystem {
        Ecosystem::Npm => ("package.json", "package-lock.json"),
        Ecosystem::Python => ("pyproject.toml", "uv.lock"),
    };
    if args.manifest.file_name().is_none_or(|n| n != filename) {
        return Err(fail("unsupported manifest path"));
    }
    let lockfile = args.manifest.with_file_name(lockname);
    let root = Dir::open_ambient_dir(&checkout, ambient_authority())
        .map_err(|_| fail("cannot open checkout"))?;
    // Recheck every recorded input, including those outside this manifest's project.
    for (path, hash) in &plan.input_sha256 {
        if !path.components().all(|c| matches!(c, Component::Normal(_)))
            || digest(&read(&root, path)?) != *hash
        {
            return Err(fail("plan input changed"));
        }
    }
    let sealed = |path: &Path| -> Result<String, Failure> {
        let bytes = read(&root, path)?;
        if plan.input_sha256.get(path) != Some(&digest(&bytes)) {
            return Err(fail("selected input missing or stale"));
        }
        Ok(bytes)
    };
    let original = sealed(&args.manifest)?;
    let original_lock = sealed(&lockfile)?;
    let baseline = entry
        .baseline
        .as_deref()
        .ok_or_else(|| fail("missing baseline"))?;
    let lock_only = match entry.footprint.as_deref() {
        Some("lockfile_only") => true,
        Some("manifest_and_lockfile") => false,
        _ => return Err(fail("unsupported edit footprint")),
    };
    let edited = if lock_only {
        original.clone()
    } else {
        update_pin(&original, dep, baseline, &args.target)
            .map_err(|e| Failure::new(5, e.to_string()))?
    };
    let scratch = tempfile::tempdir().map_err(|_| fail("cannot create isolated copy"))?;
    let source = scratch.path().join("a");
    let destination = scratch.path().join("b");
    let relative = args
        .manifest
        .parent()
        .ok_or_else(|| fail("invalid manifest path"))?;
    let work = destination.join(relative);
    for dir in [&source.join(relative), &work] {
        fs::create_dir_all(dir).map_err(|_| fail("cannot stage isolated files"))?;
    }
    for (path, body) in [(&args.manifest, &original), (&lockfile, &original_lock)] {
        fs::write(source.join(path), body).map_err(|_| fail("cannot stage originals"))?;
    }
    let provisional = if lock_only && dep.ecosystem == Ecosystem::Npm {
        constrain_npm(&edited, dep, &args.target).map_err(|e| Failure::new(5, e.to_string()))?
    } else {
        edited.clone()
    };
    fs::write(work.join(filename), &provisional)
        .and_then(|()| fs::write(work.join(lockname), &original_lock))
        .map_err(|_| fail("cannot stage resolver input"))?;
    let targets = [(dep.name.clone(), args.target.clone())];
    resolver::resolve(&work, &cache, &args.resolver_image, dep.ecosystem, &targets)?;
    let isolated = Dir::open_ambient_dir(&work, ambient_authority())
        .map_err(|_| fail("cannot validate resolver output"))?;
    if read(&isolated, Path::new(filename))? != provisional {
        return Err(fail("resolver changed manifest unexpectedly"));
    }
    if provisional != edited {
        let lock = read(&isolated, Path::new(lockname))?;
        let lock = restore_npm_range(&lock, dep, &args.target)
            .map_err(|e| Failure::new(5, e.to_string()))?;
        fs::write(work.join(filename), &edited)
            .and_then(|()| fs::write(work.join(lockname), lock))
            .map_err(|_| fail("cannot restore declaration ranges"))?;
        resolver::resolve(&work, &cache, &args.resolver_image, dep.ecosystem, &targets)?;
    }
    if read(&isolated, Path::new(filename))? != edited
        || fs::read_dir(&work)
            .map_err(|_| fail("cannot verify isolated files"))?
            .count()
            != 2
    {
        return Err(fail("unexpected resolver output"));
    }
    let inventory = upkeep_managers::inventory(&work, upkeep_managers::ScanOptions::default())
        .map_err(|_| fail("cannot verify resolved inventory"))?;
    if !inventory.complete()
        || !inventory.resolved.iter().any(|r| {
            r.name == dep.name
                && r.version == args.target
                && r.declarations.iter().any(|d| d.group == dep.group)
        })
    {
        return Err(fail("resolver did not produce the planned version"));
    }
    if revision(&checkout) != plan.base_revision
        || sealed(&args.manifest)? != original
        || sealed(&lockfile)? != original_lock
    {
        return Err(fail("checkout changed during preparation"));
    }
    let patch = Command::new("git")
        .current_dir(scratch.path())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .args([
            "diff",
            "--no-index",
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
        .persist_noclobber(args.output)
        .map_err(|_| fail("cannot publish patch to the requested local path"))?;
    Ok(())
}
