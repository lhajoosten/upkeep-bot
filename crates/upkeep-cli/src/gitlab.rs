//! GitLab.com offline delivery preview and read-only inspection.
mod publish;
use super::{Failure, azure, delivery_files, digest_bytes, pr_context};
use clap::Args as ClapArgs;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Write},
    path::PathBuf,
    time::Duration,
};

#[derive(ClapArgs)]
#[group(id = "GitlabPreview")]
pub(super) struct Args {
    /// Operator-owned target descriptor.
    #[arg(long)]
    target: Option<PathBuf>,
    /// Inspect the target on GitLab.com.
    #[arg(long)]
    inspect: bool,
    /// Replay responses on loopback without credentials.
    #[arg(long)]
    replay_port: Option<u16>,
    /// Use a local bare repository as the Git transport for loopback replay only.
    #[arg(long)]
    replay_git: Option<PathBuf>,
    /// Checkout containing the prepared base revision.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    #[command(flatten)]
    evidence: pr_context::Args,
    #[command(flatten)]
    handoff: crate::branch_handoff::Args,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Target {
    project_id: u64,
    project_path: String,
    bot_id: u64,
    branch: String,
    #[serde(default, skip_serializing)]
    rollout: upkeep_config::Rollout,
}
fn sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn project_path(s: &str) -> bool {
    s.len() <= 500
        && s.split('/').count() >= 2
        && s.split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 100
                && !part.starts_with('.')
                && !part.ends_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}
fn encoded(s: &str) -> String {
    let mut result = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            result.push(char::from(b));
        } else {
            use std::fmt::Write as _;
            let _ = write!(result, "%{b:02X}");
        }
    }
    result
}
impl Args {
    fn validate_options(&self, publish: bool) -> Result<(), Failure> {
        self.handoff.check(publish)?;
        if self.replay_git.is_some() != (publish && self.replay_port.is_some()) {
            return Err(Failure::new(
                5,
                "local Git transport requires publication replay",
            ));
        }
        if self.replay_port.is_some() && !self.inspect && !publish {
            return Err(Failure::new(5, "replay requires remote inspection"));
        }
        Ok(())
    }
}

fn read_target(args: &Args) -> Result<Target, Failure> {
    let target_path = args
        .target
        .clone()
        .unwrap_or_else(|| args.path.join(".upkeep/gitlab.json"));
    let target: Target = serde_json::from_slice(&pr_context::read(&target_path, 64 * 1024)?)
        .map_err(|_| Failure::new(5, "invalid GitLab delivery target"))?;
    if target.project_id == 0
        || target.bot_id == 0
        || !project_path(&target.project_path)
        || !azure::branch_name(&target.branch)
    {
        return Err(Failure::new(
            5,
            "invalid GitLab project, identity or base branch",
        ));
    }
    if target.rollout.max_active_prs().is_some() {
        return Err(Failure::new(
            5,
            "GitLab delivery does not support max_active_prs",
        ));
    }
    Ok(target)
}

fn source_branch(target: &Target, report: &pr_context::Prepared) -> Result<String, Failure> {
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
    let key = serde_json::to_vec(&(
        target,
        &identity,
        &report.base_revision,
        &report.patch_sha256,
    ))
    .map_err(|_| Failure::new(5, "invalid target identity"))?;
    Ok(format!("upkeep/{}", &digest_bytes(&key)[..32]))
}

fn verified_changes(
    args: &Args,
    report: &pr_context::Prepared,
) -> Result<std::collections::BTreeMap<PathBuf, String>, Failure> {
    if !sha(&report.base_revision) {
        return Err(Failure::new(5, "GitLab requires a SHA-1 base commit"));
    }
    let embedded = delivery_files::embedded(report)?;
    let changes = delivery_files::apply(&args.path, report, &args.evidence.patch)?;
    if embedded.is_some_and(|files| files != changes) {
        return Err(Failure::new(
            5,
            "embedded delivery content differs from verified patch",
        ));
    }
    Ok(changes)
}

