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
    /// Caller-defined name for a same-version dependency group.
    #[arg(long, conflicts_with = "lockfile_only", requires = "with_package")]
    update_group: Option<String>,
    /// Additional direct package at the same locked version in the importer and section.
    #[arg(long, requires = "update_group")]
    with_package: Vec<String>,
}

fn load(path: &Path) -> Result<upkeep_managers::PnpmInventory, Failure> {
    upkeep_managers::pnpm_inventory(path).map_err(|error| Failure::new(4, error.to_string()))
}

#[derive(clap::Args)]
pub(super) struct Inventory {
    /// Directory containing pnpm-workspace.yaml and pnpm-lock.yaml.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Validate registry and toolchain inputs for preparation.
    #[arg(long)]
    preparation: bool,
    /// Exact selected resolver version for preparation validation.
    #[arg(long, requires = "preparation")]
    resolver_version: Option<String>,
    /// Return configured group membership instead of inventory.
    #[arg(long, conflicts_with = "preparation")]
    groups: bool,
    /// Workspace directory relative to the repository when listing groups.
    #[arg(long, default_value = ".", requires = "groups")]
    workspace: PathBuf,
}

pub(super) fn inventory_or_groups(args: Inventory, config: Option<&Path>) -> Result<(), Failure> {
    if args.groups {
        return groups(&args.path, &args.workspace, config);
    }
    let report = load(&args.path)?;
    if args.preparation {
        workspace::check_preparation(&args.path, &report, args.resolver_version.as_deref())?;
    }
    serde_json::to_writer_pretty(io::stdout().lock(), &report)
        .map_err(|_| Failure::new(5, "cannot write pnpm inventory"))
}

/// pnpm 12.30 introduced a runner-controlled override for all skill directories.
pub(super) fn supports_skill_control(version: &str) -> bool {
    node_semver::Version::parse(version)
        .is_ok_and(|parsed| parsed.major > 12 || (parsed.major == 12 && parsed.minor >= 30))
}

pub(super) fn groups(
    repository: &Path,
    workspace: &Path,
    config: Option<&Path>,
) -> Result<(), Failure> {
    let root = repository
        .canonicalize()
        .map_err(|_| Failure::new(5, "cannot access pnpm repository"))?;
    let workspace = if workspace == Path::new(".") {
        Path::new("")
    } else {
        workspace
    };
    if !workspace
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(Failure::new(5, "invalid pnpm workspace path"));
    }
    let project = root.join(workspace);
    if project.canonicalize().ok().as_deref() != Some(&project) {
        return Err(Failure::new(5, "pnpm workspace must not follow symlinks"));
    }
    let default = root.join("upkeep.yaml");
    let (config, _) = super::config_snapshot(config.unwrap_or(&default), config.is_none())?;
    let inventory = load(&project)?;
    let mut groups = std::collections::BTreeMap::<String, Vec<serde_json::Value>>::new();
    for dep in &inventory.dependencies {
        let manifest = workspace
            .join(&dep.manifest)
            .to_string_lossy()
            .replace('\\', "/");
        let names = config.update_groups("npm", &dep.name, &manifest);
        if names.len() > 1 {
            return Err(Failure::new(5, "ambiguous pnpm update group"));
        }
        if let Some(name) = names.first() {
            groups
                .entry((*name).to_owned())
                .or_default()
                .push(serde_json::json!({"manifest":manifest,"group":dep.group,"name":dep.name}));
        }
    }
    serde_json::to_writer_pretty(io::stdout().lock(), &groups)
        .map_err(|_| Failure::new(5, "cannot write pnpm group membership"))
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
    if args.update_group.is_none() {
        return Ok(vec![select(report, args)?]);
    }
    let mut names = std::collections::BTreeSet::from([args.package.as_str()]);
    for name in &args.with_package {
        if !names.insert(name) {
            return Err(Failure::new(5, "duplicate pnpm group member"));
        }
    }
    if names.len() < 2
        || names.len() > 32
        || !valid_group_name(args.update_group.as_deref().unwrap_or_default())
    {
        return Err(Failure::new(5, "invalid pnpm group name or size"));
    }
    names
        .into_iter()
        .map(|name| group_member(report, args, name))
        .collect()
}

fn group_member<'a>(
    report: &'a upkeep_managers::PnpmInventory,
    args: &Edit,
    name: &str,
) -> Result<&'a upkeep_managers::PnpmDependency, Failure> {
    let mut matches = report
        .dependencies
        .iter()
        .filter(|dep| dep.manifest == args.manifest && dep.group == args.group && dep.name == name);
    let dep = matches
        .next()
        .ok_or_else(|| Failure::new(5, "missing pnpm group member"))?;
    if matches.next().is_some()
        || dep.catalog.is_some()
        || dep.workspace.is_some()
        || dep.version != args.from
    {
        return Err(Failure::new(
            5,
            "pnpm group requires matching locked direct registry versions",
        ));
    }
    if dep.constraint != dep.version {
        validate_range(dep, args)?;
    }
    Ok(dep)
}

fn valid_group_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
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
    let mut updated = source;
    for dep in selected.iter().filter(|dep| dep.constraint == dep.version) {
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
