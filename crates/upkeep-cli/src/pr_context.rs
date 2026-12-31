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
    // Set only by revalidating an operator-owned runtime evidence bundle.
    #[serde(skip)]
    pub runtime: bool,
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
    /// Offline patch-bound question from suggest-pr.
    #[arg(long)]
    pub(super) review_note: Option<PathBuf>,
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
    if let Some(limit) = utf16_limit
        && args.template.is_none()
        && report.update_group.is_some()
        && body.encode_utf16().count() > limit
    {
        body = compact_group(&report, limit)?;
    }
    if let Some(path) = &args.review_note {
        super::foundry::append(path, &report.patch_sha256, &mut body, utf16_limit)?;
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

pub(super) fn verified_report(args: &Args) -> Result<Prepared, Failure> {
    let report: Prepared = serde_json::from_slice(&read(&args.report, 32 * 1024 * 1024)?)
        .map_err(|_| Failure::new(5, "invalid preparation report"))?;
    let patch = read(&args.patch, 32 * 1024 * 1024)?;
    if report.resolver_image.trim().is_empty()
        || report.resolver_image.len() > 512
        || report.resolver_image.chars().any(char::is_control)
    {
        return Err(Failure::new(5, "invalid resolver identity"));
    }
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

fn review_focus(category: &str) -> &'static str {
    match category {
        "major" => "Major releases can break APIs. Check call sites and migration steps.",
        "minor" => "Check new defaults and exercise the APIs this project uses.",
        "patch" => "Run regression tests for the behavior this project relies on.",
        "python_epoch" => "The version epoch changes ordering. Check downstream constraints.",
        "prerelease" | "python_pre" | "python_dev" => {
            "Pre-release behavior can change. Confirm the intended release channel."
        }
        _ => "Check compatibility with supported runtimes and dependent packages.",
    }
}

fn validation_text(report: &Prepared) -> String {
    let scan = if report.security.is_none() {
        " No advisory scan evidence was supplied."
    } else {
        ""
    };
    format!(
        "The patch matches SHA-256 {} in the preparation report for base {}.{scan} Check CI results before merging.",
        code(&report.patch_sha256),
        code(&report.base_revision)
    )
}

fn release_link(member: &Member) -> Option<String> {
    member
        .release_notes
        .as_deref()
        .and_then(upkeep_registry::review_link)
        .map(|url| {
            format!(
                "[Release notes](<{}>)",
                url.replace('>', "%3E").replace('<', "%3C")
            )
        })
}

fn ecosystem_name(ecosystem: upkeep_core::Ecosystem) -> &'static str {
    match ecosystem {
        upkeep_core::Ecosystem::Python => "Python",
        upkeep_core::Ecosystem::Npm => "npm",
        upkeep_core::Ecosystem::Cargo => "cargo",
    }
}

// A code span saves space on common package names and version numbers.
// Retain the full escaping for anything that could break out of a span.
fn compact_field(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@/+!~".contains(&b))
    {
        format!("`{value}`")
    } else {
        code(value)
    }
}

fn common_category(members: &[&Member]) -> Option<String> {
    let category = &members.first()?.category;
    members
        .iter()
        .all(|member| member.category == *category)
        .then(|| compact_field(category))
}

fn compact_rows(report: &Prepared, body: &mut String) -> Result<Vec<(usize, String)>, Failure> {
    let mut groups = std::collections::BTreeMap::new();
    for member in &report.updates {
        let dep = &member.declaration;
        groups
            .entry((
                dep.ecosystem,
                &dep.manifest,
                &member.lockfile,
                &dep.group,
                member.lockfile_only,
            ))
            .or_insert_with(Vec::new)
            .push(member);
    }
    let mut links = Vec::new();
    for ((ecosystem, manifest, lock, group, lock_only), members) in groups {
        let scope = if lock_only {
            "lockfile only"
        } else {
            "manifest and lockfile"
        };
        let common = common_category(&members);
        let suffix = common
            .as_ref()
            .map(|value| format!(" · {value}"))
            .unwrap_or_default();
        append_text(
            body,
            &format!(
                "\n\n### {} · {} · {} · {} ({scope}){suffix}\n",
                ecosystem_name(ecosystem),
                compact_field(&manifest.to_string_lossy()),
                compact_field(group),
                compact_field(&lock.to_string_lossy())
            ),
        )?;
        for member in members {
            let category = if common.is_some() {
                String::new()
            } else {
                format!(" ({})", compact_field(&member.category))
            };
            append_text(
                body,
                &format!(
                    "\n- {} {} → {}{category}",
                    compact_field(&member.declaration.name),
                    compact_field(&member.baseline),
                    compact_field(&member.target)
                ),
            )?;
            if let Some(link) = release_link(member) {
                links.push((body.len(), format!(" {link}")));
            }
        }
    }
    Ok(links)
}