pub(super) fn run(args: Args, publish: bool) -> Result<(), Failure> {
    args.validate_options(publish)?;
    let target = read_target(&args)?;
    let (report, title, body) = pr_context::render(&args.evidence, None)?;
    let changes = verified_changes(&args, &report)?;
    let source = source_branch(&target, &report)?;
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
    let observation = if publish && deferral.is_none() {
        Some(publish::create(
            &args.handoff,
            &target,
            args.replay_port,
            args.replay_git.as_deref(),
            &source,
            &report.base_revision,
            &changes,
            &format!("Draft: {title}"),
            &body,
        )?)
    } else if args.inspect {
        Some(Remote::new(&target, args.replay_port)?.observe(
            &target,
            &source,
            &report.base_revision,
        )?)
    } else {
        None
    };
    let output = serde_json::json!({"mode":if publish { "publish" } else { "dry_run" }, "publication":if deferral.is_some() { "deferred" } else { "eligible" }, "reason":deferral, "target":target, "expected_base":report.base_revision, "patch_sha256":report.patch_sha256, "files":changes.keys().collect::<Vec<_>>(), "merge_request":{"source_branch":source,"target_branch":target.branch,"title":format!("Draft: {title}"),"description":body,"draft":true}, "observation":observation});
    write_preview(&output)
}

fn write_preview(output: &serde_json::Value) -> Result<(), Failure> {
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, output)
        .map_err(|_| Failure::new(1, "cannot write GitLab preview"))?;
    writeln!(out).map_err(|_| Failure::new(1, "cannot write GitLab preview"))
}
struct Remote {
    agent: ureq::Agent,
    project: String,
    token: Option<String>,
}
#[derive(Deserialize)]
struct Project {
    id: u64,
    path_with_namespace: String,
}
#[derive(Deserialize)]
struct Commit {
    id: String,
}
#[derive(Deserialize)]
struct Branch {
    name: String,
    commit: Commit,
}
#[derive(Deserialize)]
struct Author {
    id: u64,
}
#[derive(Deserialize)]
struct MergeRequest {
    iid: u64,
    state: String,
    author: Author,
    source_project_id: u64,
    target_project_id: u64,
    source_branch: String,
    target_branch: String,
    sha: String,
}
impl MergeRequest {
    fn matches(&self, target: &Target, source: &str, head: Option<&Branch>) -> bool {
        self.iid > 0
            && self.state == "opened"
            && self.author.id == target.bot_id
            && self.source_project_id == target.project_id
            && self.target_project_id == target.project_id
            && self.source_branch == source
            && self.target_branch == target.branch
            && sha(&self.sha)
            && head.is_some_and(|h| h.commit.id.eq_ignore_ascii_case(&self.sha))
    }
}

