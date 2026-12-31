//! Bounded, read-only local Python and npm/TypeScript discovery. Repository code is never executed.
use cap_std::{
    ambient_authority,
    fs::{Dir, DirEntry, FileType, ReadDir},
};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};
use thiserror::Error;
use upkeep_core::{Diagnostic, DiagnosticCode, Ecosystem, ScanReport};

mod cargo_inventory;
pub use cargo_inventory::{CargoDependency, CargoError, CargoInventory, cargo_inventory};
mod inventory;
mod repository;
pub use inventory::{inventory, inventory_with_exclusions};
pub use repository::{RepositoryInventory, repository_inventory};
mod npm;
mod pnpm;
pub use pnpm::{
    PnpmDependency, PnpmError, PnpmInventory, pnpm_inventory, pnpm_preparation_lock,
    pnpm_preparation_workspace, pnpm_workspace_requires_skill_control,
};
mod python;
mod python_groups;
mod uv_inventory;
pub mod workflow_pins;

/// Maximum bytes read from one manifest (1 MiB).
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
/// Maximum entry depth including the root. Deeper trees produce a diagnostic.
pub const MAX_DEPTH: usize = 64;
/// Maximum visited entries, including ignored directory entries.
pub const MAX_ENTRIES: usize = 100_000;
/// Maximum manifests parsed per scan (bounds aggregate parse work and output).
pub const MAX_MANIFESTS: usize = 1_000;
/// Maximum requirement bytes before invoking the PEP 508 parser.
pub const MAX_REQUIREMENT_BYTES: usize = 4_096;
/// Aggregate dependency and diagnostic budget for one report.
pub const MAX_RECORDS: usize = 10_000;

/// Failure to establish a local directory scan boundary.
#[derive(Debug, Error)]
pub enum ScanError {
    /// Root could not be canonicalized.
    #[error("cannot access scan root {path}: {source}")]
    Root {
        /// Requested scan directory.
        path: PathBuf,
        /// Underlying filesystem error.
        #[source]
        source: io::Error,
    },
    /// Only directory scans are supported.
    #[error("scan root must be a directory: {0}")]
    NotDirectory(PathBuf),
    /// An exclusion was not a safe relative path.
    #[error("invalid discovery exclusion path")]
    Exclusion,
}

/// Enabled ecosystem adapters for one repository scan.
#[derive(Debug, Clone, Copy)]
pub struct ScanOptions {
    /// Discover PEP 621 pyproject.toml dependency sections.
    pub python: bool,
    /// Discover npm package.json sections for TypeScript/JavaScript projects.
    pub npm: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            python: true,
            npm: true,
        }
    }
}

/// Discover Python and npm/TypeScript dependencies without following repository symlinks.
///
/// Manifest failures accumulate as diagnostics; a nonempty list means incomplete discovery.
pub fn scan(path: &Path) -> Result<ScanReport, ScanError> {
    scan_with_options(path, ScanOptions::default())
}

/// Discover only the explicitly enabled ecosystems. Even an empty selection validates the root.
pub fn scan_with_options(path: &Path, options: ScanOptions) -> Result<ScanReport, ScanError> {
    scan_with_exclusions(path, options, &[])
}

/// Discover enabled ecosystems while skipping explicit relative files and subtrees.
pub fn scan_with_exclusions(
    path: &Path,
    options: ScanOptions,
    exclusions: &[PathBuf],
) -> Result<ScanReport, ScanError> {
    let (root, directory) = open_root(path)?;
    scan_directory(
        &directory,
        root,
        options,
        exclusions,
        (|_| {}, |_| true, |_, _| {}),
    )
}

fn open_root(path: &Path) -> Result<(PathBuf, Dir), ScanError> {
    let root = path.canonicalize().map_err(|source| ScanError::Root {
        path: path.to_owned(),
        source,
    })?;
    if !root.is_dir() {
        return Err(ScanError::NotDirectory(root));
    }
    let directory =
        Dir::open_ambient_dir(&root, ambient_authority()).map_err(|source| ScanError::Root {
            path: root.clone(),
            source,
        })?;
    Ok((root, directory))
}

fn scan_directory(
    directory: &Dir,
    root: PathBuf,
    options: ScanOptions,
    exclusions: &[PathBuf],
    (mut excluded, mut candidate, mut observe): (
        impl FnMut(PathBuf),
        impl FnMut(&Path) -> bool,
        impl FnMut(&Path, &str),
    ),
) -> Result<ScanReport, ScanError> {
    if exclusions.len() > 128
        || exclusions.iter().any(|path| {
            path.as_os_str().is_empty()
                || path
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
        })
    {
        return Err(ScanError::Exclusion);
    }
    if !options.python && !options.npm {
        return Ok(ScanReport::default());
    }
    walk_manifests(
        directory,
        root,
        exclusions,
        |path| {
            let ecosystem = selected_manifest(path, options, &mut excluded)?;
            candidate(path).then_some(ecosystem)
        },
        |path, ecosystem, report| parse_file(directory, path, ecosystem, report, &mut observe),
    )
}

