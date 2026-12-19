//! Prepare a single workspace pin. The resolver can export only pnpm-lock.yaml.
use super::{Edit, changed_owner, load, select_updates};
use crate::{
    Failure, delivery_files, digest,
    plan::revision,
    pr_context::{self, FileEvidence, Member, Prepared},
    prepare, resolver,
};
use cap_std::{ambient_authority, fs::Dir};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};
use upkeep_core::{Dependency, Ecosystem, planning::npm_update};
use upkeep_managers::{PnpmDependency, PnpmInventory};

const LOCK: &str = "pnpm-lock.yaml";
const WORKSPACE: &str = "pnpm-workspace.yaml";

#[derive(clap::Args)]
pub(crate) struct Prepare {
    #[command(flatten)]
    edit: Edit,
    #[command(flatten)]
    notes: super::notes::Options,
    /// Workspace root relative to the repository (omit for a root project).
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    /// Unmodified output of pnpm-inventory for the reviewed workspace.
    #[arg(long)]
    inventory: PathBuf,
    /// Full reviewed Git commit ID.
    #[arg(long)]
    base: String,
    /// Local immutable Linux Docker image ID containing the pinned pnpm version.
    #[arg(long)]
    resolver_image: String,
    /// Exact resolver tool version when the root manifest does not declare packageManager.
    #[arg(long)]
    resolver_version: Option<String>,
    /// External seed directory with store/ and cache/ from pnpm store add.
    #[arg(long)]
    resolver_cache: PathBuf,
    /// New patch file outside the repository. The preparation report goes to stdout.
    #[arg(long)]
    output: PathBuf,
}

fn fail(message: &str) -> Failure {
    Failure::new(5, message)
}

pub(crate) fn prepare_workspace(mut args: Prepare) -> Result<(), Failure> {
    let checkout = args
        .edit
        .path
        .canonicalize()
        .map_err(|_| fail("cannot access workspace"))?;
    if args.workspace == Path::new(".") {
        args.workspace = PathBuf::new();
    }
    if !args
        .workspace
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Err(fail("require a repository-relative pnpm workspace"));
    }
    let project = checkout.join(&args.workspace);
    if project.canonicalize().ok().as_deref() != Some(&project) {
        return Err(fail("pnpm workspace must not follow symlinks"));
    }
    args.edit.path = project;
    let (parent, output, cache) =
        prepare::preparation_paths(&args.output, &args.resolver_cache, &checkout)?;
    let before = args.reviewed(&checkout)?;
    let temp = tempfile::tempdir().map_err(|_| fail("cannot stage pnpm workspace"))?;
    let mut report = resolve(&args, &before, &checkout, &cache, temp.path())?;
    if args.reviewed(&checkout)?.input_sha256 != before.input_sha256 {
        return Err(fail("workspace changed during preparation"));
    }
    let patch = prepare::publish_patch(temp.path(), &parent, &output)?;
    report.patch_sha256 = crate::digest_bytes(&patch);
    serde_json::to_writer_pretty(io::stdout().lock(), &report)
        .map_err(|_| fail("cannot write pnpm preparation evidence"))
}

impl Prepare {
    fn reviewed(&self, checkout: &Path) -> Result<PnpmInventory, Failure> {
        if revision(checkout).as_deref() != Some(&self.base) {
            return Err(fail("pnpm preparation requires the reviewed Git revision"));
        }
        let inventory = load(&self.edit.path)?;
        let bytes = serde_json::to_vec_pretty(&inventory)
            .map_err(|_| fail("cannot serialize inventory"))?;
        if inventory.input_sha256.len() > 512
            || bytes != pr_context::read(&self.inventory, 32 * 1024 * 1024)?
        {
            return Err(fail(
                "expected a matching pnpm inventory with at most 512 inputs",
            ));
        }
        check_preparation(
            &self.edit.path,
            &inventory,
            self.resolver_version.as_deref(),
        )?;
        Ok(inventory)
    }

