//! Revision-bound Cargo workspace staging and offline lockfile preparation.
use crate::{
    Failure, delivery_files,
    plan::revision,
    pr_context::{self, FileEvidence, Member, Prepared},
    prepare, resolver,
};
use semver::{Version, VersionReq};
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Component, Path, PathBuf},
};
use upkeep_core::{Dependency, Ecosystem};
use upkeep_managers::{CargoDependency, CargoInventory};

#[derive(clap::Subcommand)]
pub(super) enum Command {
    /// Inventory a Cargo workspace and its resolved registry declarations.
    #[command(name = "cargo-inventory")]
    Inventory(InventoryArgs),
    /// Stage verified Cargo inputs for trusted online registry cache seeding.
    #[command(name = "cargo-stage")]
    Stage(StageArgs),
    /// Prepare a verified Cargo lockfile and owner patch using an offline resolver.
    #[command(name = "cargo-prepare")]
    Prepare(PrepareArgs),
}

pub(super) fn run(command: Command) -> Result<(), Failure> {
    match command {
        Command::Inventory(args) => inventory(args),
        Command::Stage(args) => stage_seed(args),
        Command::Prepare(args) => prepare_workspace(args),
    }
}

#[derive(clap::Args)]
struct ProjectArgs {
    /// Repository root.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Root or nested Cargo workspace relative to the repository.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
}

#[derive(clap::Args)]
pub(super) struct InventoryArgs {
    #[command(flatten)]
    project: ProjectArgs,
    /// Reject project registry configuration before credential-free online preparation.
    #[arg(long)]
    preparation: bool,
}

#[derive(clap::Args)]
struct Selection {
    #[command(flatten)]
    project: ProjectArgs,
    /// Unmodified Cargo inventory for the reviewed workspace.
    #[arg(long)]
    inventory: PathBuf,
    /// Exact reviewed Git commit.
    #[arg(long)]
    base: String,
    /// Repository-relative Cargo.toml owning the declaration.
    #[arg(long)]
    manifest: PathBuf,
    /// TOML group path and alias joined by slash (for example dependencies/widget).
    #[arg(long)]
    group: String,
    /// Actual crate name, which may differ from the alias.
    #[arg(long)]
    package: String,
    /// Exact locked baseline.
    #[arg(long)]
    from: String,
    /// Approved newer exact version, or advisory for the smallest shared patch fix during preparation.
    #[arg(long)]
    to: String,
}

#[derive(clap::Args)]
pub(super) struct StageArgs {
    #[command(flatten)]
    selection: Selection,
    /// New directory outside the repository. Only manifests, lock and synthetic targets are staged.
    #[arg(long)]
    output: PathBuf,
}

#[derive(clap::Args)]
pub(super) struct PrepareArgs {
    #[command(flatten)]
    selection: Selection,
    /// Require an exact direct fix from a complete Cargo Trivy report.
    #[arg(long, requires = "scanner_image")]
    trivy_report: Option<PathBuf>,
    /// Trusted offline Trivy image including its vulnerability database.
    #[arg(long, requires = "trivy_report")]
    scanner_image: Option<String>,
    /// Immutable local Linux Cargo resolver image ID.
    #[arg(long)]
    resolver_image: String,
    /// Trusted credential-free Cargo registry cache directory.
    #[arg(long)]
    resolver_cache: PathBuf,
    /// New patch outside the repository.
    #[arg(long)]
    output: PathBuf,
}

fn fail(message: &str) -> Failure {
    Failure::new(5, message)
}

fn load(path: &Path, workspace: &Path) -> Result<CargoInventory, Failure> {
    upkeep_managers::cargo_inventory(path, workspace)
        .map_err(|error| Failure::new(4, error.to_string()))
}

fn inventory(args: InventoryArgs) -> Result<(), Failure> {
    validate_workspace_path(&args.project.workspace)?;
    let evidence = load(&args.project.path, &args.project.workspace)?;
    if args.preparation {
        reject_configs(&args.project.path, &evidence)?;
    }
    serde_json::to_writer_pretty(io::stdout().lock(), &evidence)
        .map_err(|_| fail("cannot write Cargo inventory"))
}

