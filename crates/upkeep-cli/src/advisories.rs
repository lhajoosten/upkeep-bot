//! Match a bounded, operator-supplied Trivy filesystem report to local lockfile evidence.
pub(crate) mod cargo;
pub(crate) mod leaf;
use super::{Failure, digest_bytes, local_inventory, pr_context::read};
use clap::Args as ClapArgs;
use pep508_rs::{PackageName, pep440_rs::Version as PythonVersion};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
};
use upkeep_core::{Ecosystem, ResolvedPackage};

#[derive(ClapArgs)]
pub(super) struct Args {
    /// Repository root whose lockfiles were scanned.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// JSON from a successful Trivy filesystem scan with package inventory enabled.
    #[arg(long)]
    report: PathBuf,
    /// Evaluate repository advisory deferrals at this instant.
    #[arg(long)]
    as_of: Option<jiff::Timestamp>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Report {
    schema_version: u32,
    trivy: Option<Scanner>,
    artifact_type: String,
    #[serde(default)]
    results: Vec<ScanResult>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Scanner {
    version: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ScanResult {
    target: PathBuf,
    class: String,
    #[serde(rename = "Type", default)]
    kind: String,
    packages: Option<Vec<Package>>,
    #[serde(default)]
    vulnerabilities: Vec<Vulnerability>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Package {
    name: String,
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Vulnerability {
    #[serde(rename = "VulnerabilityID")]
    id: String,
    pkg_name: String,
    installed_version: String,
    #[serde(default)]
    fixed_version: String,
    severity: Severity,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "UPPERCASE")]
pub(super) enum Severity {
    Critical,
    High,
    Medium,
    Low,
    Unknown,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Version {
    Python(PythonVersion),
    // npm build metadata identifies a distinct publication even with equal precedence.
    Npm(String),
    Cargo(semver::Version),
}
pub(super) fn version(ecosystem: Ecosystem, value: &str) -> Result<Version, Failure> {
    if value.len() > 256
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".!_+-".contains(&b))
    {
        return Err(Failure::new(
            4,
            "invalid package version in advisory evidence",
        ));
    }
    let parsed = match ecosystem {
        Ecosystem::Python => value.parse().ok().map(Version::Python),
        Ecosystem::Cargo => semver::Version::parse(value).ok().map(Version::Cargo),
        Ecosystem::Npm => node_semver::Version::parse(value).ok().map(|v| {
            let canonical = v.to_string();
            let core = canonical
                .split_once('+')
                .map_or(canonical.as_str(), |(core, _)| core);
            let identity = match value.split_once('+') {
                Some((_, build)) => format!("{core}+{build}"),
                None => core.to_owned(),
            };
            Version::Npm(identity)
        }),
    };
    parsed.ok_or_else(|| Failure::new(4, "invalid package version in advisory evidence"))
}

fn identity(
    ecosystem: Ecosystem,
    name: &str,
    installed: &str,
) -> Result<(String, Version), Failure> {
    let name = match ecosystem {
        Ecosystem::Python => name
            .parse::<PackageName>()
            .map_err(|_| Failure::new(4, "invalid Python package identity"))?
            .to_string(),
        Ecosystem::Npm
            if !name.is_empty()
                && name.len() <= 214
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"@/_-~.".contains(&b)) =>
        {
            name.to_owned()
        }
        _ => return Err(Failure::new(4, "invalid npm package identity")),
    };
    Ok((name, version(ecosystem, installed)?))
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Finding {
    severity: Severity,
    #[serde(serialize_with = "upkeep_core::portable_path::path")]
    lockfile: PathBuf,
    name: String,
    installed_version: String,
    advisory: String,
    reported_fixes: BTreeSet<String>,
    fix_evidence: &'static str,
    match_status: &'static str,
    location: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    deferrals: Vec<super::plan::MatchedRule>,
}

fn inspect_result(
    result: ScanResult,
    ecosystem: Ecosystem,
    installed: &[&ResolvedPackage],
    findings: &mut BTreeSet<Finding>,
    diagnostics: &mut BTreeSet<(PathBuf, &'static str)>,
) -> Result<(), Failure> {
    let mut index = BTreeMap::new();
    for package in installed {
        index
            .entry(identity(ecosystem, &package.name, &package.version)?)
            .or_insert_with(Vec::new)
            .push(*package);
    }
    let mut scanned = BTreeSet::new();
    if let Some(packages) = result.packages {
        for package in packages {
            scanned.insert(identity(ecosystem, &package.name, &package.version)?);
        }
    } else {
        diagnostics.insert((result.target.clone(), "missing_scanner_package_list"));
    }
    if index.keys().any(|key| !scanned.contains(key)) {
        diagnostics.insert((
            result.target.clone(),
            "installed_package_missing_from_report",
        ));
    }
    for vuln in result.vulnerabilities {
        findings.insert(match_finding(
            vuln,
            ecosystem,
            &index,
            &result.target,
            diagnostics,
        )?);
    }
    Ok(())
}

fn match_finding(
    vuln: Vulnerability,
    ecosystem: Ecosystem,
    index: &BTreeMap<(String, Version), Vec<&ResolvedPackage>>,
    target: &Path,
    diagnostics: &mut BTreeSet<(PathBuf, &'static str)>,
) -> Result<Finding, Failure> {
    if vuln.id.is_empty()
        || vuln.id.len() > 128
        || !vuln
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(Failure::new(4, "invalid advisory ID"));
    }
    let key = identity(ecosystem, &vuln.pkg_name, &vuln.installed_version)?;
    let (status, location) = match index.get(&key).map(Vec::as_slice) {
        Some([p]) => (
            if p.declarations.is_empty() {
                "transitive"
            } else {
                "direct"
            },
            Some(p.location.clone()),
        ),
        Some(_) => ("ambiguous", None),
        None => ("unmatched", None),
    };
    if location.is_none() {
        diagnostics.insert((target.to_owned(), "finding_without_unique_resolution"));
    }
    let (fixes, fix_evidence) = reported_fixes(ecosystem, &vuln.fixed_version);
    if fix_evidence == "incomplete" {
        diagnostics.insert((target.to_owned(), "unrecognized_fix_version"));
    }
    Ok(Finding {
        deferrals: Vec::new(),
        severity: vuln.severity,
        lockfile: target.to_owned(),
        name: key.0,
        installed_version: vuln.installed_version,
        advisory: vuln.id,
        reported_fixes: fixes,
        fix_evidence,
        match_status: status,
        location,
    })
}

fn reported_fixes(ecosystem: Ecosystem, versions: &str) -> (BTreeSet<String>, &'static str) {
    let mut fixes = BTreeSet::new();
    let mut fix_evidence = "none_reported";
    if !versions.trim().is_empty() {
        fix_evidence = "reported";
        for fix in versions.split(',').map(str::trim) {
            if version(ecosystem, fix).is_ok() {
                fixes.insert(fix.to_owned());
            } else {
                fix_evidence = "incomplete";
            }
        }
    }
    (fixes, fix_evidence)
}

#[derive(Serialize)]
pub(super) struct Assessment {
    pub(super) complete: bool,
    scanner_version: Option<String>,
    pub(super) report_sha256: String,
    findings: BTreeSet<Finding>,
    diagnostics: Vec<AssessmentDiagnostic>,
    #[serde(skip)]
    resolved: Vec<ResolvedPackage>,
}

#[derive(Serialize)]
struct AssessmentDiagnostic {
    code: &'static str,
    #[serde(serialize_with = "upkeep_core::portable_path::optional_path")]
    lockfile: Option<PathBuf>,
}

pub(super) type AdvisoryIds = BTreeMap<String, Severity>;
pub(super) type Fixes = BTreeMap<Version, AdvisoryIds>;
type Locations = BTreeMap<PathBuf, BTreeMap<String, Fixes>>;

impl Assessment {
    pub(super) fn apply_deferrals(&mut self, config: &upkeep_config::Config, now: jiff::Timestamp) {
        self.findings = std::mem::take(&mut self.findings)
            .into_iter()
            .map(|mut finding| {
                let (ecosystem, manifest) = if finding.lockfile.ends_with("uv.lock") {
                    ("python", "pyproject.toml")
                } else {
                    ("npm", "package.json")
                };
                let manifest = finding.lockfile.with_file_name(manifest);
                let path = manifest
                    .iter()
                    .map(|s| s.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                finding.deferrals = config
                    .package_exceptions(ecosystem, &finding.name, &path)
                    .into_iter()
                    .filter(|rule| rule.advisory() == Some(finding.advisory.as_str()))
                    .map(|rule| super::plan::MatchedRule::new(rule, now))
                    .collect();
                finding
            })
            .collect();
    }
    /// Index reported fixes by their unique installation within a particular lockfile.
    pub(super) fn fixes(&self) -> Result<Locations, Failure> {
        let mut index = Locations::new();
        for finding in &self.findings {
            let Some(location) = &finding.location else {
                continue;
            };
            let ecosystem = if finding.lockfile.ends_with("uv.lock") {
                Ecosystem::Python
            } else {
                Ecosystem::Npm
            };
            let versions = index
                .entry(finding.lockfile.clone())
                .or_default()
                .entry(location.clone())
                .or_default();
            for fix in &finding.reported_fixes {
                versions
                    .entry(version(ecosystem, fix)?)
                    .or_default()
                    .entry(finding.advisory.clone())
                    .and_modify(|severity| *severity = (*severity).min(finding.severity))
                    .or_insert(finding.severity);
            }
        }
        Ok(index)
    }

    pub(super) fn verified_targets(
        &self,
        lockfile: &Path,
        dep: &upkeep_core::Dependency,
        baseline: &str,
        target: &str,
    ) -> Result<BTreeSet<&str>, Failure> {
        let baseline = version(dep.ecosystem, baseline)?;
        let target = version(dep.ecosystem, target)?;
        let transitive = leaf::selected(dep);
        let matching: Vec<_> = self
            .resolved
            .iter()
            .filter(|r| {
                r.lockfile == lockfile
                    && if transitive {
                        leaf::matches(r, dep)
                    } else {
                        r.declarations
                            .iter()
                            .any(|d| upkeep_core::planning::same_declaration(d, dep))
                    }
            })
            .collect();
        let [record] = matching.as_slice() else {
            return Err(Failure::new(
                5,
                "selected declaration does not have a unique resolution",
            ));
        };
        if version(dep.ecosystem, &record.version)? != baseline {
            return Err(Failure::new(
                5,
                "selected declaration baseline differs from scan",
            ));
        }
        let mut ids = BTreeSet::new();
        for finding in self.findings.iter().filter(|f| {
            f.lockfile == lockfile
                && f.name == dep.name
                && f.match_status == if transitive { "transitive" } else { "direct" }
                && f.location.as_deref() == Some(record.location.as_str())
        }) {
            if version(dep.ecosystem, &finding.installed_version)? != baseline {
                continue;
            }
            for fix in &finding.reported_fixes {
                if version(dep.ecosystem, fix)? == target {
                    ids.insert(finding.advisory.as_str());
                }
            }
        }
        Ok(ids)
    }

    pub(super) fn remaining(&self, lockfile: &Path, name: &str) -> BTreeSet<String> {
        self.findings
            .iter()
            .filter(|f| f.lockfile == lockfile && f.name == name)
            .map(|f| f.advisory.clone())
            .collect()
    }

    pub(super) fn unresolved(&self) -> Vec<super::pr_context::UnresolvedFinding> {
        self.findings
            .iter()
            .map(|f| super::pr_context::UnresolvedFinding {
                package: f.name.clone(),
                version: f.installed_version.clone(),
                lockfile: f.lockfile.clone(),
                location: f.location.clone(),
                advisory: f.advisory.clone(),
                severity: f.severity,
            })
            .collect()
    }

    pub(super) fn finding_count(&self) -> usize {
        self.findings.len()
    }
}

pub(super) fn assess(
    path: &Path,
    inventory: &upkeep_core::Inventory,
) -> Result<Assessment, Failure> {
    let (results, scanner_version, report_sha256) = read_scanner_report(path)?;
    let mut installed = BTreeMap::new();
    for lock in &inventory.lockfiles {
        installed.insert(lock.as_path(), Vec::new());
    }
    for package in &inventory.resolved {
        installed
            .entry(package.lockfile.as_path())
            .or_default()
            .push(package);
    }
    let mut findings = BTreeSet::new();
    let mut diagnostics = BTreeSet::new();
    check_coverage(results, &installed, &mut findings, &mut diagnostics)?;
    let complete = inventory.complete() && diagnostics.is_empty();
    let diagnostics: Vec<_> = diagnostics
        .into_iter()
        .map(|(target, code)| {
            let lockfile = (!target.as_os_str().is_empty()).then_some(target);
            AssessmentDiagnostic { lockfile, code }
        })
        .collect();
    Ok(Assessment {
        complete,
        scanner_version,
        report_sha256,
        findings,
        diagnostics,
        resolved: inventory.resolved.clone(),
    })
}

pub(super) fn run(args: Args, config: Option<PathBuf>) -> Result<(), Failure> {
    let (config, inventory) = local_inventory(&args.path, config.as_deref())?;
    let mut assessment = assess(&args.report, &inventory)?;
    assessment.apply_deferrals(&config, args.as_of.unwrap_or_else(jiff::Timestamp::now));
    #[derive(Serialize)]
    struct Output<'a> {
        #[serde(flatten)]
        assessment: &'a Assessment,
        inventory_complete: bool,
        #[serde(serialize_with = "upkeep_core::portable_path::map")]
        inputs: &'a BTreeMap<PathBuf, String>,
        discovery_diagnostics: &'a [upkeep_core::Diagnostic],
        inventory_diagnostics: &'a [upkeep_core::InventoryDiagnostic],
    }
    let result = Output {
        assessment: &assessment,
        inventory_complete: inventory.complete(),
        inputs: &inventory.input_sha256,
        discovery_diagnostics: &inventory.discovery.diagnostics,
        inventory_diagnostics: &inventory.diagnostics,
    };
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &result)
        .map_err(|_| Failure::new(1, "cannot write advisory report"))?;
    writeln!(out).map_err(|_| Failure::new(1, "cannot write advisory report"))?;
    if assessment.complete {
        Ok(())
    } else {
        Err(Failure::new(
            4,
            "advisory inventory is incomplete; see scanner, discovery and inventory diagnostics in JSON",
        ))
    }
}

fn read_scanner_report(path: &Path) -> Result<(Vec<ScanResult>, Option<String>, String), Failure> {
    let bytes = read(path, 16 * 1024 * 1024)?;
    let report: Report =
        serde_json::from_slice(&bytes).map_err(|_| Failure::new(4, "invalid Trivy JSON report"))?;
    if report.schema_version != 2
        || !matches!(report.artifact_type.as_str(), "filesystem" | "repository")
    {
        return Err(Failure::new(
            4,
            "expected Trivy schema 2 filesystem or repository report",
        ));
    }
    let scanner_version = report.trivy.and_then(|scanner| scanner.version);
    if let Some(value) = &scanner_version
        && (value.len() > 64 || node_semver::Version::parse(value).is_err())
    {
        return Err(Failure::new(4, "invalid Trivy scanner version"));
    }
    Ok((report.results, scanner_version, digest_bytes(&bytes)))
}

fn check_coverage(
    results: Vec<ScanResult>,
    installed: &BTreeMap<&Path, Vec<&ResolvedPackage>>,
    findings: &mut BTreeSet<Finding>,
    diagnostics: &mut BTreeSet<(PathBuf, &'static str)>,
) -> Result<(), Failure> {
    let mut seen = BTreeSet::new();
    for result in results {
        let Some((ecosystem, expected)) = result.lock_target() else {
            continue;
        };
        let Some(packages) = installed.get(result.target.as_path()) else {
            diagnostics.insert((PathBuf::new(), "unknown_scanner_target"));
            continue;
        };
        if result.target.file_name() != Some(expected.as_ref())
            || !seen.insert(result.target.clone())
        {
            diagnostics.insert((result.target, "conflicting_scanner_target"));
            continue;
        }
        inspect_result(result, ecosystem, packages, findings, diagnostics)?;
    }
    for path in installed.keys().filter(|path| !seen.contains::<Path>(path)) {
        diagnostics.insert((path.to_path_buf(), "unscanned_lockfile"));
    }
    if installed.is_empty() {
        diagnostics.insert((PathBuf::new(), "no_supported_lockfiles"));
    }
    Ok(())
}

impl ScanResult {
    fn lock_target(&self) -> Option<(Ecosystem, &'static str)> {
        match (self.class.as_str(), self.kind.as_str()) {
            ("lang-pkgs", "npm") => Some((Ecosystem::Npm, "package-lock.json")),
            ("lang-pkgs", "uv") => Some((Ecosystem::Python, "uv.lock")),
            _ => None,
        }
    }
}