    fn report(
        &self,
        before: &PnpmInventory,
        checkout: &Path,
        owner: &str,
        selected: &[&PnpmDependency],
    ) -> Result<Prepared, Failure> {
        let files = before
            .input_sha256
            .iter()
            .map(|(path, hash)| {
                (
                    self.workspace.join(path),
                    FileEvidence {
                        before: hash.clone(),
                        after: hash.clone(),
                        content: None,
                    },
                )
            })
            .collect();
        let updates = selected
            .iter()
            .map(|dep| self.member(checkout, owner, dep))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Prepared {
            files,
            updates,
            schema_version: 1,
            base_revision: self.base.clone(),
            resolver_image: self.resolver_image.clone(),
            patch_sha256: String::new(),
            update_group: self.edit.update_group.clone(),
            security: None,
            runtime: false,
        })
    }
    fn member(
        &self,
        checkout: &Path,
        owner: &str,
        dep: &PnpmDependency,
    ) -> Result<Member, Failure> {
        let lockfile_only = dep.constraint != dep.version;
        let declaration = Dependency {
            manifest: self.workspace.join(owner),
            ecosystem: Ecosystem::Npm,
            name: dep.name.clone(),
            requirement: if lockfile_only {
                dep.requirement.clone()
            } else {
                self.edit.from.clone()
            },
            constraint: Some(dep.constraint.clone()),
            group: dep
                .catalog
                .as_ref()
                .map_or_else(|| dep.group.clone(), |name| format!("catalog:{name}")),
        };
        Ok(Member {
            declaration,
            category: category(&self.edit)?,
            baseline: self.edit.from.clone(),
            target: self.edit.to.clone(),
            release_notes: if dep.name == self.edit.package {
                self.notes
                    .match_target(checkout, &dep.name, &self.edit.to)?
            } else {
                None
            },
            lockfile: self.workspace.join(LOCK),
            lockfile_only,
        })
    }
}

fn category(edit: &Edit) -> Result<String, Failure> {
    let parse = |s: &str| node_semver::Version::parse(s).map_err(|_| fail("invalid npm version"));
    let kind = npm_update(&parse(&edit.from)?, &parse(&edit.to)?)
        .ok_or_else(|| fail("target must advance the npm version"))?;
    Ok(format!("{kind:?}").to_ascii_lowercase())
}

fn reject_hooks(checkout: &Path, inventory: &PnpmInventory) -> Result<(), Failure> {
    let dir = Dir::open_ambient_dir(checkout, ambient_authority())
        .map_err(|_| fail("cannot inspect workspace"))?;
    let parents: BTreeSet<_> = inventory
        .manifests
        .iter()
        .flat_map(|path| Path::new(path).ancestors().skip(1))
        .collect();
    for parent in parents {
        for hook in [
            ".pnpmfile.cjs",
            ".pnpmfile.mjs",
            ".pnpmfile.js",
            "pnpmfile.js",
            ".npmrc",
        ] {
            if hook == ".npmrc"
                && parent.as_os_str().is_empty()
                && inventory.input_sha256.contains_key(".npmrc")
            {
                continue;
            }
            match dir.symlink_metadata(parent.join(hook)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(fail("unsupported pnpm hook or registry configuration")),
            }
        }
    }
    Ok(())
}

/// Validate each inventoried file and reject configuration that could execute hooks.
pub(crate) fn check_preparation(
    path: &Path,
    inventory: &PnpmInventory,
    resolver_version: Option<&str>,
) -> Result<(), Failure> {
    if inventory.input_sha256.len() > 512 {
        return Err(fail("pnpm preparation input count exceeds 512"));
    }
    reject_hooks(path, inventory)?;
    let root = Dir::open_ambient_dir(path, ambient_authority())
        .map_err(|_| fail("cannot open pnpm workspace"))?;
    let mut inputs = PreparationInputs::default();
    for (name, hash) in &inventory.input_sha256 {
        let input = Path::new(name);
        let data = prepare::read(&root, input)?;
        if digest(&data) != *hash {
            return Err(fail("pnpm workspace changed during validation"));
        }
        inputs.validate(input, data.as_bytes())?;
    }
    // Unpinned discovery may precede the operator's tool selection. Resolve and seed
    // must revalidate with an exact version before pnpm can process these inputs.
    if inputs.pin.is_some() || resolver_version.is_some() {
        inputs.resolver_version(resolver_version)?;
    }
    Ok(())
}

