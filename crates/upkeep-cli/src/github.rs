//! GitHub delivery preview, inspection, and create-only publication.
mod pins;
mod publish;
use super::{Failure, delivery_files, pr_context, review};
use clap::Args as ClapArgs;
pub(super) use pins::PinRequest;
pub(super) use publish::sync::{SyncArgs, run as synchronize};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Write},
    path::PathBuf,
    time::Duration,
};

#[derive(ClapArgs)]
#[group(id = "GithubPreview")]
pub(super) struct Args {
    /// Operator-owned GitHub target descriptor.
    #[arg(long)]
    target: Option<PathBuf>,
    /// Check the repository, refs and pull request through the GitHub API.
    #[arg(long)]
    inspect: bool,
    /// Persist publication intents and verified review receipts on upkeep/state.
    #[arg(long, conflicts_with_all = ["prior_publication", "stage_branch", "resume_branch"])]
    persist_state: bool,
    /// Reconcile an exact interrupted draft without creating a ref or pull request.
    #[arg(long, requires = "persist_state")]
    reconcile_only: bool,
    /// Approve replacing one exact closed, stale dependency review using current main.
    #[arg(long, requires = "persist_state", conflicts_with = "reconcile_only")]
    refresh_review: Option<PathBuf>,
    /// Replay GitHub responses on loopback without credentials.
    #[arg(long)]
    replay_port: Option<u16>,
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
    owner: String,
    repository: String,
    repository_id: u64,
    bot_id: u64,
    branch: String,
    #[serde(default, skip_serializing)]
    rollout: upkeep_config::Rollout,
    #[serde(default, skip_serializing)]
    app_id: u64,
}

fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with('.')
        && !s.ends_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Args {
    fn validate_options(&self, publish: bool) -> Result<(), Failure> {
        self.handoff.check(publish)?;
        if self.persist_state && !publish {
            return Err(Failure::new(5, "GitHub receipt state requires publication"));
        }
        if self.replay_port.is_some() && !self.inspect && !publish {
            return Err(Failure::new(
                5,
                "replay requires remote inspection or publication",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshReview {
    id: u64,
    head: String,
}

fn read_refresh(path: Option<&PathBuf>) -> Result<Option<RefreshReview>, Failure> {
    path.map(|path| {
        let approval: RefreshReview = serde_json::from_slice(&pr_context::read(path, 4096)?)
            .map_err(|_| Failure::new(5, "invalid stale review approval"))?;
        if approval.id == 0 || !sha(&approval.head) {
            return Err(Failure::new(5, "invalid stale review approval"));
        }
        Ok(approval)
    })
    .transpose()
}

fn read_target(args: &Args) -> Result<Target, Failure> {
    let target_path = args
        .target
        .clone()
        .unwrap_or_else(|| args.path.join(".upkeep/github.json"));
    let target: Target = serde_json::from_slice(&pr_context::read(&target_path, 64 * 1024)?)
        .map_err(|_| Failure::new(5, "invalid GitHub delivery target"))?;
    validate_target(target)
}

fn validate_target(mut target: Target) -> Result<Target, Failure> {
    if !component(&target.owner)
        || !component(&target.repository)
        || target.repository_id == 0
        || target.bot_id == 0
        || !review::branch_name(&target.branch)
    {
        return Err(Failure::new(
            5,
            "invalid GitHub repository, identity or base branch",
        ));
    }
    if target.rollout.max_active_prs().is_some() {
        return Err(Failure::new(
            5,
            "GitHub delivery does not support max_active_prs",
        ));
    }
    target.owner.make_ascii_lowercase();
    target.repository.make_ascii_lowercase();
    Ok(target)
}

fn verified_changes(
    args: &Args,
    report: &pr_context::Prepared,
) -> Result<std::collections::BTreeMap<PathBuf, String>, Failure> {
    if !sha(&report.base_revision) {
        return Err(Failure::new(5, "GitHub requires a SHA-1 base commit"));
    }
    delivery_files::verified_patch(&args.path, report, &args.evidence.patch)
}

fn deferral(target: &Target, report: &pr_context::Prepared) -> Option<&'static str> {
    target.rollout.deferral(
        report.update_group.as_deref(),
        report
            .updates
            .iter()
            .map(|m| match m.declaration.ecosystem {
                upkeep_core::Ecosystem::Python => "python",
                upkeep_core::Ecosystem::Npm => "npm",
                upkeep_core::Ecosystem::Cargo => "cargo",
            }),
    )
}

pub(super) fn run(args: Args, publish: bool) -> Result<(), Failure> {
    args.validate_options(publish)?;
    let target = read_target(&args)?;
    let (report, title, body) = pr_context::render(&args.evidence, None)?;
    let changes = verified_changes(&args, &report)?;
    let mut candidate = review::Candidate::new(
        &target,
        &report,
        ("github", target.app_id, args.replay_port.is_some()),
        args.handoff.prior_publication.as_deref(),
    )?;
    let source = candidate.source.clone();
    let refresh_review = read_refresh(args.refresh_review.as_ref())?;
    let deferral = deferral(&target, &report);
    let observation = if publish && deferral.is_none() {
        Some(publish::create(
            &args.handoff,
            &target,
            args.replay_port,
            &mut candidate,
            publish::Publication {
                base: &report.base_revision,
                changes: &changes,
                title: &title,
                body: &body,
                pin_input: None,
                persist_state: args.persist_state,
                reconcile_only: args.reconcile_only,
                refresh_review: refresh_review.as_ref(),
            },
        )?)
    } else if args.inspect {
        Some(inspect_observation(
            &args,
            &target,
            &source,
            &report.base_revision,
        )?)
    } else {
        None
    };
    let deferral = deferral.or_else(|| observation.as_ref().and_then(|row| row["reason"].as_str()));
    let output = serde_json::json!({"mode":if publish { "publish" } else { "dry_run" }, "publication":if deferral.is_some() { "deferred" } else { "eligible" }, "reason":deferral, "target":target, "expected_base":report.base_revision,
        "patch_sha256":report.patch_sha256, "files":changes.keys().collect::<Vec<_>>(),
        "pull_request_endpoint":format!("https://api.github.com/repos/{}/{}/pulls",target.owner,target.repository),
        "pull_request":{"head":source,"base":target.branch,"title":title,"body":body,"draft":true}, "observation":observation});
    write_preview(&output)
}

fn inspect_observation(
    args: &Args,
    target: &Target,
    source: &str,
    base: &str,
) -> Result<serde_json::Value, Failure> {
    Remote::new(target, args.replay_port)?.observe(target, source, base)
}

fn write_preview(output: &serde_json::Value) -> Result<(), Failure> {
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, output)
        .map_err(|_| Failure::new(1, "cannot write GitHub preview"))?;
    writeln!(out).map_err(|_| Failure::new(1, "cannot write GitHub preview"))
}

struct Remote {
    agent: ureq::Agent,
    repository: String,
    token: Option<String>,
}
mod pages;
#[derive(Deserialize)]
struct Repository {
    #[serde(default)]
    archived: bool,
    id: u64,
    full_name: String,
}
#[derive(Deserialize)]
struct Object {
    sha: String,
}
#[derive(Deserialize)]
struct Reference {
    #[serde(rename = "ref")]
    name: String,
    object: Object,
}
#[derive(Deserialize)]
struct User {
    id: u64,
}
#[derive(Deserialize)]
struct Head {
    #[serde(rename = "ref")]
    name: String,
    sha: String,
    repo: Repository,
}
#[derive(Deserialize)]
struct Pull {
    merged_at: Option<String>,
    number: u64,
    state: String,
    user: User,
    head: Head,
    base: Head,
}

impl Pull {
    fn matches(
        &self,
        target: &Target,
        source: &str,
        base: &Reference,
        head: Option<&Reference>,
    ) -> bool {
        self.number > 0
            && self.state == "open"
            && self.merged_at.is_none()
            && self.user.id == target.bot_id
            && self.head.name == source
            && self.head.repo.id == target.repository_id
            && self.base.name == target.branch
            && self.base.repo.id == target.repository_id
            && self.base.sha.eq_ignore_ascii_case(&base.object.sha)
            && head.is_some_and(|h| h.object.sha.eq_ignore_ascii_case(&self.head.sha))
    }
}

impl Remote {
    fn new(target: &Target, port: Option<u16>) -> Result<Self, Failure> {
        let (origin, token) = match port {
            Some(port) => (format!("http://127.0.0.1:{port}"), None),
            None => (
                "https://api.github.com".to_owned(),
                Some(
                    std::env::var("UPKEEP_GITHUB_TOKEN")
                        .ok()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 16384
                                && s.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .ok_or_else(|| Failure::new(5, "provide a scoped GitHub token"))?,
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
            repository: format!("{origin}/repos/{}/{}", target.owner, target.repository),
            token,
        })
    }
    fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        missing: bool,
    ) -> Result<Option<T>, Failure> {
        Ok(self.get_page(path, query, missing, None)?.0)
    }

    fn pull_pages<T: DeserializeOwned>(&self, query: &[(&str, &str)]) -> Result<Vec<T>, Failure> {
        let mut items = Vec::new();
        for page in 1..=4 {
            let (part, next) = self.get_page::<Vec<T>>("/pulls", query, false, Some(page))?;
            items.extend(part.ok_or_else(pages::invalid)?);
            if items.len() > 1 || !next {
                return Ok(items);
            }
        }
        Err(pages::invalid())
    }

    fn get_page<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        missing: bool,
        page: Option<u32>,
    ) -> Result<(Option<T>, bool), Failure> {
        let mut req = self
            .agent
            .get(format!("{}{path}", self.repository))
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "upkeep-bot")
            .header("X-GitHub-Api-Version", "2022-11-28");
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        if let Some(number) = page.filter(|n| *n > 1) {
            req = req.query("page", number.to_string());
        }
        if let Some(token) = &self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = req
            .call()
            .map_err(|_| Failure::new(5, "GitHub request failed"))?;
        let status = response.status().as_u16();
        if status == 404 && missing {
            return Ok((None, false));
        }
        if status != 200 {
            return Err(pages::error(status, response.headers()));
        }
        let next = pages::next(
            response.headers(),
            &format!("{}{path}", self.repository),
            query,
            page,
        )?;
        let bytes = response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| Failure::new(5, "could not read bounded GitHub response"))?;
        serde_json::from_slice(&bytes)
            .map(|item| (Some(item), next))
            .map_err(|_| Failure::new(5, "invalid GitHub response"))
    }
    fn required<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, Failure> {
        self.get(path, query, false)?
            .ok_or_else(|| Failure::new(5, "missing GitHub response"))
    }
    fn lookup(&self, name: &str) -> Result<Option<Reference>, Failure> {
        let reference: Option<Reference> =
            self.get(&format!("/git/ref/heads/{name}"), &[], true)?;
        if reference
            .as_ref()
            .is_some_and(|r| r.name != format!("refs/heads/{name}") || !sha(&r.object.sha))
        {
            return Err(Failure::new(5, "invalid GitHub ref result"));
        }
        Ok(reference)
    }

    fn open_pull(
        &self,
        target: &Target,
        source: &str,
        base: &Reference,
        head: Option<&Reference>,
    ) -> Result<Option<u64>, Failure> {
        let pair = format!("{}:{source}", target.owner);
        let pulls: Vec<Pull> = self.pull_pages(&[
            ("state", "open"),
            ("head", &pair),
            ("base", &target.branch),
            ("per_page", "100"),
        ])?;
        let pull = match &pulls[..] {
            [] => None,
            [p] if p.matches(target, source, base, head) => Some(p.number),
            _ => {
                return Err(Failure::new(
                    5,
                    "conflicting or foreign GitHub pull request state",
                ));
            }
        };
        Ok(pull)
    }

    fn verify_target(&self, target: &Target, expected: &str) -> Result<Reference, Failure> {
        let repository: Repository = self.required("", &[])?;
        if repository.archived {
            return Err(Failure::new(5, "GitHub repository archived"));
        }
        if repository.id != target.repository_id
            || !repository
                .full_name
                .eq_ignore_ascii_case(&format!("{}/{}", target.owner, target.repository))
        {
            return Err(Failure::new(
                5,
                "GitHub repository identity differs from target",
            ));
        }
        let base = self
            .lookup(&target.branch)?
            .ok_or_else(|| Failure::new(5, "GitHub target branch does not exist"))?;
        if !base.object.sha.eq_ignore_ascii_case(expected) {
            return Err(Failure::new(
                5,
                "GitHub base advanced; regenerate the plan and patch",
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
        let head = self.lookup(source)?;
        let pull = self.open_pull(target, source, &base, head.as_ref())?;
        let base_after = self.lookup(&target.branch)?;
        if !base_after
            .as_ref()
            .is_some_and(|r| r.object.sha.eq_ignore_ascii_case(&base.object.sha))
        {
            return Err(Failure::new(
                5,
                "GitHub target branch moved during inspection",
            ));
        }
        let head_after = self.lookup(source)?;
        if head.as_ref().map(|r| &r.object.sha) != head_after.as_ref().map(|r| &r.object.sha) {
            return Err(Failure::new(
                5,
                "GitHub source branch moved during inspection",
            ));
        }
        Ok(
            serde_json::json!({"base_head":base.object.sha,"source_head":head.map(|r|r.object.sha),"active_pull_request":pull,"source_ownership":"unverified"}),
        )
    }
}
