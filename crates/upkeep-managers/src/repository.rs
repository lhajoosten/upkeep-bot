//! Read-only cross-manager ownership. A partial result is never update authority.
use super::{
    MAX_RECORDS, ScanError, ScanOptions, cargo_inventory,
    inventory::{self, issue},
    pnpm,
};
use cap_std::fs::Dir;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use upkeep_core::{Diagnostic, DiagnosticCode, portable_path};

#[derive(Debug, Serialize)]
struct Project {
    manager: &'static str,
    #[serde(serialize_with = "portable_path::path")]
    root: PathBuf,
    #[serde(serialize_with = "portable_path::path")]
    lockfile: PathBuf,
    #[serde(serialize_with = "portable_path::paths")]
    manifests: Vec<PathBuf>,
    declarations: usize,
}

/// Coverage for explicitly requested repository discovery, independent of policy selection.
#[derive(Debug, Serialize)]
pub struct RepositoryInventory {
    schema_version: u8,
    selection_ran: bool,
    /// False when ownership, inputs or coverage could not be verified.
    pub complete: bool,
    projects: Vec<Project>,
    #[serde(serialize_with = "portable_path::paths")]
    excluded_paths: Vec<PathBuf>,
    #[serde(serialize_with = "portable_path::map")]
    input_sha256: BTreeMap<PathBuf, String>,
    diagnostics: Vec<Diagnostic>,
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new(""))
}
fn project(
    manager: &'static str,
    lockfile: PathBuf,
    manifests: Vec<PathBuf>,
    declarations: usize,
) -> Project {
    let root = parent(&lockfile);
    let root = if root.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        root.into()
    };
    Project {
        manager,
        root,
        lockfile,
        manifests,
        declarations,
    }
}
impl RepositoryInventory {
    fn workspace(&mut self, dir: &Dir, lock: &Path) -> Result<Project, String> {
        let root = parent(lock);
        if lock.ends_with("Cargo.lock") {
            let cargo = cargo_inventory::inventory_at(dir, root, &self.excluded_paths)
                .map_err(|e| e.to_string())?;
            self.input_sha256.extend(cargo.input_sha256);
            return Ok(project(
                "cargo",
                lock.into(),
                cargo.manifests,
                cargo.dependencies.len(),
            ));
        }
        let nested = dir
            .open_dir(if root.as_os_str().is_empty() {
                Path::new(".")
            } else {
                root
            })
            .map_err(|_| "cannot open pnpm workspace")?;
        let exclusions = self
            .excluded_paths
            .iter()
            .filter_map(|p| p.strip_prefix(root).ok().map(Path::to_owned))
            .collect::<Vec<_>>();
        let pnpm =
            pnpm::inventory_at(root.into(), nested, &exclusions).map_err(|e| e.to_string())?;
        self.input_sha256.extend(
            pnpm.input_sha256
                .into_iter()
                .map(|(p, v)| (root.join(p), v)),
        );
        Ok(project(
            "pnpm",
            lock.into(),
            pnpm.manifests.into_iter().map(|p| root.join(p)).collect(),
            pnpm.dependencies.len(),
        ))
    }
    fn workspaces(&mut self, dir: &Dir, markers: &[PathBuf]) -> BTreeSet<PathBuf> {
        let mut owners = BTreeSet::new();
        let locks: BTreeSet<_> = markers
            .iter()
            .filter(|p| !p.ends_with("Cargo.toml"))
            .map(|p| {
                if p.ends_with("pnpm-workspace.yaml") {
                    p.with_file_name("pnpm-lock.yaml")
                } else {
                    p.clone()
                }
            })
            .collect();
        for (i, lock) in locks.iter().enumerate() {
            if i >= 32 {
                self.diagnostics.push(issue(
                    lock,
                    DiagnosticCode::Limit,
                    "workspace limit exceeded",
                ));
                break;
            }
            match self.workspace(dir, lock) {
                Ok(info) if info.manifests.iter().any(|p| owners.contains(p)) => {
                    self.diagnostics.push(issue(
                        lock,
                        DiagnosticCode::Unsupported,
                        "overlapping workspace owners",
                    ))
                }
                Ok(info) => {
                    owners.extend(info.manifests.iter().cloned());
                    self.projects.push(info);
                }
                Err(reason) => {
                    if lock.ends_with("pnpm-lock.yaml") {
                        owners.insert(lock.with_file_name("package.json"));
                    }
                    self.diagnostics
                        .push(issue(lock, DiagnosticCode::Unsupported, &reason));
                }
            }
        }
        for manifest in markers
            .iter()
            .filter(|p| p.ends_with("Cargo.toml") && !owners.contains(*p))
        {
            self.diagnostics.push(issue(
                manifest,
                DiagnosticCode::MissingLockfile,
                "no verified Cargo.lock owner",
            ));
        }
        owners
    }
    fn ordinary(&mut self, inventory: upkeep_core::Inventory) {
        self.input_sha256.extend(inventory.input_sha256);
        self.diagnostics.extend(inventory.discovery.diagnostics);
        self.diagnostics
            .extend(inventory.diagnostics.into_iter().map(|d| d.diagnostic));
        let mut counts = BTreeMap::new();
        for dep in inventory.discovery.dependencies {
            *counts.entry(dep.manifest).or_insert(0) += 1;
        }
        for manifest in inventory.discovery.manifests {
            let (manager, name) = if manifest.ends_with("package.json") {
                ("npm", "package-lock.json")
            } else {
                ("uv", "uv.lock")
            };
            let n = counts.get(&manifest).copied().unwrap_or_default();
            self.projects.push(project(
                manager,
                manifest.with_file_name(name),
                vec![manifest],
                n,
            ));
        }
    }
}
/// Inventory all four managers, without policy selection, subprocesses or registry calls.
pub fn repository_inventory(
    path: &Path,
    exclusions: &[PathBuf],
) -> Result<RepositoryInventory, ScanError> {
    let (root, dir) = super::open_root(path)?;
    let markers = super::walk_manifests(
        &dir,
        root.clone(),
        exclusions,
        |p| {
            matches!(
                p.file_name()?.to_str()?,
                "Cargo.toml" | "Cargo.lock" | "pnpm-lock.yaml" | "pnpm-workspace.yaml"
            )
            .then_some(())
        },
        |path, (), report| report.manifests.push(path),
    )?;
    let mut report = RepositoryInventory {
        schema_version: 1,
        selection_ran: false,
        complete: false,
        projects: vec![],
        excluded_paths: exclusions.to_vec(),
        input_sha256: BTreeMap::new(),
        diagnostics: markers.diagnostics,
    };
    let owners = report.workspaces(&dir, &markers.manifests);
    report.ordinary(inventory::inventory_at(
        root,
        dir,
        ScanOptions::default(),
        exclusions,
        &owners,
    )?);
    report.projects.sort_by(|a, b| a.lockfile.cmp(&b.lockfile));
    if report
        .projects
        .iter()
        .map(|p| p.declarations)
        .sum::<usize>()
        > MAX_RECORDS
    {
        report.diagnostics.push(issue(
            Path::new("."),
            DiagnosticCode::Limit,
            "repository declaration budget exceeded",
        ));
    }
    report.diagnostics.sort();
    report.complete = report.diagnostics.is_empty();
    Ok(report)
}