#[derive(Default)]
struct PreparationInputs {
    pin: Option<String>,
    needs_skill_control: bool,
}

impl PreparationInputs {
    fn validate(&mut self, path: &Path, data: &[u8]) -> Result<(), Failure> {
        if path.ends_with("package.json") {
            if let Some(pin) = check_manifest(path, data)? {
                self.pin = Some(pin);
            }
            return Ok(());
        }
        let text = std::str::from_utf8(data).map_err(|_| fail("invalid pnpm input encoding"))?;
        if path == Path::new(".npmrc") {
            validate_release_age_config(text)?;
        } else if path == Path::new(WORKSPACE) {
            self.needs_skill_control = upkeep_managers::pnpm_workspace_requires_skill_control(text)
                .map_err(|_| fail("unsupported pnpm workspace preparation settings"))?;
        } else if path == Path::new(LOCK) {
            upkeep_managers::pnpm_preparation_lock(text)
                .map_err(|_| fail("unsupported pnpm locked registry source"))?;
        } else {
            return Err(fail("unexpected pnpm preparation input"));
        }
        Ok(())
    }

    fn resolver_version(self, supplied: Option<&str>) -> Result<String, Failure> {
        let version = resolver_version(self.pin, supplied)?;
        if self.needs_skill_control && !super::supports_skill_control(&version) {
            return Err(fail(
                "pnpm workspace skills or permissions require resolver version 12.30.0 or newer",
            ));
        }
        Ok(version)
    }
}

fn validate_release_age_config(text: &str) -> Result<(), Failure> {
    let mut settings = text.lines().filter(|line| !line.trim().is_empty());
    let line = settings
        .next()
        .ok_or_else(|| fail("unsupported pnpm project configuration"))?;
    let (key, value) = line
        .split_once('=')
        .ok_or_else(|| fail("unsupported pnpm project configuration"))?;
    if key.trim() != "minimum-release-age"
        || value.trim().parse::<u32>().is_err()
        || settings.next().is_some()
    {
        return Err(fail("unsupported pnpm project configuration"));
    }
    Ok(())
}

fn resolve(
    args: &Prepare,
    before: &PnpmInventory,
    checkout: &Path,
    cache: &Path,
    scratch: &Path,
) -> Result<Prepared, Failure> {
    let selected = select_updates(before, &args.edit)?;
    let (owner, updated) = changed_owner(&args.edit, before, &selected)?;
    let mut report = args.report(before, checkout, owner, &selected)?;
    let work = scratch.join("b").join(&args.workspace);
    let version = stage(&report, checkout, scratch, &args.workspace)?
        .resolver_version(args.resolver_version.as_deref())?;
    fs::write(work.join(owner), &updated).map_err(|_| fail("cannot stage pnpm edit"))?;
    let lock = work.join(LOCK);
    let range = range_update(&args.edit, &selected)?;
    resolver::pnpm(
        &work,
        (cache, &args.resolver_image),
        &lock,
        &version,
        range
            .as_ref()
            .map(|(directory, selectors)| (directory.as_str(), selectors.as_slice())),
    )?;
    let after = load(&work)?;
    check_resolution(before, &after, &selected, &args.edit.to)?;
    bind_changes(&mut report, &after, &args.workspace, owner, &updated)?;
    Ok(report)
}

fn range_update(
    edit: &Edit,
    selected: &[&PnpmDependency],
) -> Result<Option<(String, Vec<String>)>, Failure> {
    let selectors: Vec<_> = selected
        .iter()
        .filter(|dep| dep.constraint != dep.version)
        .map(|dep| format!("{}@{}", dep.name, edit.to))
        .collect();
    if selectors.is_empty() {
        return Ok(None);
    }
    let directory = Path::new(&edit.manifest)
        .parent()
        .and_then(Path::to_str)
        .ok_or_else(|| fail("invalid pnpm importer path"))?;
    Ok(Some((directory.to_owned(), selectors)))
}