impl Remote {
    fn new(target: &Target, port: Option<u16>) -> Result<Self, Failure> {
        let (origin, token) = match port {
            Some(port) => (format!("http://127.0.0.1:{port}"), None),
            None => (
                "https://gitlab.com".to_owned(),
                Some(
                    std::env::var("UPKEEP_GITLAB_TOKEN")
                        .ok()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 16384
                                && s.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .ok_or_else(|| Failure::new(5, "provide a scoped GitLab token"))?,
                ),
            ),
        };
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(15)))
                .http_status_as_error(false)
                .build()
                .new_agent(),
            project: format!("{origin}/api/v4/projects/{}", target.project_id),
            token,
        })
    }
    fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        missing: bool,
    ) -> Result<Option<T>, Failure> {
        let mut req = self
            .agent
            .get(format!("{}{path}", self.project))
            .header("User-Agent", "upkeep-bot");
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        if let Some(token) = &self.token {
            req = req.header("PRIVATE-TOKEN", token);
        }
        let mut response = req
            .call()
            .map_err(|_| Failure::new(5, "GitLab request failed"))?;
        let status = response.status().as_u16();
        if status == 404 && missing {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(Failure::new(
                5,
                format!("GitLab request returned HTTP {status}"),
            ));
        }
        if response
            .headers()
            .get("x-next-page")
            .is_some_and(|v| !v.as_bytes().is_empty())
            || response
                .headers()
                .get("link")
                .is_some_and(|v| v.as_bytes().windows(10).any(|w| w == b"rel=\"next\""))
        {
            return Err(Failure::new(
                5,
                "GitLab result was paginated; state is ambiguous",
            ));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| Failure::new(5, "could not read bounded GitLab response"))?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| Failure::new(5, "invalid GitLab response"))
    }
    fn required<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, Failure> {
        self.get(path, query, false)?
            .ok_or_else(|| Failure::new(5, "missing GitLab response"))
    }
    fn branch(&self, name: &str) -> Result<Option<Branch>, Failure> {
        let branch: Option<Branch> = self.get(
            &format!("/repository/branches/{}", encoded(name)),
            &[],
            true,
        )?;
        if branch
            .as_ref()
            .is_some_and(|b| b.name != name || !sha(&b.commit.id))
        {
            return Err(Failure::new(5, "invalid GitLab branch result"));
        }
        Ok(branch)
    }
    fn open_request(
        &self,
        target: &Target,
        source: &str,
        head: Option<&Branch>,
    ) -> Result<Option<u64>, Failure> {
        let requests: Vec<MergeRequest> = self.required(
            "/merge_requests",
            &[
                ("state", "opened"),
                ("source_branch", source),
                ("target_branch", &target.branch),
                ("per_page", "100"),
            ],
        )?;
        let iid = match &requests[..] {
            [] => None,
            [m] if m.matches(target, source, head) => Some(m.iid),
            _ => {
                return Err(Failure::new(
                    5,
                    "conflicting or foreign GitLab merge request state",
                ));
            }
        };
        if let Some(iid) = iid {
            let current: MergeRequest = self.required(&format!("/merge_requests/{iid}"), &[])?;
            if current.iid != iid || !current.matches(target, source, head) {
                return Err(Failure::new(
                    5,
                    "GitLab merge request moved during inspection",
                ));
            }
        }
        Ok(iid)
    }

    fn verify_target(&self, target: &Target, expected: &str) -> Result<Branch, Failure> {
        let project: Project = self.required("", &[])?;
        if project.id != target.project_id || project.path_with_namespace != target.project_path {
            return Err(Failure::new(
                5,
                "GitLab project identity differs from target",
            ));
        }
        let base = self
            .branch(&target.branch)?
            .ok_or_else(|| Failure::new(5, "GitLab target branch does not exist"))?;
        if !base.commit.id.eq_ignore_ascii_case(expected) {
            return Err(Failure::new(
                5,
                "GitLab base advanced; regenerate the plan and patch",
            ));
        }
        Ok(base)
    }

    fn observe(
        &self,
        target: &Target,
        source: &str,
        expected: &str,
    ) -> Result<serde_json::Value, Failure> {
        let base = self.verify_target(target, expected)?;
        let head = self.branch(source)?;
        let iid = self.open_request(target, source, head.as_ref())?;
        let base_after = self.branch(&target.branch)?;
        if !base_after
            .as_ref()
            .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(&base.commit.id))
        {
            return Err(Failure::new(
                5,
                "GitLab target branch moved during inspection",
            ));
        }
        let head_after = self.branch(source)?;
        if head.as_ref().map(|b| &b.commit.id) != head_after.as_ref().map(|b| &b.commit.id) {
            return Err(Failure::new(
                5,
                "GitLab source branch moved during inspection",
            ));
        }
        Ok(
            serde_json::json!({"base_head":base.commit.id,"source_head":head.map(|b| b.commit.id),"active_merge_request":iid,"source_ownership":"unverified"}),
        )
    }
}