fn walk_manifests<T>(
    directory: &Dir,
    root: PathBuf,
    exclusions: &[PathBuf],
    mut select: impl FnMut(&Path) -> Option<T>,
    mut visit: impl FnMut(PathBuf, T, &mut ScanReport),
) -> Result<ScanReport, ScanError> {
    let entries = directory
        .entries()
        .map_err(|source| ScanError::Root { path: root, source })?;
    let mut report = ScanReport::default();
    // One streaming iterator per depth; no unbounded directory collection or recursion.
    let mut stack = vec![(PathBuf::new(), entries)];
    let mut visited = 0;
    while let Some((parent, entries)) = stack.last_mut() {
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        visited += 1;
        if scan_limit_reached(visited, &mut report) {
            break;
        }
        let Some((relative, kind)) = inspect_entry(parent, entry, exclusions, &mut report) else {
            continue;
        };
        if kind.is_dir() {
            descend(directory, relative, &mut stack, &mut report);
            continue;
        }
        let Some(selection) = select(&relative) else {
            continue;
        };
        if !kind.is_file() {
            diagnostic(
                &mut report,
                &relative,
                DiagnosticCode::Unsupported,
                "manifest must be a regular file; symlinks are not followed",
            );
            continue;
        }
        if report.manifests.len() >= MAX_MANIFESTS {
            diagnostic(
                &mut report,
                &relative,
                DiagnosticCode::Limit,
                "manifest limit exceeded (1000); scan a smaller directory",
            );
            break;
        }
        visit(relative, selection, &mut report);
    }
    report.sort();
    Ok(report)
}

fn scan_limit_reached(visited: usize, report: &mut ScanReport) -> bool {
    if visited > MAX_ENTRIES {
        diagnostic(
            report,
            Path::new("."),
            DiagnosticCode::Limit,
            "entry limit exceeded (100000); scan a smaller directory",
        );
        return true;
    }
    // The next entry may be a lockfile or another ignored path. Only an
    // attempted extra record can exhaust the inclusive discovery budget.
    report.dependencies.len() + report.diagnostics.len() > MAX_RECORDS
}

fn excluded_path(path: &Path, exclusions: &[PathBuf]) -> bool {
    exclusions.iter().any(|excluded| path.starts_with(excluded))
}

fn inspect_entry(
    parent: &Path,
    entry: io::Result<DirEntry>,
    exclusions: &[PathBuf],
    report: &mut ScanReport,
) -> Option<(PathBuf, FileType)> {
    let entry = match entry {
        Ok(entry) => entry,
        Err(_) => {
            diagnostic(
                report,
                parent,
                DiagnosticCode::Filesystem,
                "cannot traverse entry; check filesystem permissions",
            );
            return None;
        }
    };
    let relative = parent.join(entry.file_name());
    if excluded_path(&relative, exclusions) {
        return None;
    }
    if relative.to_str().is_none() {
        diagnostic(
            report,
            Path::new("."),
            DiagnosticCode::Unsupported,
            "a non-UTF-8 path was skipped; rename it for portable reporting",
        );
        return None;
    }
    let kind = match entry.file_type() {
        Ok(kind) => kind,
        Err(_) => {
            diagnostic(
                report,
                &relative,
                DiagnosticCode::Filesystem,
                "cannot inspect filesystem entry",
            );
            return None;
        }
    };
    Some((relative, kind))
}

fn descend(
    directory: &Dir,
    relative: PathBuf,
    stack: &mut Vec<(PathBuf, ReadDir)>,
    report: &mut ScanReport,
) {
    if relative.file_name().is_some_and(ignored_directory) {
        return;
    }
    if stack.len() >= MAX_DEPTH {
        diagnostic(
            report,
            &relative,
            DiagnosticCode::Limit,
            "depth limit exceeded (64); scan a smaller directory",
        );
        return;
    }
    // Every lookup is relative to the original capability, including after renames.
    match directory.read_dir(&relative) {
        Ok(entries) => stack.push((relative, entries)),
        Err(_) => diagnostic(
            report,
            &relative,
            DiagnosticCode::Filesystem,
            "cannot traverse directory within scan boundary",
        ),
    }
}