fn stage(
    report: &Prepared,
    checkout: &Path,
    scratch: &Path,
    root: &Path,
) -> Result<PreparationInputs, Failure> {
    let mut total = 0;
    let mut inputs = PreparationInputs::default();
    for path in report.files.keys() {
        let data = delivery_files::base_blob(checkout, report, path, &mut total)?;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| fail("invalid pnpm input path"))?;
        inputs.validate(relative, &data)?;
        for side in ["a", "b"] {
            let file = scratch.join(side).join(path);
            let dir = file
                .parent()
                .ok_or_else(|| fail("invalid pnpm input path"))?;
            fs::create_dir_all(dir)
                .and_then(|()| fs::write(file, &data))
                .map_err(|_| fail("cannot stage pnpm workspace inputs"))?;
        }
    }
    Ok(inputs)
}

fn check_manifest(path: &Path, data: &[u8]) -> Result<Option<String>, Failure> {
    let manifest: serde_json::Value =
        serde_json::from_slice(data).map_err(|_| fail("invalid pnpm manifest"))?;
    if manifest.get("devEngines").is_some() {
        return Err(fail("unsupported pnpm devEngines configuration"));
    }
    let pin = manifest.get("packageManager");
    if path == Path::new("package.json") {
        return match pin {
            None => Ok(None),
            Some(pin) => pin
                .as_str()
                .and_then(|value| value.strip_prefix("pnpm@"))
                .filter(|version| supported_version(version))
                .map(|version| Some(version.to_owned()))
                .ok_or_else(|| fail("require an exact supported pnpm packageManager pin")),
        };
    }
    if pin.is_none() {
        return Ok(None);
    }
    Err(fail(
        "require at most one exact root pnpm packageManager pin",
    ))
}

fn supported_version(version: &str) -> bool {
    node_semver::Version::parse(version).is_ok_and(|parsed| {
        parsed.major >= 11 && parsed.to_string() == version && !parsed.is_prerelease()
    }) && version
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
}

fn resolver_version(pin: Option<String>, supplied: Option<&str>) -> Result<String, Failure> {
    match (pin, supplied) {
        (Some(pin), None) => Ok(pin),
        (Some(pin), Some(version)) if pin == version => Ok(pin),
        (None, Some(version)) if supported_version(version) => Ok(version.to_owned()),
        _ => Err(fail(
            "require the exact verified resolver version matching any root packageManager pin",
        )),
    }
}

fn check_resolution(
    before: &PnpmInventory,
    after: &PnpmInventory,
    selected: &[&PnpmDependency],
    target: &str,
) -> Result<(), Failure> {
    if before.manifests != after.manifests || before.dependencies.len() != after.dependencies.len()
    {
        return Err(fail("pnpm importer set changed"));
    }
    for (original, resolved) in before.dependencies.iter().zip(&after.dependencies) {
        let mut expected = original.clone();
        if let Some(selected) = selected
            .iter()
            .find(|dep| **dep == original || shared_catalog(dep, original))
        {
            update_expected_resolution(&mut expected, selected, original, target);
        }
        if expected != *resolved {
            return Err(fail("unexpected pnpm importer resolution"));
        }
    }
    Ok(())
}

fn update_expected_resolution(
    expected: &mut PnpmDependency,
    selected: &PnpmDependency,
    original: &PnpmDependency,
    target: &str,
) {
    expected.version = target.into();
    if selected.constraint == selected.version {
        expected.constraint = target.into();
        if !shared_catalog(selected, original) {
            expected.requirement = target.into();
        }
    }
}

fn shared_catalog(selected: &PnpmDependency, original: &PnpmDependency) -> bool {
    selected.catalog.is_some()
        && original.catalog == selected.catalog
        && original.name == selected.name
}

