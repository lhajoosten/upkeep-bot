//! Serializable discovery domain; no filesystem, registry, or process operations.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub mod portable_path;

/// Implemented package ecosystems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ecosystem {
    /// Python distributions with PEP 508 requirements and PEP 440 versions.
    Python,
    /// npm packages used by TypeScript and JavaScript projects.
    Npm,
    /// Rust crates resolved by Cargo.
    Cargo,
}

/// One static dependency declaration. No resolution or update eligibility is implied.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Dependency {
    /// Path relative to the scan root.
    #[serde(serialize_with = "portable_path::path")]
    pub manifest: PathBuf,
    /// Manifest section, such as `project`, `optional:<extra>` or `dependency-group:<name>`.
    pub group: String,
    /// Normalized distribution name.
    pub name: String,
    /// Package versioning ecosystem.
    pub ecosystem: Ecosystem,
    /// Original ecosystem declaration (PEP 508 string or npm dependency value).
    pub requirement: String,
    /// Ecosystem-specific constraint; `None` means unconstrained.
    pub constraint: Option<String>,
}

/// Stable diagnostic categories for consumers of JSON output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCode {
    /// Unsupported static format, dynamic field, or direct reference.
    Unsupported,
    /// Invalid TOML or dependency section types.
    InvalidManifest,
    /// Invalid PEP 508 requirement.
    InvalidDependency,
    /// An adjacent supported lockfile was absent.
    MissingLockfile,
    /// A filesystem entry could not be read safely.
    Filesystem,
    /// Discovery exceeded a resource limit.
    Limit,
}

/// An incomplete or failed part of discovery, without echoing repository contents.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Diagnostic {
    /// Affected path relative to scan root.
    #[serde(serialize_with = "portable_path::path")]
    pub manifest: PathBuf,
    /// Machine-readable category.
    pub code: DiagnosticCode,
    /// Actionable explanation, excluding raw dependency strings and URLs.
    pub message: String,
}

/// Deterministic report; any diagnostic means discovery is incomplete.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct ScanReport {
    /// Sorted relative paths of discovered manifests, including failed parses.
    #[serde(serialize_with = "portable_path::paths")]
    pub manifests: Vec<PathBuf>,
    /// Dependencies sorted by manifest, group, name, and declaration.
    pub dependencies: Vec<Dependency>,
    /// Sorted diagnostics. Empty means discovery completed successfully.
    pub diagnostics: Vec<Diagnostic>,
}

impl ScanReport {
    /// Sort all collections independently of filesystem enumeration order.
    pub fn sort(&mut self) {
        self.manifests.sort();
        self.dependencies.sort();
        self.diagnostics.sort();
    }
}
pub mod planning;

/// Observed package installation from a supported lockfile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct ResolvedPackage {
    /// Lockfile relative to the repository.
    #[serde(serialize_with = "portable_path::path")]
    pub lockfile: PathBuf,
    /// Package-manager-specific identity within that lockfile.
    pub location: String,
    /// Registry package name.
    pub name: String,
    /// Exact resolved version from the lockfile.
    pub version: String,
    /// Direct declarations matched against lockfile ownership and constraints.
    pub declarations: Vec<Dependency>,
}

/// Resolution problem with both its owning manifest and affected input path.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct InventoryDiagnostic {
    /// Declaration source whose lockfile coverage was affected.
    #[serde(serialize_with = "portable_path::path")]
    pub owner: PathBuf,
    /// Failed input, diagnostic category and explanation.
    #[serde(flatten)]
    pub diagnostic: Diagnostic,
}

/// Read-only inventory with explicit resolution coverage.
#[derive(Debug, Default, Serialize)]
pub struct Inventory {
    /// SHA-256 of the exact manifest and lockfile bytes consumed by inventory.
    #[serde(serialize_with = "portable_path::map")]
    pub input_sha256: std::collections::BTreeMap<PathBuf, String>,
    /// Declaration report, including discovery diagnostics.
    pub discovery: ScanReport,
    /// Ecosystems excluded explicitly by the selected configuration.
    pub excluded_ecosystems: Vec<Ecosystem>,
    /// Manifest paths encountered for disabled ecosystems during traversal.
    #[serde(serialize_with = "serialize_portable_paths")]
    pub excluded_manifests: Vec<PathBuf>,
    /// Enabled manifest candidates, including entries rejected before parsing.
    #[serde(skip)]
    pub manifest_candidates: std::collections::BTreeSet<PathBuf>,
    /// Number of excluded paths beyond the per-report path limit.
    pub excluded_manifests_omitted: usize,
    /// Lockfiles opened by the inventory reader.
    #[serde(serialize_with = "portable_path::paths")]
    pub lockfiles: Vec<PathBuf>,
    /// Verified package records, ordered by lockfile and location.
    pub resolved: Vec<ResolvedPackage>,
    /// Resolution evidence that was unavailable or could not be validated.
    pub diagnostics: Vec<InventoryDiagnostic>,
}

impl Inventory {
    /// Whether both declaration discovery and resolution coverage succeeded.
    pub fn complete(&self) -> bool {
        self.discovery.diagnostics.is_empty() && self.diagnostics.is_empty()
    }
}

/// Per-project inventory result, ordered by severity when several gaps apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
    /// Manager disabled by configuration.
    Excluded,
    /// Both declaration and resolution inputs were inventoried.
    Completed,
    /// A supported adjacent lockfile was absent.
    MissingLockfile,
    /// A declaration or input format could not be interpreted.
    Unsupported,
    /// A read, parse, consistency or resource check failed.
    Failed,
}

impl Inventory {
    /// Classify each observed project. Unattributable traversal gaps stay in discovery diagnostics.
    pub fn project_coverage(&self) -> std::collections::BTreeMap<String, CoverageStatus> {
        use CoverageStatus::*;
        let mut projects: std::collections::BTreeMap<_, _> = self
            .discovery
            .manifests
            .iter()
            .map(|m| (portable_path(m), Completed))
            .chain(
                self.excluded_manifests
                    .iter()
                    .map(|m| (portable_path(m), Excluded)),
            )
            .collect();
        let discovery = self
            .discovery
            .diagnostics
            .iter()
            .filter(|d| {
                self.manifest_candidates.contains(&d.manifest)
                    || self.discovery.manifests.contains(&d.manifest)
            })
            .map(|d| (portable_path(&d.manifest), d.code));
        for (owner, code) in discovery.chain(
            self.diagnostics
                .iter()
                .map(|d| (portable_path(&d.owner), d.diagnostic.code)),
        ) {
            let status = match code {
                DiagnosticCode::MissingLockfile => MissingLockfile,
                DiagnosticCode::Unsupported => Unsupported,
                _ => Failed,
            };
            let entry = projects.entry(owner).or_insert(status);
            *entry = (*entry).max(status);
        }
        projects
    }

    /// Declarations for which inventory has no verified installation.
    pub fn declaration_only(&self) -> Vec<&Dependency> {
        let matched: std::collections::BTreeSet<_> =
            self.resolved.iter().flat_map(|p| &p.declarations).collect();
        self.discovery
            .dependencies
            .iter()
            .filter(|d| !matched.contains(d))
            .collect()
    }
}

// Paths supplied by discovery are UTF-8 and relative. Joining components keeps
// Windows separators portable without changing literal backslashes on Unix.
fn portable_path(path: &std::path::Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn serialize_portable_paths<S: serde::Serializer>(
    paths: &[PathBuf],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::Serialize;
    paths
        .iter()
        .map(|path| portable_path(path))
        .collect::<Vec<_>>()
        .serialize(serializer)
}
