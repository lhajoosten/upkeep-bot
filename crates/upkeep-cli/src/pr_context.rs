//! Provider-independent review context for a verified local patch.
use super::Failure;
use clap::Args as ClapArgs;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use upkeep_core::Dependency;

#[derive(Serialize, Deserialize)]
pub(super) struct Prepared {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security: Option<SecurityEvidence>,
    #[serde(default)]
    pub files: std::collections::BTreeMap<PathBuf, FileEvidence>,
    pub schema_version: u32,
    pub base_revision: String,
    pub patch_sha256: String,
    pub resolver_image: String,
    pub update_group: Option<String>,
    pub updates: Vec<Member>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct SecurityEvidence {
    pub scanner_image: String,
    pub planning_report_sha256: String,
    pub before_sha256: String,
    pub after_sha256: String,
    pub checks: Vec<Remediation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved_findings: Option<Vec<UnresolvedFinding>>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct UnresolvedFinding {
    pub package: String,
    pub version: String,
    pub lockfile: PathBuf,
    pub location: Option<String>,
    pub advisory: String,
    pub severity: super::advisories::Severity,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Remediation {
    pub package: String,
    pub lockfile: PathBuf,
    pub baseline: String,
    pub target: String,
    pub cleared: std::collections::BTreeSet<String>,
    pub remaining: std::collections::BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct FileEvidence {
    pub before: String,
    pub after: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Member {
    pub declaration: Dependency,
    pub baseline: String,
    pub target: String,
    pub category: String,
    pub release_notes: Option<String>,
    pub lockfile: PathBuf,
    pub lockfile_only: bool,
}

#[derive(Clone, ClapArgs)]
pub(super) struct Args {
    /// JSON evidence produced by prepare --report.
    #[arg(long)]
    pub(super) report: PathBuf,
    /// Verified Git patch emitted by the same run.
    #[arg(long)]
    pub(super) patch: PathBuf,
    /// Optional repository JSON template containing title and body strings.
    #[arg(long)]
    pub(super) template: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Template {
    title: String,
    body: String,
}

pub(super) fn read(path: &Path, limit: usize) -> Result<Vec<u8>, Failure> {
    let invalid = || Failure::new(5, "cannot read a bounded regular input file");
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| invalid())?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > limit {
        return Err(invalid());
    }
    Ok(bytes)
}

fn plain(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}
fn code(s: &str) -> String {
    use std::fmt::Write as _;
    let mut html = String::from("<code>");
    for c in plain(s).chars() {
        if c.is_ascii_punctuation() {
            let _ = write!(html, "&#{};", u32::from(c));
        } else {
            html.push(c);
        }
    }
    html.push_str("</code>");
    html
}

fn append_text(out: &mut String, text: &str) -> Result<(), Failure> {
    const LIMIT: usize = 1024 * 1024;
    if text.len() > LIMIT.saturating_sub(out.len()) {
        return Err(Failure::new(5, "rendered PR content exceeds 1 MiB"));
    }
    out.push_str(text);
    Ok(())
}

fn append_advisories(
    body: &mut String,
    ids: &std::collections::BTreeSet<String>,
) -> Result<(), Failure> {
    for (index, id) in ids.iter().enumerate() {
        if index != 0 {
            append_text(body, ", ")?;
        }
        append_text(body, &code(id))?;
    }
    append_text(body, ".")
}

fn expand(template: &str, fields: &[(&str, &str)]) -> Result<String, Failure> {
    let invalid = || Failure::new(5, "unknown or malformed PR template placeholder");
    let mut rest = template;
    let mut out = String::new();
    while let Some((prefix, token)) = rest.split_once("{{") {
        if prefix.contains("}}") {
            return Err(invalid());
        }
        let (name, tail) = token.split_once("}}").ok_or_else(invalid)?;
        let (_, value) = fields
            .iter()
            .find(|(field, _)| *field == name.trim())
            .ok_or_else(invalid)?;
        append_text(&mut out, prefix)?;
        append_text(&mut out, value)?;
        rest = tail;
    }
    if rest.contains("}}") {
        return Err(invalid());
    }
    append_text(&mut out, rest)?;
    Ok(out)
}

pub(super) fn render(
    args: &Args,
    utf16_limit: Option<usize>,
) -> Result<(Prepared, String, String), Failure> {
    let report = verified_report(args)?;
    let (title, mut body) = render_template(args, &report)?;
    if let Some(evidence) = &report.security {
        append_security(&mut body, evidence, utf16_limit)?;
    }
    Ok((report, title, body))
}

pub(super) fn run(args: Args) -> Result<(), Failure> {
    let (_, title, body) = render(&args, None)?;
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &serde_json::json!({"title":title,"body":body}))
        .map_err(|_| Failure::new(1, "cannot write PR preview"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write PR preview"))
}

fn verified_report(args: &Args) -> Result<Prepared, Failure> {
    let report: Prepared = serde_json::from_slice(&read(&args.report, 32 * 1024 * 1024)?)
        .map_err(|_| Failure::new(5, "invalid preparation report"))?;
    let patch = read(&args.patch, 32 * 1024 * 1024)?;
    if report.schema_version != 1
        || report.updates.is_empty()
        || patch.is_empty()
        || super::digest_bytes(&patch) != report.patch_sha256
    {
        return Err(Failure::new(
            5,
            "preparation evidence and patch do not match",
        ));
    }
    Ok(report)
}

fn update_rows(report: &Prepared) -> String {
    let mut rows = Vec::new();
    for m in &report.updates {
        let notes = m
            .release_notes
            .as_deref()
            .and_then(upkeep_registry::review_link)
            .map(|url| {
                format!(
                    "[Release notes](<{}>)",
                    url.replace('>', "%3E").replace('<', "%3C")
                )
            })
            .unwrap_or_else(|| "Release notes unavailable".into());
        let footprint = if m.lockfile_only {
            "lockfile only"
        } else {
            "manifest and lockfile"
        };
        rows.push(format!(
            "- {} from {} to {} in {} ({}). Policy proposes a {} update. Verified {} in {}. {}.",
            code(&m.declaration.name),
            code(&m.baseline),
            code(&m.target),
            code(&m.declaration.manifest.to_string_lossy()),
            code(&m.declaration.group),
            code(&m.category),
            footprint,
            code(&m.lockfile.to_string_lossy()),
            notes
        ));
    }
    rows.join("\n")
}

fn render_template(args: &Args, report: &Prepared) -> Result<(String, String), Failure> {
    let template = load_template(args)?;
    let summary = match (&report.update_group, &report.updates[..]) {
        (Some(name), _) => format!("Update dependency group {}", plain(name)),
        (None, [m]) => format!(
            "Update {} from {} to {}",
            plain(&m.declaration.name),
            plain(&m.baseline),
            plain(&m.target)
        ),
        _ => return Err(Failure::new(5, "expected a single update or named group")),
    };
    let updates = update_rows(report);
    let validation = format!(
        "Offline resolution verified against base {}. Patch SHA-256 {}.",
        code(&report.base_revision),
        code(&report.patch_sha256)
    );
    let title = expand(&template.title, &[("summary", &summary)])?;
    let body = expand(
        &template.body,
        &[("updates", &updates), ("validation", &validation)],
    )?;
    if title.trim().is_empty() || title.chars().any(char::is_control) || body.trim().is_empty() {
        return Err(Failure::new(5, "invalid rendered title or body"));
    }
    Ok((title, body))
}

fn append_security(
    body: &mut String,
    evidence: &SecurityEvidence,
    utf16_limit: Option<usize>,
) -> Result<(), Failure> {
    for check in &evidence.checks {
        append_text(
            body,
            &format!(
                "\n\nRescan of {} in {} at {} cleared ",
                code(&check.package),
                code(&check.lockfile.to_string_lossy()),
                code(&check.target)
            ),
        )?;
        append_advisories(body, &check.cleared)?;
        if !check.remaining.is_empty() {
            append_text(body, " Remaining for this package: ")?;
            append_advisories(body, &check.remaining)?;
        }
    }
    append_text(
        body,
        &format!(
            "\n\nScanner image {}. Scan report SHA-256 before {} and after {}.",
            code(&evidence.scanner_image),
            code(&evidence.before_sha256),
            code(&evidence.after_sha256)
        ),
    )?;
    match &evidence.unresolved_findings {
        Some(findings) => append_findings(body, findings, utf16_limit),
        None => append_text(
            body,
            "\n\nComplete post-scan finding inventory unavailable in this older evidence.",
        ),
    }
}

fn append_findings(
    body: &mut String,
    findings: &[UnresolvedFinding],
    utf16_limit: Option<usize>,
) -> Result<(), Failure> {
    let rows: Vec<String> = findings
        .iter()
        .take(20)
        .map(|finding| {
            let severity = serde_json::to_value(finding.severity)
                .map_err(|_| Failure::new(5, "invalid severity"))?;
            Ok(format!(
                "\n- {} {} in {} at {}: {} ({}).",
                code(&finding.package),
                code(&finding.version),
                code(&finding.lockfile.to_string_lossy()),
                code(finding.location.as_deref().unwrap_or("unknown")),
                code(&finding.advisory),
                code(severity.as_str().unwrap_or("UNKNOWN"))
            ))
        })
        .collect::<Result<_, Failure>>()?;
    let mut count = rows.len();
    let detail = loop {
        let omitted = findings.len() - count;
        let mut detail = format!("\n\nPost-scan unresolved findings: {}.", findings.len());
        for row in &rows[..count] {
            detail.push_str(row);
        }
        if omitted > 0 {
            detail.push_str(&format!(
                "\n{omitted} omitted. Additional findings are available in preparation evidence."
            ));
        }
        if utf16_limit.is_none_or(|limit| {
            body.encode_utf16().count() + detail.encode_utf16().count() <= limit
        }) || count == 0
        {
            break detail;
        }
        count -= 1;
    };
    append_text(body, &detail)
}

fn load_template(args: &Args) -> Result<Template, Failure> {
    let template = match &args.template {
        Some(path) => serde_json::from_slice(&read(path, 64 * 1024)?)
            .map_err(|_| Failure::new(5, "invalid PR template"))?,
        None => Template {
            title: "{{summary}}".into(),
            body: "{{updates}}\n\n{{validation}}".into(),
        },
    };
    Ok(template)
}
