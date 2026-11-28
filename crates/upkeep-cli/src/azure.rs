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
    #[command(flatten)]
    pub(super) delivery: Args,
}

#[derive(ClapArgs)]
#[group(id = "AzureDelivery")]
pub(super) struct Args {
    /// Operator-owned target descriptor with organization, project ID, repository ID and base branch.
    #[arg(long)]
    target: Option<PathBuf>,
    /// Replay Azure responses on loopback without credentials.
    #[arg(long)]
    replay_port: Option<u16>,
    /// Use the experimental retained coordination ref (does not enforce a PR limit).
    #[arg(long)]
    coordinate: bool,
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
    Publish,
}

pub(super) fn run(args: Args, operation: Operation) -> Result<(), Failure> {
    let publish = matches!(operation, Operation::Publish);
    let inspect = matches!(operation, Operation::Inspect);
    if args.replay_port.is_some() && !publish && !inspect {
        return Err(Failure::new(5, "replay requires remote inspection"));
    }
    let target_path = args
        .target
        .unwrap_or_else(|| args.path.join(".upkeep/azure.json"));
    let mut target: Target = serde_json::from_slice(&pr_context::read(&target_path, 64 * 1024)?)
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
    let remote = if write_enabled || inspect {
        Some(remote::Remote::new(&target, args.replay_port)?)
    } else {
        None
    };
    let observation = remote
        .as_ref()
        .filter(|_| !publish)
        .map(|r| r.inspect(&base, &source, &report.base_revision))
        .transpose()?;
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
        if args.coordinate || target.rollout.max_active_prs().is_some() {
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
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &preview)
        .map_err(|_| Failure::new(1, "cannot write Azure preview"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write Azure preview"))
}
