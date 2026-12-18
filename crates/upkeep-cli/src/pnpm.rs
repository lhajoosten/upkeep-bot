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
    /// Update the same-importer React and React DOM exact pins together.
    #[arg(long, conflicts_with = "lockfile_only")]
    react_group: bool,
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
    let selected = select_updates(&report, &args)?;
    let (_, updated) = changed_owner(&args, &report, &selected)?;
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

fn select_updates<'a>(
    report: &'a upkeep_managers::PnpmInventory,
    args: &Edit,
) -> Result<Vec<&'a upkeep_managers::PnpmDependency>, Failure> {
    let dep = select(report, args)?;
    let partner = match dep.name.as_str() {
        "react" => "react-dom",
        "react-dom" => "react",
        _ => "",
    };
    let paired: Vec<_> = report
        .dependencies
        .iter()
        .filter(|other| other.name == partner && shares_react_owner(report, dep, other))
        .collect();
    if paired.is_empty() && !args.react_group {
        return Ok(vec![dep]);
    }
    let [other] = paired.as_slice() else {
        return Err(Failure::new(
            5,
            "React group requires exactly two direct pins",
        ));
    };
    if !args.react_group
        || args.package != "react"
        || args.lockfile_only
        || !matching_react_pins(dep, other, &args.from)
    {
        return Err(Failure::new(
            5,
            "React and React DOM must update together from matching exact pins",
        ));
    }
    Ok(vec![dep, *other])
}

fn shares_react_owner(
    report: &upkeep_managers::PnpmInventory,
    dep: &upkeep_managers::PnpmDependency,
    partner: &upkeep_managers::PnpmDependency,
) -> bool {
    dep.manifest == partner.manifest
        || (dep.catalog.is_some()
            && report.dependencies.iter().any(|consumer| {
                consumer.name == dep.name
                    && consumer.catalog == dep.catalog
                    && consumer.manifest == partner.manifest
            }))
}

fn matching_react_pins(
    dep: &upkeep_managers::PnpmDependency,
    other: &upkeep_managers::PnpmDependency,
    from: &str,
) -> bool {
    dep.catalog.is_none()
        && other.catalog.is_none()
        && other.workspace.is_none()
        && other.group == dep.group
        && other.version == from
        && other.constraint == from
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
    selected: &[&'a upkeep_managers::PnpmDependency],
) -> Result<(&'a str, String), Failure> {
    let dep = selected[0];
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
    let mut updated = source;
    for dep in selected {
        updated = edit_pin(args, dep, &updated)?;
    }
    Ok((file, updated))
}

fn edit_pin(
    args: &Edit,
    dep: &upkeep_managers::PnpmDependency,
    source: &str,
) -> Result<String, Failure> {
    match &dep.catalog {
        Some(name) => {
            upkeep_edit::update_catalog_pin(source, name, &dep.name, &args.from, &args.to)
        }
        None => upkeep_edit::update_pin(
            source,
            &Dependency {
                manifest: dep.manifest.clone().into(),
                group: dep.group.clone(),
                name: dep.name.clone(),
                ecosystem: Ecosystem::Npm,
                requirement: dep.requirement.clone(),
                constraint: Some(dep.constraint.clone()),
            },
            &args.from,
            &args.to,
        ),
    }
    .map_err(|error| Failure::new(5, error.to_string()))
}
