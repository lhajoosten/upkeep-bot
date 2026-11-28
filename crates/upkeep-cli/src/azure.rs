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
    let result = execute(args, operation)?;
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &result)
        .map_err(|_| Failure::new(1, "cannot write Azure preview"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write Azure preview"))
}

fn execute(args: Args, operation: Operation) -> Result<serde_json::Value, Failure> {
    let publish = matches!(operation, Operation::Publish);
    let inspect = matches!(operation, Operation::Inspect);
    let verify_active = matches!(operation, Operation::VerifyActive(_));
    if args.replay_port.is_some() && !publish && !inspect && !verify_active {
        return Err(Failure::new(5, "replay requires remote inspection"));
    }
    let target_path = args
        .target
        .unwrap_or_else(|| args.path.join(".upkeep/azure.json"));
    let target = parse_target(&pr_context::read(&target_path, 64 * 1024)?)?;
    let (report, title, description) = pr_context::render(&args.evidence, Some(4000))?;
    if description.encode_utf16().count() > 4000 {
        return Err(Failure::new(
            5,
            "Azure PR description exceeds 4000 characters; supply a shorter --template or reduce the update group",
        ));
    }
    let identity = match (&report.update_group, &report.updates[..]) {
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
    let base = format!("refs/heads/{}", target.branch);
    let deferral = target.rollout.deferral(
        report.update_group.as_deref(),
        report
            .updates
            .iter()
            .map(|m| match m.declaration.ecosystem {
                upkeep_core::Ecosystem::Python => "python",
                upkeep_core::Ecosystem::Npm => "npm",
            }),
    );
    let write_enabled = publish && deferral.is_none();
    if write_enabled
        && !(std::env::var("UPKEEP_AZURE_REPOSITORY_ID")
            .is_ok_and(|id| id.eq_ignore_ascii_case(&target.repository_id))
            && std::env::var("UPKEEP_AZURE_TARGET_REF").as_deref() == Ok(base.as_str()))
    {
        return Err(Failure::new(
            5,
            "runner must authorize the Azure repository and target ref for publication",
        ));
    }
    let changes = match delivery_files::embedded(&report)? {
        Some(changes) => changes,
        None => delivery_files::apply(&args.path, &report, &args.evidence.patch)?,
    };
    let key = serde_json::to_vec(&(&target, &identity))
        .map_err(|_| Failure::new(5, "invalid target identity"))?;
    let id = digest_bytes(&key);
    let source = format!("refs/heads/upkeep/{}", &id[..32]);
    let endpoint = format!(
        "https://dev.azure.com/{}/{}/_apis/git/repositories/{}/pullrequests?api-version=7.1",
        target.organization, target.project_id, target.repository_id
    );
    let draft = serde_json::json!({"sourceRefName":source,"targetRefName":base,"title":title,"description":description,"isDraft":true});
    let remote = if write_enabled || inspect || verify_active {
        Some(remote::Remote::new(&target, args.replay_port)?)
    } else {
        None
    };
    let observation = remote
        .as_ref()
        .filter(|_| inspect)
        .map(|r| r.inspect(&base, &source, &report.base_revision))
        .transpose()?;
    if let Operation::VerifyActive(id) = operation {
        let bot = std::env::var("UPKEEP_AZURE_BOT_ID")
            .ok()
            .filter(|id| guid(id))
            .ok_or_else(|| Failure::new(5, "provide the expected Azure DevOps bot identity ID"))?;
        return remote
            .as_ref()
            .ok_or_else(|| Failure::new(5, "missing Azure connection"))?
            .verify_active(id, &bot, &base, &source, &report, &changes);
    }
    let preview = if write_enabled {
        let bot = std::env::var("UPKEEP_AZURE_BOT_ID")
            .ok()
            .filter(|id| guid(id))
            .ok_or_else(|| {
                Failure::new(
                    5,
                    "provide the expected Azure DevOps identity ID for publication",
                )
            })?;
        let remote = remote
            .as_ref()
            .ok_or_else(|| Failure::new(5, "missing Azure connection"))?;
        if target.rollout.max_active_prs().is_some() {
            remote.publish_coordinated(
                &bot,
                (&base, target.rollout.max_active_prs()),
                &source,
                &report,
                &draft,
                &changes,
            )?
        } else {
            remote.publish(&bot, &base, &source, &report, &draft, &changes)?
        }
    } else {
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
        if publish {
            preview["result"] = "deferred".into();
        }
        preview
    };
    Ok(preview)
}

fn parse_target(bytes: &[u8]) -> Result<Target, Failure> {
    let mut target: Target = serde_json::from_slice(bytes)
        .map_err(|_| Failure::new(5, "invalid Azure delivery target"))?;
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
            evidence: pr_context::Args {
                report,
                patch,
                template: None,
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
    let manifest: RunManifest = serde_json::from_slice(&pr_context::read(&args.run, 1024 * 1024)?)
        .map_err(|_| Failure::new(5, "invalid Azure run manifest"))?;
    if manifest.creation_budget > 100 || manifest.candidates.len() > 100 {
        return Err(Failure::new(5, "Azure run limit exceeded"));
    }
    let target_bytes = pr_context::read(&manifest.target, 64 * 1024)?;
    if digest_bytes(&target_bytes) != manifest.target_sha256 {
        return Err(Failure::new(5, "Azure run target digest mismatch"));
    }
    let target: Target = serde_json::from_slice(&target_bytes)
        .map_err(|_| Failure::new(5, "invalid Azure delivery target"))?;
    let mut candidates = manifest.candidates;
    candidates.sort_by(|a, b| a.report_sha256.cmp(&b.report_sha256));
    if candidates
        .windows(2)
        .any(|w| w[0].report_sha256 == w[1].report_sha256)
    {
        return Err(Failure::new(5, "duplicate Azure run evidence"));
    }
    // Snapshot authenticated inputs once; all later verification and delivery reads
    // use these private files, never the caller-controlled paths again.
    let scratch =
        tempfile::tempdir().map_err(|_| Failure::new(5, "cannot stage Azure run evidence"))?;
    let target_snapshot = scratch.path().join("target");
    std::fs::write(&target_snapshot, &target_bytes)
        .map_err(|_| Failure::new(5, "cannot stage Azure run evidence"))?;
    let mut total = target_bytes.len();
    let mut prepared = Vec::new();
    let mut sources = std::collections::BTreeSet::new();
    for (index, candidate) in candidates.into_iter().enumerate() {
        let report_bytes = pr_context::read(&candidate.report, 1024 * 1024)?;
        let patch_bytes = pr_context::read(&candidate.patch, 16 * 1024 * 1024)?;
        total += report_bytes.len() + patch_bytes.len();
        if total > 64 * 1024 * 1024 {
            return Err(Failure::new(5, "Azure run evidence limit exceeded"));
        }
        if digest_bytes(&report_bytes) != candidate.report_sha256
            || digest_bytes(&patch_bytes) != candidate.patch_sha256
        {
            return Err(Failure::new(5, "Azure run evidence digest mismatch"));
        }
        let report_path = scratch.path().join(format!("report-{index}"));
        let patch_path = scratch.path().join(format!("patch-{index}"));
        std::fs::write(&report_path, report_bytes)
            .map_err(|_| Failure::new(5, "cannot stage Azure run evidence"))?;
        std::fs::write(&patch_path, patch_bytes)
            .map_err(|_| Failure::new(5, "cannot stage Azure run evidence"))?;
        let delivery = Args {
            target: Some(target_snapshot.clone()),
            path: manifest.path.clone(),
            replay_port: args.replay_port,
            evidence: pr_context::Args {
                report: report_path,
                patch: patch_path,
                template: None,
            },
        };
        // Validate every candidate before the first write, including deferred ones.
        let mut preview_args = delivery.clone();
        preview_args.replay_port = None;
        let preview = execute(preview_args, Operation::OfflinePreview)?;
        let source = preview["pull_request"]["sourceRefName"]
            .as_str()
            .ok_or_else(|| Failure::new(5, "invalid Azure run candidate identity"))?;
        if !sources.insert(source.to_owned()) {
            return Err(Failure::new(5, "duplicate Azure run candidate identity"));
        }
        prepared.push((candidate.report_sha256, delivery, preview));
    }
    if args.publish
        && target.rollout.max_active_prs().is_none()
        && prepared
            .iter()
            .take(manifest.creation_budget)
            .any(|(_, _, preview)| preview["publication"] == "eligible")
    {
        return Err(Failure::new(
            5,
            "Azure run publication requires coordinated max_active_prs",
        ));
    }
    let mut results = Vec::new();
    let mut failure = None;
    for (index, (digest, delivery, preview)) in prepared.into_iter().enumerate() {
        let selected = index < manifest.creation_budget;
        let mut status = if selected { "previewed" } else { "deferred" };
        let mut error = None;
        let result = if args.publish && selected && failure.is_none() {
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
            if args.publish && selected && failure.is_some() {
                status = "untouched";
            }
            preview
        };
        results.push(serde_json::json!({
            "report_sha256": digest,
            "selection": if selected { "selected" } else { "deferred" },
            "status": status,
            "error": error,
            "reason": if selected { None } else { Some("creation_budget") },
            "delivery": result,
        }));
    }
    let summary = serde_json::json!({"mode": if args.publish {"publish"} else {"report_only"},
        "creation_budget": manifest.creation_budget, "candidates": results});
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &summary)
        .map_err(|_| Failure::new(1, "cannot write Azure run summary"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write Azure run summary"))?;
    match failure {
        Some(err) => Err(err),
        None => Ok(()),
    }
}