// A missing field says only what reached preparation. Registry metadata can
// be absent or filtered upstream, and the renderer never fetches a link.
fn link_coverage(report: &Prepared, valid: usize) -> String {
    let total = report.updates.len();
    let missing = report
        .updates
        .iter()
        .filter(|member| member.release_notes.is_none())
        .count();
    let rejected = total - missing - valid;
    let mut description = String::new();
    if missing > 0 {
        description.push_str(&format!("\n\nThe preparation report supplied no release notes link for {missing} of {total} updates."));
    }
    if rejected > 0 {
        description.push_str(&format!(
            "\n\nSupplied links failed validation for {rejected} of {total} updates."
        ));
    }
    description
}

// Prefer the descriptive label. Shorten it only if doing so avoids omissions.
fn fit_labels(links: &mut [(usize, String)], available: usize) -> bool {
    let size: usize = links
        .iter()
        .map(|(_, link)| link.encode_utf16().count())
        .sum();
    let saving = ("Release notes".len() - "Notes".len()) * links.len();
    if size > available && size <= available + saving {
        for (_, link) in links {
            *link = link.replacen("[Release notes]", "[Notes]", 1);
        }
    }
    size <= available + saving
}

fn compact_group(report: &Prepared, limit: usize) -> Result<String, Failure> {
    let mut body = format!(
        "## {} dependency updates\n\nReview API compatibility and transitive lockfile changes.",
        report.updates.len()
    );
    let mut links = compact_rows(report, &mut body)?;
    append_text(&mut body, &link_coverage(report, links.len()))?;
    let notice = body.len();
    let reserved = omitted_links(links.len());
    append_text(&mut body, &reserved)?;
    append_text(
        &mut body,
        &format!("\n\n## Preparation evidence\n\n{}", validation_text(report)),
    )?;
    if let Some(evidence) = &report.security {
        append_security(&mut body, evidence, Some(limit))?;
    }
    // Reserve room for every version, the evidence and the omission count
    // before allocating space to complete, validated release links.
    let mut remaining = limit.saturating_sub(body.encode_utf16().count());
    let available = limit.saturating_sub(body.encode_utf16().count() - reserved.len());
    if fit_labels(&mut links, available) {
        remaining = available;
    }
    let mut omitted = links.len();
    let mut included = Vec::new();
    for (offset, link) in links {
        let size = link.encode_utf16().count();
        if size <= remaining {
            included.push((offset, link));
            remaining -= size;
            omitted -= 1;
        }
    }
    body.replace_range(notice..notice + reserved.len(), &omitted_links(omitted));
    for (offset, link) in included.into_iter().rev() {
        body.insert_str(offset, &link);
    }
    Ok(body)
}

fn omitted_links(count: usize) -> String {
    if count == 0 {
        String::new()
    } else {
        let noun = if count == 1 { "link" } else { "links" };
        format!(
            "\n\nOmitted {count} release {noun} to fit this description. See the preparation report."
        )
    }
}

fn update_row(member: &Member, cleared: bool) -> String {
    let notes = match release_link(member) {
        Some(link) => link,
        None if member.release_notes.is_some() => {
            "Supplied release notes link failed validation".into()
        }
        None => "No release notes link in the preparation report".into(),
    };
    let ecosystem = ecosystem_name(member.declaration.ecosystem);
    let scope = if member.lockfile_only {
        "lockfile only, within the declared range"
    } else {
        "manifest and lockfile"
    };
    let reason = if cleared {
        "The rescan reports cleared advisories for this change."
    } else {
        "Selected by the dependency update policy."
    };
    format!(
        "### {} ({ecosystem})\n\n- {} → {} · {} update · {notes}\n- {} ({}) and {} — {scope}\n- {reason} {}",
        code(&member.declaration.name),
        code(&member.baseline),
        code(&member.target),
        code(&member.category),
        code(&member.declaration.manifest.to_string_lossy()),
        code(&member.declaration.group),
        code(&member.lockfile.to_string_lossy()),
        review_focus(&member.category)
    )
}

