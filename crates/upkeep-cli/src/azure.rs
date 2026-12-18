//! Deterministic Azure Repos delivery preview from trusted operator settings.
mod remote;
use super::{Failure, delivery_files, digest_bytes, pr_context};
use clap::Args as ClapArgs;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::PathBuf,
};

#[derive(ClapArgs)]
#[group(id = "AzurePreview")]
pub(super) struct PreviewArgs {
    /// Check remote base, source ref and active pull requests using read-only requests.
    #[arg(long)]
    pub(super) inspect: bool,
    /// Verify the exact active bot draft identified by this PR ID using retained evidence.
    #[arg(long, conflicts_with = "inspect", value_parser = clap::value_parser!(u64).range(1..))]
    pub(super) verify_active: Option<u64>,
    #[command(flatten)]
    pub(super) delivery: Args,
}

#[derive(Clone, ClapArgs)]
#[group(id = "AzureDelivery")]
pub(super) struct Args {
    /// Operator-owned target descriptor with organization, project ID, repository ID and base branch.
    #[arg(long)]
    target: Option<PathBuf>,
    /// Replay Azure responses on loopback without credentials.
    #[arg(long)]
    replay_port: Option<u16>,
    /// Git checkout containing the prepared base revision.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Operator-owned runtime evidence directory used for prepare-runtime.
    #[arg(long)]
    runtime_evidence: Option<PathBuf>,
    #[command(flatten)]
    evidence: pr_context::Args,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Target {
    organization: String,
    project_id: String,
    repository_id: String,
    branch: String,
    // Only stable target coordinates participate in the source branch identity.
    #[serde(default, skip_serializing)]
    rollout: upkeep_config::Rollout,
    #[serde(default, skip_serializing)]
    labels: Vec<String>,
    #[serde(default, skip_serializing)]
    refreshable_groups: bool,
}

fn guid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

pub(super) fn branch_name(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 240
        && !branch.starts_with('-')
        && !branch.ends_with('.')
        && !branch.contains("..")
        && !branch.starts_with("upkeep/")
        && !branch.starts_with("refs/")
        && branch
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_/.".contains(&b))
}

pub(super) enum Operation {
    OfflinePreview,
    Inspect,
    VerifyActive(u64),
    Publish,
}

pub(super) fn run(args: Args, operation: Operation) -> Result<(), Failure> {
    output(execute(args, operation)?)
}

fn output(result: serde_json::Value) -> Result<(), Failure> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &result)
        .map_err(|_| Failure::new(1, "cannot write Azure preview"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write Azure preview"))
}

#[derive(ClapArgs)]
pub(super) struct RefreshArgs {
    /// ID of the existing bot-owned draft.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    pull_request_id: u64,
    /// Exact source commit from the trusted prior active receipt.
    #[arg(long)]
    expected_head: String,
    /// Retained preparation report for the expected source.
    #[arg(long)]
    prior_report: PathBuf,
    /// Retained patch for the expected source.
    #[arg(long)]
    prior_patch: PathBuf,
    #[command(flatten)]
    delivery: Args,
}

type Changes = std::collections::BTreeMap<PathBuf, String>;

struct Retained {
    report: pr_context::Prepared,
    changes: Changes,
}

fn changes(
    path: &std::path::Path,
    patch: &std::path::Path,
    report: &pr_context::Prepared,
) -> Result<Changes, Failure> {
    match delivery_files::embedded(report)? {
        Some(changes) => Ok(changes),
        None => delivery_files::apply(path, report, patch),
    }
}

pub(super) fn refresh(args: RefreshArgs) -> Result<(), Failure> {
    // The old draft may have used a shorter custom template. Only the replacement
    // needs Azure-renderable text. Bind both reports to the same target snapshot.
    let prior = pr_context::Args {
        report: args.prior_report,
        patch: args.prior_patch,
        template: None,
        review_note: None,
    };
    let report = pr_context::verified_report(&prior)?;
    let old = Retained {
        changes: changes(&args.delivery.path, &prior.patch, &report)?,
        report,
    };
    let new = Delivery::prepare(args.delivery, Operation::Publish)?;
    if new.deferral.is_some() {
        return output(new.preview(true, None));
    }
    validate_transition(&new, &old)?;
    let bot = bot_id("provide the expected Azure DevOps identity ID for publication")?;
    let remote = remote::Remote::new(&new.target, new.replay_port)?;
    output(remote.refresh(&bot, args.pull_request_id, &args.expected_head, &old, &new)?)
}

fn validate_transition(new: &Delivery, old: &Retained) -> Result<(), Failure> {
    if new.source != source_ref(&new.target, &old.report)?
        || (new.report.base_revision == old.report.base_revision
            && new.report.patch_sha256 == old.report.patch_sha256)
    {
        return Err(Failure::new(
            5,
            "refresh requires a changed candidate with the same Azure update identity",
        ));
    }
    if new.target.refreshable_groups
        && (old.report.security.is_some() || old.report.base_revision != new.report.base_revision)
    {
        return Err(Failure::new(
            5,
            "refreshable groups require routine proposals on the same target commit",
        ));
    }
    Ok(())
}

fn source_ref(target: &Target, report: &pr_context::Prepared) -> Result<String, Failure> {
    let identity = match (&report.update_group, &report.updates[..]) {
        (None, []) if report.runtime => serde_json::json!(["runtime", "Dockerfile"]),
        (Some(name), _) => serde_json::json!(["group", name]),
        (None, [m]) => serde_json::json!([
            "package",
            m.declaration.ecosystem,
            m.declaration.manifest,
            m.declaration.group,
            m.declaration.name
        ]),
        _ => return Err(Failure::new(5, "invalid update identity")),
    };
    if report.base_revision.len() != 40
        || !report.base_revision.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Failure::new(5, "Azure Repos requires a SHA-1 base commit"));
    }
    if let Some(id) = std::env::var_os("UPKEEP_AZURE_REPOSITORY_ID")
        && !id
            .to_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(&target.repository_id))
    {
        return Err(Failure::new(
            5,
            "configured Azure repository differs from pipeline repository",
        ));
    }
    let key = serde_json::to_vec(&(target, &identity))
        .map_err(|_| Failure::new(5, "invalid target identity"))?;
    let id = digest_bytes(&key);
    Ok(format!("refs/heads/upkeep/{}", &id[..32]))
}