fn validate_workspace_path(path: &Path) -> Result<(), Failure> {
    if path == Path::new(".") || path.components().all(|c| matches!(c, Component::Normal(_))) {
        return Ok(());
    }
    Err(fail(
        "require a literal repository-relative Cargo workspace",
    ))
}

fn group(dep: &CargoDependency) -> String {
    format!("{}/{}", dep.group.join("/"), dep.alias)
}

struct Reviewed {
    checkout: PathBuf,
    evidence: CargoInventory,
    selected: CargoDependency,
    target: String,
    lock_only: bool,
    base: String,
}

impl Reviewed {
    fn open(args: Selection) -> Result<Self, Failure> {
        validate_workspace_path(&args.project.workspace)?;
        let checkout = args
            .project
            .path
            .canonicalize()
            .map_err(|_| fail("cannot open Cargo checkout"))?;
        if revision(&checkout).as_deref() != Some(&args.base) {
            return Err(fail("Cargo preparation requires the reviewed Git revision"));
        }
        let evidence = load(&checkout, &args.project.workspace)?;
        let bytes = serde_json::to_vec_pretty(&evidence)
            .map_err(|_| fail("cannot serialize Cargo inventory"))?;
        if bytes != pr_context::read(&args.inventory, 32 * 1024 * 1024)? {
            return Err(fail("Cargo inventory does not match the reviewed checkout"));
        }
        reject_configs(&checkout, &evidence)?;
        let selected = select(&evidence, &args)?;
        let lock_only = lock_only(&selected, &args.to)?;
        Ok(Self {
            checkout,
            evidence,
            selected,
            target: args.to,
            lock_only,
            base: args.base,
        })
    }

    fn workspace(&self) -> Result<&Path, Failure> {
        self.evidence
            .lockfile
            .parent()
            .ok_or_else(|| fail("missing Cargo workspace root"))
    }

    fn report(&self, image: String) -> Result<Prepared, Failure> {
        let files = self
            .evidence
            .input_sha256
            .iter()
            .map(|(path, hash)| {
                (
                    path.clone(),
                    FileEvidence {
                        before: hash.clone(),
                        after: hash.clone(),
                        content: None,
                    },
                )
            })
            .collect();
        let declaration = Dependency {
            manifest: self.selected.manifest.clone(),
            group: group(&self.selected),
            name: self.selected.name.clone(),
            ecosystem: Ecosystem::Cargo,
            requirement: self.selected.requirement.clone(),
            constraint: Some(self.selected.requirement.clone()),
        };
        let member = Member {
            declaration,
            baseline: self.selected.version.clone(),
            target: self.target.clone(),
            category: category(&self.selected.version, &self.target)?,
            release_notes: None,
            lockfile: self.evidence.lockfile.clone(),
            lockfile_only: self.lock_only,
        };
        Ok(Prepared {
            runtime: false,
            security: None,
            files,
            schema_version: 1,
            base_revision: self.base.clone(),
            patch_sha256: String::new(),
            resolver_image: image,
            update_group: None,
            updates: vec![member],
        })
    }

    fn verify_current(&self) -> Result<(), Failure> {
        let actual = load(&self.checkout, self.workspace()?)?;
        if revision(&self.checkout).as_deref() != Some(&self.base)
            || actual.input_sha256 != self.evidence.input_sha256
        {
            return Err(fail("Cargo workspace changed during preparation"));
        }
        Ok(())
    }
}

fn select(evidence: &CargoInventory, args: &Selection) -> Result<CargoDependency, Failure> {
    let mut matched = evidence.dependencies.iter().filter(|dep| {
        dep.manifest == args.manifest
            && group(dep) == args.group
            && dep.name == args.package
            && dep.version == args.from
    });
    let selected = matched
        .next()
        .ok_or_else(|| fail("Cargo candidate is not in the reviewed inventory"))?;
    if matched.next().is_some() {
        return Err(fail("ambiguous Cargo candidate"));
    }
    Ok(selected.clone())
}

fn lock_only(dep: &CargoDependency, target: &str) -> Result<bool, Failure> {
    category(&dep.version, target)?;
    let version = Version::parse(target).map_err(|_| fail("invalid Cargo target"))?;
    let req = VersionReq::parse(&dep.requirement).map_err(|_| fail("invalid Cargo requirement"))?;
    if req.matches(&version) {
        return Ok(true);
    }
    if dep.requirement == format!("={}", dep.version) {
        return Ok(false);
    }
    Err(fail("Cargo target exceeds the supported declaration range"))
}