pub(super) fn classified_updates(report: &Prepared) -> impl Iterator<Item = (&Member, bool)> {
    // Match the exact transition so another installation of the same package
    // cannot inherit the advisory rationale.
    let remediations: std::collections::BTreeSet<_> = report
        .security
        .iter()
        .flat_map(|evidence| &evidence.checks)
        .filter(|check| !check.cleared.is_empty() && check.cleared.is_disjoint(&check.remaining))
        .map(|check| {
            (
                &check.package,
                &check.lockfile,
                &check.baseline,
                &check.target,
            )
        })
        .collect();
    report.updates.iter().map(move |member| {
        let cleared = remediations.contains(&(
            &member.declaration.name,
            &member.lockfile,
            &member.baseline,
            &member.target,
        ));
        (member, cleared)
    })
}

fn update_rows(report: &Prepared) -> Result<(String, bool), Failure> {
    let mut updates = String::new();
    let mut has_remediation = false;
    for (member, cleared) in classified_updates(report) {
        has_remediation |= cleared;
        if !updates.is_empty() {
            append_text(&mut updates, "\n\n")?;
        }
        append_text(&mut updates, &update_row(member, cleared))?;
    }
    Ok((updates, has_remediation))
}

fn group_summary(name: &str, members: &[Member]) -> String {
    let count = members
        .iter()
        .map(|member| (member.declaration.ecosystem, &member.declaration.name))
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let noun = if count == 1 { "package" } else { "packages" };
    format!("Update {count} {noun} in {}", plain(name))
}

fn title_summary(
    report: &Prepared,
    default_template: bool,
    has_remediation: bool,
) -> Result<String, Failure> {
    let summary = match (&report.update_group, &report.updates[..]) {
        (Some(name), members) if default_template => group_summary(name, members),
        (Some(name), _) => format!("Update dependency group {}", plain(name)),
        (None, [m]) => format!(
            "Update {} from {} to {}",
            plain(&m.declaration.name),
            plain(&m.baseline),
            plain(&m.target)
        ),
        _ => return Err(Failure::new(5, "expected a single update or named group")),
    };
    if default_template {
        let kind = if has_remediation { "fix" } else { "chore" };
        Ok(format!("{kind}(deps): {summary}"))
    } else {
        Ok(summary)
    }
}

fn render_template(args: &Args, report: &Prepared) -> Result<(String, String), Failure> {
    let template = load_template(args)?;
    let (updates, has_remediation) = update_rows(report)?;
    let validation = validation_text(report);
    let summary = title_summary(report, args.template.is_none(), has_remediation)?;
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

fn append_remediation(body: &mut String, check: &Remediation) -> Result<(), Failure> {
    append_text(
        body,
        &format!(
            "\n\nRescan of {} in {} ({} → {})",
            code(&check.package),
            code(&check.lockfile.to_string_lossy()),
            code(&check.baseline),
            code(&check.target)
        ),
    )?;
    if check.cleared.is_empty() {
        append_text(body, " recorded no cleared advisories.")?;
    } else {
        append_text(body, " cleared ")?;
        append_advisories(body, &check.cleared)?;
    }
    if !check.remaining.is_empty() {
        append_text(body, " Remaining for this package: ")?;
        append_advisories(body, &check.remaining)?;
    }
    Ok(())
}

fn append_security(
    body: &mut String,
    evidence: &SecurityEvidence,
    utf16_limit: Option<usize>,
) -> Result<(), Failure> {
    append_text(body, "\n\n## Advisory evidence")?;
    for check in &evidence.checks {
        append_remediation(body, check)?;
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
            body:
                "## Dependency changes\n\n{{updates}}\n\n## Preparation evidence\n\n{{validation}}"
                    .into(),
        },
    };
    Ok(template)
}
