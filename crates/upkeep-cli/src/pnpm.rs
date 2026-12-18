//! Inventory, edit and prepare pnpm workspaces without running project scripts.
mod notes;
mod workspace;
use super::{Failure, digest_bytes, prepare};
use cap_std::fs::Dir;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use upkeep_core::{Dependency, Ecosystem};
pub(super) use workspace::{Prepare, delivery_paths, prepare_workspace, verify_delivery};

#[derive(clap::Args)]
pub(super) struct Edit {
    /// Directory containing the pnpm workspace files.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Workspace-relative path to the consuming package.json.
    #[arg(long)]
    manifest: String,
    /// Dependency section in that manifest.
    #[arg(long, default_value = "dependencies")]
    group: String,
    /// Registry package name.
    #[arg(long)]
    package: String,
    /// Exact current locked version.
    #[arg(long)]
    from: String,
    /// Approved newer exact version.
    #[arg(long)]
    to: String,
    /// Update a compatible direct range without changing the manifest.
    #[arg(long)]
    lockfile_only: bool,
}

fn load(path: &Path) -> Result<upkeep_managers::PnpmInventory, Failure> {
    upkeep_managers::pnpm_inventory(path).map_err(|error| Failure::new(4, error.to_string()))
}

pub(super) fn inventory(path: &Path, preparation: bool) -> Result<(), Failure> {
    let report = load(path)?;
    if preparation {
        workspace::check_preparation(path, &report)?;
    }
    serde_json::to_writer_pretty(io::stdout().lock(), &report)
        .map_err(|_| Failure::new(5, "cannot write pnpm inventory"))
}

pub(super) fn edit(args: Edit) -> Result<(), Failure> {
    let report = load(&args.path)?;
    let dep = select(&report, &args)?;
    let (_, updated) = changed_owner(&args, &report, dep)?;
    io::stdout()
        .lock()
        .write_all(updated.as_bytes())
        .map_err(|_| Failure::new(5, "cannot write pnpm edit"))
}

fn select<'a>(
    report: &'a upkeep_managers::PnpmInventory,
    args: &Edit,
) -> Result<&'a upkeep_managers::PnpmDependency, Failure> {
    let mut matched = report
        .dependencies
        .iter()
        .filter(|d| d.manifest == args.manifest && d.group == args.group && d.name == args.package);
    let dep = matched
        .next()
        .ok_or_else(|| Failure::new(5, "no matching workspace dependency"))?;
    if matched.next().is_some() || dep.workspace.is_some() {
        return Err(Failure::new(
            5,
            "expected one registry dependency, not a local link",
        ));
    }
    if dep.version != args.from || (!args.lockfile_only && dep.constraint != args.from) {
        return Err(Failure::new(
            5,
            "expected the exact current declaration and locked version",
        ));
    }
    if args.lockfile_only {
        validate_range(dep, args)?;
    }
    Ok(dep)
}

fn validate_range(dep: &upkeep_managers::PnpmDependency, args: &Edit) -> Result<(), Failure> {
    let range = node_semver::Range::parse(&dep.constraint)
        .map_err(|_| Failure::new(5, "invalid pnpm range"))?;
    let from = node_semver::Version::parse(&args.from)
        .map_err(|_| Failure::new(5, "invalid pnpm baseline"))?;
    let target = node_semver::Version::parse(&args.to)
        .map_err(|_| Failure::new(5, "invalid pnpm target"))?;
    if dep.catalog.is_some()
        || dep.constraint == args.from
        || target <= from
        || !target.satisfies(&range)
    {
        return Err(Failure::new(
            5,
            "expected a compatible direct pnpm range update",
        ));
    }
    Ok(())
}

fn changed_owner<'a>(
    args: &Edit,
    report: &upkeep_managers::PnpmInventory,
    dep: &'a upkeep_managers::PnpmDependency,
) -> Result<(&'a str, String), Failure> {
    let file = if dep.catalog.is_some() {
        "pnpm-workspace.yaml"
    } else {
        &dep.manifest
    };
    let root = Dir::open_ambient_dir(&args.path, cap_std::ambient_authority())
        .map_err(|_| Failure::new(5, "cannot open pnpm workspace"))?;
    let source = prepare::read(&root, Path::new(file))?;
    if report.input_sha256.get(file) != Some(&digest_bytes(source.as_bytes())) {
        return Err(Failure::new(5, "workspace changed during preparation"));
    }
    if args.lockfile_only {
        return Ok((file, source));
    }
    let updated = match &dep.catalog {
        Some(name) => {
            upkeep_edit::update_catalog_pin(&source, name, &args.package, &args.from, &args.to)
        }
        None => upkeep_edit::update_pin(
            &source,
            &Dependency {
                manifest: args.manifest.clone().into(),
                group: args.group.clone(),
                name: args.package.clone(),
                ecosystem: Ecosystem::Npm,
                requirement: dep.requirement.clone(),
                constraint: Some(dep.constraint.clone()),
            },
            &args.from,
            &args.to,
        ),
    }
    .map_err(|error| Failure::new(5, error.to_string()))?;
    Ok((file, updated))
}