fn category(old: &str, target: &str) -> Result<String, Failure> {
    let from = Version::parse(old).map_err(|_| fail("invalid Cargo baseline"))?;
    let to = Version::parse(target).map_err(|_| fail("invalid Cargo target"))?;
    if to.cmp_precedence(&from).is_le() || !to.pre.is_empty() || !to.build.is_empty() {
        return Err(fail("Cargo target must advance to a stable version"));
    }
    Ok(if to.major != from.major {
        "major"
    } else if to.minor != from.minor {
        "minor"
    } else {
        "patch"
    }
    .into())
}

fn reject_configs(checkout: &Path, inventory: &CargoInventory) -> Result<(), Failure> {
    let parents: BTreeSet<_> = inventory
        .manifests
        .iter()
        .flat_map(|path| path.ancestors().skip(1))
        .collect();
    for parent in parents {
        for name in [".cargo/config", ".cargo/config.toml"] {
            match fs::symlink_metadata(checkout.join(parent).join(name)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                _ => return Err(fail("unsupported Cargo project configuration")),
            }
        }
    }
    Ok(())
}

fn stage(
    review: &Reviewed,
    report: &Prepared,
    destination: &Path,
    edited: bool,
) -> Result<(), Failure> {
    fs::create_dir(destination)
        .map_err(|_| fail("cannot create isolated Cargo input directory"))?;
    let mut total = 0;
    for path in report.files.keys() {
        let data = delivery_files::base_blob(&review.checkout, report, path, &mut total)?;
        let data = if edited && !review.lock_only && *path == review.selected.manifest {
            edit_input(review, &data)?
        } else {
            data
        };
        write_input(destination, path, data)?;
    }
    for path in &review.evidence.manifests {
        synthetic_targets(destination, path)?;
    }
    Ok(())
}

fn edit_input(review: &Reviewed, data: &[u8]) -> Result<Vec<u8>, Failure> {
    upkeep_edit::update_cargo_pin(
        std::str::from_utf8(data).map_err(|_| fail("invalid Cargo manifest encoding"))?,
        &review.selected.group,
        &review.selected.alias,
        &review.selected.version,
        &review.target,
    )
    .map(String::into_bytes)
    .map_err(|error| fail(&error.to_string()))
}

fn write_input(destination: &Path, path: &Path, data: Vec<u8>) -> Result<(), Failure> {
    let file = destination.join(path);
    fs::create_dir_all(
        file.parent()
            .ok_or_else(|| fail("invalid Cargo manifest path"))?,
    )
    .and_then(|()| fs::write(file, data))
    .map_err(|_| fail("cannot stage Cargo input"))
}

fn target_path(parent: &Path, relative: &Path) -> Result<PathBuf, Failure> {
    let mut result = parent.to_path_buf();
    for component in relative.components() {
        match component {
            Component::CurDir => (),
            Component::ParentDir if result.pop() => (),
            Component::Normal(name)
                if name.to_str().is_some_and(|s| {
                    !s.starts_with('.') && !s.contains('\\') && !s.chars().any(char::is_control)
                }) =>
            {
                result.push(name)
            }
            _ => return Err(fail("unsupported Cargo target path")),
        }
    }
    if result.extension().is_none_or(|part| part != "rs") {
        return Err(fail("unsupported Cargo target file"));
    }
    Ok(result)
}

fn stub(destination: &Path, parent: &Path, relative: &str) -> Result<(), Failure> {
    let file = destination.join(target_path(parent, Path::new(relative))?);
    fs::create_dir_all(file.parent().ok_or_else(|| fail("invalid Cargo target"))?)
        .map_err(|_| fail("cannot stage Cargo target"))?;
    if !file.exists() {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(file)
            .map_err(|_| fail("cannot stage Cargo target"))?;
    }
    Ok(())
}