fn bind_changes(
    report: &mut Prepared,
    after: &PnpmInventory,
    root: &Path,
    owner: &str,
    updated: &str,
) -> Result<(), Failure> {
    if after.input_sha256.get(owner) != Some(&digest(updated)) {
        return Err(fail("resolver changed the prepared owner"));
    }
    for (name, hash) in &after.input_sha256 {
        let file = report
            .files
            .get_mut(&root.join(name))
            .ok_or_else(|| fail("unexpected pnpm input"))?;
        file.after.clone_from(hash);
    }
    delivery_paths(report, &report.updates[0])?;
    Ok(())
}

/// Require Git verification for every importer, with changes only to the owner and shared lock.
pub(crate) fn delivery_paths(
    report: &Prepared,
    member: &Member,
) -> Result<BTreeSet<PathBuf>, Failure> {
    let owner = &member.declaration.manifest;
    let paths: BTreeSet<_> = report.files.keys().cloned().collect();
    let root = member
        .lockfile
        .parent()
        .ok_or_else(|| fail("invalid pnpm lockfile path"))?;
    if member.declaration.ecosystem != Ecosystem::Npm
        || (member.lockfile_only && member.declaration.group.starts_with("catalog:"))
        || !valid_group(report)
        || !resolver::valid_image_id(&report.resolver_image)
        || !valid_owner(member, root)
        || !paths.contains(owner)
        || paths.len() > 512
        || ![LOCK, "package.json"]
            .iter()
            .all(|p| paths.contains(&root.join(p)))
    {
        return Err(fail("invalid pnpm preparation evidence"));
    }
    let lock_only = report.updates.iter().all(|member| member.lockfile_only);
    validate_edits(report, owner, root, lock_only)?;
    Ok(paths)
}

fn valid_group(report: &Prepared) -> bool {
    match (&report.update_group, report.updates.as_slice()) {
        (None, [_]) => true,
        (Some(name), [first, remaining @ ..]) => {
            super::valid_group_name(name)
                && (1..32).contains(&remaining.len())
                && !first.declaration.group.starts_with("catalog:")
                && distinct_members(&report.updates)
                && remaining
                    .iter()
                    .all(|member| matching_group_members(first, member))
        }
        _ => false,
    }
}

fn distinct_members(members: &[Member]) -> bool {
    members
        .iter()
        .map(|member| &member.declaration.name)
        .collect::<BTreeSet<_>>()
        .len()
        == members.len()
}

fn matching_group_members(first: &Member, member: &Member) -> bool {
    member.declaration.ecosystem == Ecosystem::Npm
        && member.declaration.manifest == first.declaration.manifest
        && member.declaration.group == first.declaration.group
        && first.lockfile == member.lockfile
        && first.baseline == member.baseline
        && first.target == member.target
}

fn valid_owner(member: &Member, root: &Path) -> bool {
    let owner = &member.declaration.manifest;
    if member.declaration.group.starts_with("catalog:") {
        owner == &root.join(WORKSPACE)
    } else {
        owner.ends_with("package.json")
    }
}

fn validate_edits(
    report: &Prepared,
    owner: &Path,
    root: &Path,
    lock_only: bool,
) -> Result<(), Failure> {
    for (path, file) in &report.files {
        let relative = path
            .strip_prefix(root)
            .map_err(|_| fail("pnpm file outside workspace"))?;
        let changed = (path == owner && !lock_only) || relative == Path::new(LOCK);
        if file.content.is_some()
            || changed != (file.before != file.after)
            || !(relative == Path::new(LOCK)
                || relative == Path::new(WORKSPACE)
                || relative == Path::new(".npmrc")
                || relative.ends_with("package.json"))
        {
            return Err(fail("unexpected pnpm file or edit"));
        }
    }
    Ok(())
}