fn authorize_target(
    target: &Target,
    report: &pr_context::Prepared,
    publish: bool,
    base: &str,
) -> Result<Option<&'static str>, Failure> {
    let deferral = target.rollout.deferral(
        report.update_group.as_deref(),
        report
            .updates
            .iter()
            .map(|m| match m.declaration.ecosystem {
                upkeep_core::Ecosystem::Python => "python",
                upkeep_core::Ecosystem::Npm => "npm",
                upkeep_core::Ecosystem::Cargo => "cargo",
            })
            .chain(report.runtime.then_some("dockerfile")),
    );
    let write_enabled = publish && deferral.is_none();
    if write_enabled
        && !(std::env::var("UPKEEP_AZURE_REPOSITORY_ID")
            .is_ok_and(|id| id.eq_ignore_ascii_case(&target.repository_id))
            && std::env::var("UPKEEP_AZURE_TARGET_REF").as_deref() == Ok(base))
    {
        return Err(Failure::new(
            5,
            "runner must authorize the Azure repository and target ref for publication",
        ));
    }
    Ok(deferral)
}

fn execute(args: Args, operation: Operation) -> Result<serde_json::Value, Failure> {
    if args.replay_port.is_some() && matches!(operation, Operation::OfflinePreview) {
        return Err(Failure::new(5, "replay requires remote inspection"));
    }
    Delivery::prepare(args, operation)?.dispatch()
}

struct Delivery {
    operation: Operation,
    target: Target,
    report: pr_context::Prepared,
    base: String,
    source: String,
    draft: serde_json::Value,
    changes: std::collections::BTreeMap<PathBuf, String>,
    deferral: Option<&'static str>,
    replay_port: Option<u16>,
    group_marker: Option<String>,
}