fn synthetic_targets(destination: &Path, manifest: &Path) -> Result<(), Failure> {
    let text = fs::read_to_string(destination.join(manifest))
        .map_err(|_| fail("cannot read staged Cargo manifest"))?;
    let doc: toml::Value =
        toml::from_str(&text).map_err(|_| fail("invalid staged Cargo manifest"))?;
    let Some(package) = doc.get("package") else {
        return Ok(());
    };
    let parent = manifest
        .parent()
        .ok_or_else(|| fail("invalid Cargo manifest path"))?;
    let lib = doc
        .get("lib")
        .and_then(|lib| lib.get("path"))
        .and_then(toml::Value::as_str)
        .unwrap_or("src/lib.rs");
    stub(destination, parent, lib)?;
    explicit_targets(destination, parent, &doc)?;
    if let Some(path) = package.get("build").and_then(toml::Value::as_str) {
        stub(destination, parent, path)?;
    }
    Ok(())
}

fn explicit_targets(destination: &Path, parent: &Path, doc: &toml::Value) -> Result<(), Failure> {
    for (section, directory) in [
        ("bin", "src/bin"),
        ("example", "examples"),
        ("test", "tests"),
        ("bench", "benches"),
    ] {
        for target in doc
            .get(section)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            let path = explicit_target_path(target, directory)?;
            stub(destination, parent, &path)?;
        }
    }
    Ok(())
}

fn explicit_target_path(target: &toml::Value, directory: &str) -> Result<String, Failure> {
    if let Some(path) = target.get("path").and_then(toml::Value::as_str) {
        return Ok(path.into());
    }
    let name = target
        .get("name")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| fail("missing Cargo target name"))?;
    if name.contains(['/', '\\']) {
        return Err(fail("invalid Cargo target name"));
    }
    Ok(format!("{directory}/{name}.rs"))
}

fn stage_seed(args: StageArgs) -> Result<(), Failure> {
    let review = Reviewed::open(args.selection)?;
    let parent = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|_| fail("cannot open Cargo staging parent"))?;
    let output = parent.join(
        args.output
            .file_name()
            .ok_or_else(|| fail("invalid Cargo staging path"))?,
    );
    if output.starts_with(&review.checkout) || output.exists() {
        return Err(fail(
            "Cargo staging requires a new directory outside the checkout",
        ));
    }
    stage(&review, &review.report(String::new())?, &output, true)?;
    review.verify_current()
}

fn prepare_workspace(mut args: PrepareArgs) -> Result<(), Failure> {
    if args.selection.to == "advisory" {
        let plan = args
            .trivy_report
            .as_deref()
            .ok_or_else(|| fail("advisory selection requires --trivy-report"))?;
        args.selection.to = crate::advisories::cargo::candidate(plan, &args.selection.from)?;
    }
    let review = Reviewed::open(args.selection)?;
    let (parent, output, cache) =
        prepare::preparation_paths(&args.output, &args.resolver_cache, &review.checkout)?;
    let scratch = tempfile::tempdir().map_err(|_| fail("cannot stage Cargo preparation"))?;
    let mut report = prepare_resolution(&review, &args.resolver_image, &cache, scratch.path())?;
    if let (Some(plan), Some(scanner)) = (args.trivy_report, args.scanner_image) {
        report.security = Some(crate::advisories::cargo::verify(
            &report,
            scratch.path(),
            &cache,
            &plan,
            scanner,
        )?);
    }
    review.verify_current()?;
    let patch = prepare::publish_patch(scratch.path(), &parent, &output)?;
    report.patch_sha256 = crate::digest_bytes(&patch);
    serde_json::to_writer_pretty(io::stdout().lock(), &report)
        .map_err(|_| fail("cannot write Cargo preparation evidence"))
}

fn prepare_resolution(
    review: &Reviewed,
    image: &str,
    cache: &Path,
    scratch: &Path,
) -> Result<Prepared, Failure> {
    let mut report = review.report(image.to_owned())?;
    stage(review, &report, &scratch.join("a"), false)?;
    let work = scratch.join("b");
    stage(review, &report, &work, true)?;
    let lock = work.join(&review.evidence.lockfile);
    resolver::cargo(
        &work,
        cache,
        image,
        &lock,
        [
            review
                .workspace()?
                .to_str()
                .ok_or_else(|| fail("invalid Cargo workspace path"))?,
            &review.selected.name,
            &review.selected.version,
            &review.target,
            review.evidence.toolchain.as_deref().unwrap_or(""),
        ],
    )?;
    let after = load(&work, review.workspace()?)?;
    verify_resolution(review, &after)?;
    bind_changes(&mut report, &after)?;
    Ok(report)
}

