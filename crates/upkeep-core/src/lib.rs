//! Serializable discovery domain; no filesystem, registry, or process operations.
use serde::Serialize;
use std::path::PathBuf;

/// Implemented package ecosystems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ecosystem {
    /// Python distributions with PEP 508 requirements and PEP 440 versions.
    Python,
    /// npm packages used by TypeScript and JavaScript projects.
    Npm,
}

/// One static dependency declaration. No resolution or update eligibility is implied.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Dependency {
    /// Path relative to the scan root.
    pub manifest: PathBuf,
    /// Manifest section: `project` or `optional:<extra>`.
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
    /// A filesystem entry could not be read safely.
    Filesystem,
    /// Discovery exceeded a resource limit.
    Limit,
}

/// An incomplete or failed part of discovery, without echoing repository contents.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Diagnostic {
    /// Affected path relative to scan root.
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
