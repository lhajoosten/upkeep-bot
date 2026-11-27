//! Deterministic Azure Repos delivery preview from trusted operator settings.
mod files;
mod remote;
use super::{Failure, digest_bytes, pr_context};
use clap::Args as ClapArgs;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::PathBuf,
};

#[derive(ClapArgs)]
#[group(id = "AzurePreview")]
pub(super) struct Args {
    /// Operator-owned target descriptor with organization, project ID, repository ID and base branch.
    #[arg(long)]
    target: PathBuf,
    /// Check remote base, source ref and active pull requests using read-only requests.
    #[arg(long)]
    inspect: bool,
    /// Replay Azure responses on loopback without credentials.
    #[arg(long, requires = "inspect")]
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

fn branch_name(branch: &str) -> bool {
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

pub(super) fn preview(args: Args) -> Result<(), Failure> {
    let mut target: Target = serde_json::from_slice(&pr_context::read(&args.target, 64 * 1024)?)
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
    let (report, title, description) = pr_context::render(&args.evidence)?;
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
    let changes = files::apply(&args.path, &report, &args.evidence.patch)?;
    let key = serde_json::to_vec(&(&target, &identity))
        .map_err(|_| Failure::new(5, "invalid target identity"))?;
    let id = digest_bytes(&key);
    let source = format!("refs/heads/upkeep/{}", &id[..32]);
    let endpoint = format!(
        "https://dev.azure.com/{}/{}/_apis/git/repositories/{}/pullrequests?api-version=7.1",
        target.organization, target.project_id, target.repository_id
    );
    let base = format!("refs/heads/{}", target.branch);
    let observation = if args.inspect {
        Some(remote::Remote::new(&target, args.replay_port)?.observe(
            &base,
            &source,
            &report.base_revision,
        )?)
    } else {
        None
    };
    let preview = serde_json::json!({
        "mode":"dry_run","files":changes.keys().collect::<Vec<_>>(),"observation":observation,"target":target,"expected_base":report.base_revision,"patch_sha256":report.patch_sha256,
        "pull_request_endpoint":endpoint,
        "pull_request":{"sourceRefName":source,"targetRefName":base,"title":title,"description":description,"isDraft":true}
    });
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &preview)
        .map_err(|_| Failure::new(1, "cannot write Azure preview"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write Azure preview"))
}