fn verify_resolution(review: &Reviewed, after: &CargoInventory) -> Result<(), Failure> {
    let mut expected = review.evidence.dependencies.clone();
    let selected = expected
        .iter_mut()
        .find(|dep| **dep == review.selected)
        .ok_or_else(|| fail("missing Cargo candidate"))?;
    selected.version.clone_from(&review.target);
    if !review.lock_only {
        selected.requirement = format!("={}", review.target);
    }
    expected.sort();
    if expected != after.dependencies || review.evidence.manifests != after.manifests {
        return Err(fail(
            "Cargo resolver changed an unrelated direct dependency",
        ));
    }
    Ok(())
}

fn bind_changes(report: &mut Prepared, after: &CargoInventory) -> Result<(), Failure> {
    if after.input_sha256.len() != report.files.len() {
        return Err(fail("Cargo workspace input set changed"));
    }
    for (path, hash) in &after.input_sha256 {
        report
            .files
            .get_mut(path)
            .ok_or_else(|| fail("unexpected Cargo workspace input"))?
            .after
            .clone_from(hash);
    }
    let [member] = &report.updates[..] else {
        return Err(fail("expected one Cargo update"));
    };
    delivery_paths(report, member)?;
    Ok(())
}

pub(super) fn delivery_paths(
    report: &Prepared,
    member: &Member,
) -> Result<BTreeSet<PathBuf>, Failure> {
    let lock = &member.lockfile;
    let paths: BTreeSet<_> = report.files.keys().cloned().collect();
    let root = lock
        .parent()
        .ok_or_else(|| fail("invalid Cargo lock path"))?;
    validate_member(report, member, &paths, root)?;
    validate_files(report, member)?;
    Ok(paths)
}

fn validate_member(
    report: &Prepared,
    member: &Member,
    paths: &BTreeSet<PathBuf>,
    root: &Path,
) -> Result<(), Failure> {
    let owner = &member.declaration.manifest;
    let lock = &member.lockfile;
    if member.declaration.ecosystem != Ecosystem::Cargo
        || report.update_group.is_some()
        || !resolver::valid_image_id(&report.resolver_image)
        || !owner.ends_with("Cargo.toml")
        || !paths.contains(owner)
        || !paths.contains(lock)
        || !paths.contains(&root.join("Cargo.toml"))
        || paths.len() > 512
    {
        return Err(fail("invalid Cargo preparation evidence"));
    }
    Ok(())
}

fn validate_files(report: &Prepared, member: &Member) -> Result<(), Failure> {
    let owner = &member.declaration.manifest;
    let lock = &member.lockfile;
    for (path, evidence) in &report.files {
        let changed = path == lock || (path == owner && !member.lockfile_only);
        if evidence.content.is_some()
            || changed != (evidence.before != evidence.after)
            || !(path == lock
                || path.ends_with("Cargo.toml")
                || path.ends_with("rust-toolchain")
                || path.ends_with("rust-toolchain.toml"))
        {
            return Err(fail("unexpected Cargo evidence file or edit"));
        }
    }
    Ok(())
}

pub(super) fn verify_delivery(
    work: &Path,
    report: &Prepared,
    member: &Member,
) -> Result<(), Failure> {
    let root = member
        .lockfile
        .parent()
        .ok_or_else(|| fail("invalid Cargo workspace"))?;
    let after = load(work, root)?;
    let expected_requirement = if member.lockfile_only {
        member.declaration.requirement.clone()
    } else {
        format!("={}", member.target)
    };
    let matched = after.dependencies.iter().any(|dep| {
        dep.manifest == member.declaration.manifest
            && group(dep) == member.declaration.group
            && dep.name == member.declaration.name
            && dep.requirement == expected_requirement
            && dep.version == member.target
    });
    if !matched
        || after.input_sha256.len() != report.files.len()
        || after.input_sha256.iter().any(|(path, hash)| {
            report
                .files
                .get(path)
                .is_none_or(|file| file.after != *hash)
        })
    {
        return Err(fail(
            "Cargo verified patch does not match its resolution evidence",
        ));
    }
    Ok(())
}