/// Re-read the patched workspace including unchanged importers before Azure delivery.
pub(crate) fn verify_delivery(
    work: &Path,
    report: &Prepared,
    member: &Member,
) -> Result<(), Failure> {
    let root = member
        .lockfile
        .parent()
        .ok_or_else(|| fail("invalid pnpm lockfile path"))?;
    let inventory = load(&work.join(root))?;
    if inventory.input_sha256.len() != report.files.len()
        || inventory.input_sha256.iter().any(|(path, hash)| {
            report
                .files
                .get(&root.join(path))
                .is_none_or(|file| file.after != *hash)
        })
    {
        return Err(fail("pnpm importer evidence differs from the patch"));
    }
    let update = &member.declaration;
    let matches = inventory.dependencies.iter().any(|dep| {
        let same_owner = match &dep.catalog {
            Some(name) => update.group == format!("catalog:{name}"),
            None => update.group == dep.group && update.manifest == root.join(&dep.manifest),
        };
        same_owner
            && dep.name == update.name
            && dep.workspace.is_none()
            && dep.version == member.target
            && if member.lockfile_only {
                dep.requirement == update.requirement
                    && Some(&dep.constraint) == update.constraint.as_ref()
            } else {
                dep.constraint == member.target
            }
    });
    if !matches {
        return Err(fail("pnpm target differs from the patch"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_drift_in_one_shared_consumer_or_an_unrelated_importer()
    -> Result<(), Box<dyn std::error::Error>> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pnpm");
        let before = upkeep_managers::pnpm_inventory(&path)?;
        let mut after = upkeep_managers::pnpm_inventory(&path)?;
        let selected = before
            .dependencies
            .iter()
            .find(|dep| dep.name == "semver")
            .ok_or("missing shared pin")?;
        for dep in after
            .dependencies
            .iter_mut()
            .filter(|dep| dep.name == "semver")
        {
            dep.version = "7.7.2".into();
            dep.constraint = "7.7.2".into();
        }
        let verified =
            |inventory: &PnpmInventory| check_resolution(&before, inventory, &[selected], "7.7.2");
        assert!(verified(&after).is_ok());
        let index = after
            .dependencies
            .iter()
            .position(|dep| dep.name == "semver" && dep.manifest != selected.manifest)
            .ok_or("missing consumer")?;
        after.dependencies[index].version = "7.7.1".into();
        assert!(verified(&after).is_err());
        after.dependencies[index].version = "7.7.2".into();
        let other = after
            .dependencies
            .iter_mut()
            .find(|dep| dep.name == "ms")
            .ok_or("missing direct pin")?;
        other.version = "2.1.3".into();
        assert!(verified(&after).is_err());
        Ok(())
    }

    #[test]
    fn unpinned_workspace_requires_an_exact_runner_selected_version() {
        let root = Path::new("package.json");
        assert_eq!(check_manifest(root, br#"{}"#).ok().flatten(), None);
        assert_eq!(
            resolver_version(None, Some("12.30.1")).ok().as_deref(),
            Some("12.30.1")
        );
        assert!(resolver_version(None, None).is_err());
        assert!(resolver_version(None, Some("latest")).is_err());
        assert!(resolver_version(Some("12.14.0".into()), Some("12.30.1")).is_err());
    }

    #[test]
    fn require_one_approved_root_toolchain() {
        let root = Path::new("package.json");
        let pin = br#"{"packageManager":"pnpm@12.29.0"}"#;
        assert_eq!(
            check_manifest(root, pin).ok().flatten().as_deref(),
            Some("12.29.0")
        );
        assert_eq!(
            check_manifest(root, br#"{"packageManager":"pnpm@11.25.0"}"#)
                .ok()
                .flatten()
                .as_deref(),
            Some("11.25.0")
        );
        assert_eq!(
            check_manifest(root, br#"{"packageManager":"pnpm@12.14.0"}"#)
                .ok()
                .flatten()
                .as_deref(),
            Some("12.14.0")
        );
        assert!(check_manifest(root, br#"{"packageManager":"pnpm@latest"}"#).is_err());
        assert!(
            check_manifest(
                root,
                br#"{"packageManager":"pnpm@12.29.0","devEngines":{}}"#
            )
            .is_err()
        );
        assert!(check_manifest(Path::new("apps/web/package.json"), pin).is_err());
    }
}