impl Args {
    fn render(&self, target: &Target) -> Result<(pr_context::Prepared, String, String), Failure> {
        if target.refreshable_groups {
            return self.group_draft();
        }
        match &self.runtime_evidence {
            Some(dir) => super::runtime::render(&self.path, dir, &self.evidence),
            None => pr_context::render(&self.evidence, Some(4000)),
        }
    }

    fn group_draft(&self) -> Result<(pr_context::Prepared, String, String), Failure> {
        let report = pr_context::verified_report(&self.evidence)?;
        if report.security.is_some()
            || self.evidence.template.is_some()
            || self.evidence.review_note.is_some()
            || self.runtime_evidence.is_some()
        {
            return Err(Failure::new(
                5,
                "refreshable groups cannot replace advisory evidence, runtime evidence, templates or review notes",
            ));
        }
        let name = report
            .update_group
            .as_deref()
            .filter(|n| {
                !n.is_empty()
                    && n.len() <= 80
                    && n.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
            .ok_or_else(|| Failure::new(5, "refreshable groups require a valid named group"))?;
        let title = format!("chore(deps): update dependency group {name}");
        let description = format!(
            "## Dependency group `{name}`\n\nMembership may change while this draft is open. Review the full Files diff against the target for current packages and versions. The latest source commit records the update count, base commit, patch SHA-256 and preparation report digest. Older commits describe earlier proposals.\n\nCheck the retained preparation report and require fresh CI and review for the latest source commit before merging."
        );
        Ok((report, title, description))
    }
}

impl Delivery {
    fn prepare(args: Args, operation: Operation) -> Result<Self, Failure> {
        let target_path = args
            .target
            .clone()
            .unwrap_or_else(|| args.path.join(".upkeep/azure.json"));
        let target = parse_target(&pr_context::read(&target_path, 64 * 1024)?)?;
        let (report, title, description) = args.render(&target)?;
        if description.encode_utf16().count() > 4000 {
            return Err(Failure::new(
                5,
                "Azure PR description exceeds 4000 characters; supply a shorter --template or reduce the update group",
            ));
        }
        let source = source_ref(&target, &report)?;
        let base = format!("refs/heads/{}", target.branch);
        let deferral = authorize_target(
            &target,
            &report,
            matches!(operation, Operation::Publish),
            &base,
        )?;
        let changes = changes(&args.path, &args.evidence.patch, &report)?;
        let mut draft = serde_json::json!({"sourceRefName":source,"targetRefName":base,"title":title,"description":description,"isDraft":true});
        // The create endpoint accepts WebApiTagDefinition objects. Keep labels
        // on this single POST so a lost response never requires a second write.
        if !target.labels.is_empty() {
            draft["labels"] = target
                .labels
                .iter()
                .map(|name| serde_json::json!({"name": name}))
                .collect();
        }
        let group_marker = target
            .refreshable_groups
            .then(|| remote::groups::marker(&report))
            .transpose()?;
        Ok(Self {
            group_marker,
            operation,
            target,
            report,
            base,
            source,
            draft,
            changes,
            deferral,
            replay_port: args.replay_port,
        })
    }

    fn dispatch(self) -> Result<serde_json::Value, Failure> {
        let remote = || remote::Remote::new(&self.target, self.replay_port);
        match self.operation {
            Operation::OfflinePreview => Ok(self.preview(false, None)),
            Operation::Inspect => {
                let inspection =
                    remote()?.inspect(&self.base, &self.source, &self.report.base_revision)?;
                Ok(self.preview(false, Some(inspection)))
            }
            Operation::VerifyActive(id) => self.verify_active(remote()?, id),
            Operation::Publish if self.deferral.is_some() => Ok(self.preview(true, None)),
            Operation::Publish => self.publish(remote()?),
        }
    }

    fn verify_active(&self, remote: remote::Remote, id: u64) -> Result<serde_json::Value, Failure> {
        let bot = bot_id("provide the expected Azure DevOps bot identity ID")?;
        if self.report.runtime || self.target.refreshable_groups {
            remote.verify_advisory_pr(id, &self.source, &self.base, &bot, "active", &self.draft)?;
        }
        remote.verify_active(
            id,
            &bot,
            &self.base,
            &self.source,
            &self.report,
            &self.changes,
        )
    }

    fn publish(&self, remote: remote::Remote) -> Result<serde_json::Value, Failure> {
        let Self {
            target,
            base,
            source,
            report,
            changes,
            draft,
            ..
        } = self;
        let bot = bot_id("provide the expected Azure DevOps identity ID for publication")?;
        match target.rollout.max_active_prs() {
            Some(limit) => remote.publish_coordinated(
                &bot,
                (base, Some(limit)),
                source,
                report,
                draft,
                changes,
            ),
            None => remote.publish(&bot, base, source, report, draft, changes),
        }
    }

    fn preview(self, publish: bool, observation: Option<remote::Observation>) -> serde_json::Value {
        let Self {
            target,
            report,
            changes,
            deferral,
            draft,
            ..
        } = self;
        let endpoint = format!(
            "https://dev.azure.com/{}/{}/_apis/git/repositories/{}/pullrequests?api-version=7.1",
            target.organization, target.project_id, target.repository_id
        );
        let mut preview = serde_json::json!({
            "mode": if publish { "publish" } else { "dry_run" },
            "publication": if deferral.is_some() { "deferred" } else { "eligible" },
            "reason": deferral,
            "files": changes.keys().collect::<Vec<_>>(),
            "observation": observation,
            "target": target,
            "expected_base": report.base_revision,
            "patch_sha256": report.patch_sha256,
            "pull_request_endpoint": endpoint,
            "pull_request": draft,
        });
        if let Some(marker) = self.group_marker {
            preview["commit_message"] = marker.into();
        }
        if publish {
            preview["result"] = "deferred".into();
        }
        preview
    }
}
fn bot_id(message: &str) -> Result<String, Failure> {
    std::env::var("UPKEEP_AZURE_BOT_ID")
        .ok()
        .filter(|id| guid(id))
        .ok_or_else(|| Failure::new(5, message))
}

fn read_target(bytes: &[u8]) -> Result<Target, Failure> {
    let target: Target = serde_json::from_slice(bytes)
        .map_err(|_| Failure::new(5, "invalid Azure delivery target"))?;
    let mut seen = std::collections::BTreeSet::new();
    for label in &target.labels {
        if label.is_empty()
            || label.trim() != label
            || label.chars().any(char::is_control)
            || !seen.insert(label.to_lowercase())
        {
            return Err(Failure::new(
                5,
                "Azure labels must be unique, nonempty names without surrounding whitespace or control characters",
            ));
        }
    }
    Ok(target)
}

fn parse_target(bytes: &[u8]) -> Result<Target, Failure> {
    let mut target = read_target(bytes)?;
    if target.organization.is_empty()
        || target.organization.len() > 50
        || !target
            .organization
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !guid(&target.project_id)
        || !guid(&target.repository_id)
        || !branch_name(&target.branch)
    {
        return Err(Failure::new(
            5,
            "invalid Azure organization, project ID, repository ID or base branch",
        ));
    }
    target.organization.make_ascii_lowercase();
    target.project_id.make_ascii_lowercase();
    target.repository_id.make_ascii_lowercase();
    Ok(target)
}

pub(super) fn validate_target(bytes: &[u8]) -> Result<(), Failure> {
    let target = parse_target(bytes)?;
    if target.branch != "main" {
        return Err(Failure::new(
            5,
            "fixed Azure pipeline requires the main branch",
        ));
    }
    Ok(())
}

pub(super) fn preflight(
    target: PathBuf,
    path: PathBuf,
    report: PathBuf,
    patch: PathBuf,
) -> Result<String, Failure> {
    let result = execute(
        Args {
            target: Some(target),
            path,
            replay_port: None,
            runtime_evidence: None,
            evidence: pr_context::Args {
                report,
                patch,
                template: None,
                review_note: None,
            },
        },
        Operation::OfflinePreview,
    )?;
    result["pull_request"]["sourceRefName"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| Failure::new(5, "invalid Azure run candidate identity"))
}

/// Run a fixed set of independently prepared candidates against one target.
#[derive(ClapArgs)]
pub(super) struct RunArgs {
    /// Operator-owned run manifest; preserve it and all referenced evidence for retries.
    #[arg(long)]
    run: PathBuf,
    /// Explicitly enable publication for selected candidates.
    #[arg(long)]
    publish: bool,
    /// Replay Azure responses on loopback without credentials.
    #[arg(long)]
    replay_port: Option<u16>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunManifest {
    pub(super) target: PathBuf,
    pub(super) target_sha256: String,
    pub(super) path: PathBuf,
    pub(super) creation_budget: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) security_first: bool,
    pub(super) candidates: Vec<RunCandidate>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunCandidate {
    pub(super) report: PathBuf,
    pub(super) report_sha256: String,
    pub(super) patch: PathBuf,
    pub(super) patch_sha256: String,
}

pub(super) fn run_once(args: RunArgs) -> Result<(), Failure> {
    let (mut manifest, target, target_bytes) = read_manifest(&args.run)?;
    // Keep private snapshots alive until the last publication attempt finishes.
    let scratch =
        tempfile::tempdir().map_err(|_| Failure::new(5, "cannot stage Azure run evidence"))?;
    let prepared = stage_all(
        &mut manifest,
        &target_bytes,
        scratch.path(),
        args.replay_port,
    )?;
    if args.publish
        && target.rollout.max_active_prs().is_none()
        && prepared
            .iter()
            .take(manifest.creation_budget)
            .any(|candidate| candidate.preview["publication"] == "eligible")
    {
        return Err(Failure::new(
            5,
            "Azure run publication requires coordinated max_active_prs",
        ));
    }
    let (results, failure) = process_candidates(prepared, args.publish, manifest.creation_budget);
    let summary = serde_json::json!({"mode": if args.publish {"publish"} else {"report_only"},
        "creation_budget": manifest.creation_budget, "security_first": manifest.security_first, "candidates": results});
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &summary)
        .map_err(|_| Failure::new(1, "cannot write Azure run summary"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write Azure run summary"))?;
    match failure {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn read_manifest(path: &std::path::Path) -> Result<(RunManifest, Target, Vec<u8>), Failure> {
    let mut manifest: RunManifest = serde_json::from_slice(&pr_context::read(path, 1024 * 1024)?)
        .map_err(|_| Failure::new(5, "invalid Azure run manifest"))?;
    if manifest.creation_budget > 100 || manifest.candidates.len() > 100 {
        return Err(Failure::new(5, "Azure run limit exceeded"));
    }
    let target_bytes = pr_context::read(&manifest.target, 64 * 1024)?;
    if digest_bytes(&target_bytes) != manifest.target_sha256 {
        return Err(Failure::new(5, "Azure run target digest mismatch"));
    }
    let target = read_target(&target_bytes)?;
    let candidates = &mut manifest.candidates;
    candidates.sort_by(|a, b| a.report_sha256.cmp(&b.report_sha256));
    if candidates
        .windows(2)
        .any(|w| w[0].report_sha256 == w[1].report_sha256)
    {
        return Err(Failure::new(5, "duplicate Azure run evidence"));
    }
    Ok((manifest, target, target_bytes))
}

struct StagedCandidate {
    remediation: bool,
    digest: String,
    delivery: Args,
    preview: serde_json::Value,
}

fn stage_all(
    manifest: &mut RunManifest,
    target_bytes: &[u8],
    scratch: &std::path::Path,
    replay_port: Option<u16>,
) -> Result<Vec<StagedCandidate>, Failure> {
    let target_snapshot = scratch.join("target");
    std::fs::write(&target_snapshot, target_bytes)
        .map_err(|_| Failure::new(5, "cannot stage Azure run evidence"))?;
    let mut total = target_bytes.len();
    let mut prepared = Vec::new();
    let mut sources = std::collections::BTreeSet::new();
    for (index, candidate) in manifest.candidates.drain(..).enumerate() {
        let evidence = candidate.stage(scratch, index, &mut total)?;
        let delivery = Args {
            target: Some(target_snapshot.clone()),
            path: manifest.path.clone(),
            replay_port,
            runtime_evidence: None,
            evidence,
        };
        // Validate every candidate before the first write, including deferred ones.
        let mut preview_args = delivery.clone();
        preview_args.replay_port = None;
        let checked = Delivery::prepare(preview_args, Operation::OfflinePreview)?;
        let remediation =
            pr_context::classified_updates(&checked.report).any(|(_, cleared)| cleared);
        let preview = checked.dispatch()?;
        let source = preview["pull_request"]["sourceRefName"]
            .as_str()
            .ok_or_else(|| Failure::new(5, "invalid Azure run candidate identity"))?;
        if !sources.insert(source.to_owned()) {
            return Err(Failure::new(5, "duplicate Azure run candidate identity"));
        }
        prepared.push(StagedCandidate {
            remediation,
            digest: candidate.report_sha256,
            delivery,
            preview,
        });
    }
    if manifest.security_first {
        // Stable partition preserves the digest order within each priority.
        prepared.sort_by_key(|candidate| !candidate.remediation);
    }
    Ok(prepared)
}

impl RunCandidate {
    fn stage(
        &self,
        scratch: &std::path::Path,
        index: usize,
        total: &mut usize,
    ) -> Result<pr_context::Args, Failure> {
        let report_bytes = pr_context::read(&self.report, 1024 * 1024)?;
        let patch_bytes = pr_context::read(&self.patch, 16 * 1024 * 1024)?;
        *total += report_bytes.len() + patch_bytes.len();
        if *total > 64 * 1024 * 1024 {
            return Err(Failure::new(5, "Azure run evidence limit exceeded"));
        }
        if digest_bytes(&report_bytes) != self.report_sha256
            || digest_bytes(&patch_bytes) != self.patch_sha256
        {
            return Err(Failure::new(5, "Azure run evidence digest mismatch"));
        }
        let report_path = scratch.join(format!("report-{index}"));
        let patch_path = scratch.join(format!("patch-{index}"));
        std::fs::write(&report_path, report_bytes)
            .map_err(|_| Failure::new(5, "cannot stage Azure run evidence"))?;
        std::fs::write(&patch_path, patch_bytes)
            .map_err(|_| Failure::new(5, "cannot stage Azure run evidence"))?;
        Ok(pr_context::Args {
            report: report_path,
            patch: patch_path,
            template: None,
            review_note: None,
        })
    }
}

fn process_candidates(
    prepared: Vec<StagedCandidate>,
    publish: bool,
    budget: usize,
) -> (Vec<serde_json::Value>, Option<Failure>) {
    let mut results = Vec::new();
    let mut failure = None;
    for (
        index,
        StagedCandidate {
            remediation,
            digest,
            delivery,
            preview,
        },
    ) in prepared.into_iter().enumerate()
    {
        let selected = index < budget;
        let mut status = if selected { "previewed" } else { "deferred" };
        let mut error = None;
        let result = if publish && selected && failure.is_none() {
            match execute(delivery, Operation::Publish) {
                Ok(value) => {
                    status = "processed";
                    value
                }
                Err(err) => {
                    status = "failed";
                    error = Some(err.message.clone());
                    failure = Some(err);
                    preview
                }
            }
        } else {
            if publish && selected {
                status = "untouched";
            }
            preview
        };
        results.push(serde_json::json!({
            "report_sha256": digest,
            "remediation": remediation,
            "selection": if selected { "selected" } else { "deferred" },
            "status": status,
            "error": error,
            "reason": if selected { None } else { Some("creation_budget") },
            "delivery": result,
        }));
    }
    (results, failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altered_patch_is_rejected_before_staging_either_input()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let source = scratch.path().join("input");
        std::fs::write(&source, b"original")?;
        let candidate = RunCandidate {
            report: source.clone(),
            report_sha256: digest_bytes(b"original"),
            patch: source,
            patch_sha256: digest_bytes(b"different"),
        };
        let mut bytes = 0;
        assert!(
            matches!(candidate.stage(scratch.path(),0,&mut bytes),Err(error) if error.message=="Azure run evidence digest mismatch")
        );
        assert!(!scratch.path().join("report-0").exists());
        assert!(!scratch.path().join("patch-0").exists());
        Ok(())
    }
}