fn selected_manifest(
    path: &Path,
    options: ScanOptions,
    excluded: &mut impl FnMut(PathBuf),
) -> Option<Ecosystem> {
    match path.file_name()?.to_str()? {
        "pyproject.toml" if options.python => Some(Ecosystem::Python),
        "package.json" if options.npm => Some(Ecosystem::Npm),
        "pyproject.toml" | "package.json" => {
            excluded(path.to_owned());
            None
        }
        _ => None,
    }
}

fn parse_file(
    directory: &Dir,
    relative: PathBuf,
    ecosystem: Ecosystem,
    report: &mut ScanReport,
    observe: &mut impl FnMut(&Path, &str),
) {
    report.manifests.push(relative.clone());
    tracing::debug!(manifest = ?relative, "parsing dependency manifest");
    match read_manifest(directory, &relative) {
        Ok(contents) => {
            observe(&relative, &contents);
            match ecosystem {
                Ecosystem::Python => python::parse_manifest(&contents, &relative, report),
                Ecosystem::Npm => npm::parse_manifest(&contents, &relative, report),
                Ecosystem::Cargo => diagnostic(
                    report,
                    &relative,
                    DiagnosticCode::Unsupported,
                    "use dedicated Cargo inventory",
                ),
            }
        }
        Err((code, message)) => diagnostic(report, &relative, code, message),
    }
}

fn ignored_directory(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(
            ".git"
                | ".hg"
                | ".svn"
                | ".venv"
                | "venv"
                | "env"
                | ".env"
                | "node_modules"
                | "target"
                | "build"
                | "dist"
                | "__pycache__"
                | ".tox"
                | ".nox"
                | ".mypy_cache"
                | ".pytest_cache"
                | ".ruff_cache"
                | ".cache"
                | "site-packages"
        )
    )
}

fn read_manifest(directory: &Dir, path: &Path) -> Result<String, (DiagnosticCode, &'static str)> {
    let filesystem = |message| (DiagnosticCode::Filesystem, message);
    let metadata = directory
        .symlink_metadata(path)
        .map_err(|_| filesystem("cannot inspect manifest"))?;
    if !metadata.is_file() {
        return Err(filesystem("manifest is not a regular file"));
    }
    let file = directory.open(path).map_err(|_| {
        filesystem("cannot open manifest within scan boundary; check filesystem permissions")
    })?;
    if !file
        .metadata()
        .map_err(|_| filesystem("cannot inspect opened manifest"))?
        .is_file()
    {
        return Err(filesystem("opened manifest is not a regular file"));
    }
    let mut contents = String::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_string(&mut contents)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::InvalidData {
                (
                    DiagnosticCode::InvalidManifest,
                    "manifest must contain valid UTF-8",
                )
            } else {
                filesystem("cannot read manifest")
            }
        })?;
    if contents.len() as u64 > MAX_MANIFEST_BYTES {
        return Err((DiagnosticCode::Limit, "manifest exceeds the 1 MiB limit"));
    }
    Ok(contents)
}

fn diagnostic(report: &mut ScanReport, path: &Path, code: DiagnosticCode, message: &str) {
    let used = report.dependencies.len() + report.diagnostics.len();
    if used > MAX_RECORDS {
        return;
    }
    let (code, message) = if used == MAX_RECORDS {
        (
            DiagnosticCode::Limit,
            "report limit exceeded (10000 records); scan a smaller directory",
        )
    } else {
        (code, message)
    };
    report.diagnostics.push(Diagnostic {
        manifest: path.to_owned(),
        code,
        message: message.to_owned(),
    });
}

#[cfg(test)]
mod record_limits {
    use super::*;

    #[test]
    fn a_lockfile_after_the_last_declaration_does_not_cost_a_record() {
        let mut report = ScanReport::default();
        let names = (0..MAX_RECORDS)
            .map(|i| format!(r#""lib-{i}":"1.0.0""#))
            .collect::<Vec<_>>()
            .join(",");
        let manifest = format!(r#"{{"dependencies":{{{names}}}}}"#);
        npm::parse_manifest(&manifest, Path::new("package.json"), &mut report);
        assert_eq!(report.dependencies.len(), MAX_RECORDS);
        assert!(!scan_limit_reached(2, &mut report));
        assert!(report.diagnostics.is_empty());
        npm::parse_manifest(
            r#"{"dependencies":{"another":"1"}}"#,
            Path::new("nested/package.json"),
            &mut report,
        );
        assert!(scan_limit_reached(3, &mut report));
        assert_eq!(report.dependencies.len(), MAX_RECORDS);
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(report.diagnostics[0].code, DiagnosticCode::Limit);
        report.diagnostics.clear();
        for _ in 0..2 {
            diagnostic(
                &mut report,
                Path::new("bad"),
                DiagnosticCode::InvalidManifest,
                "bad",
            );
        }
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(report.diagnostics[0].code, DiagnosticCode::Limit);
    }
}
