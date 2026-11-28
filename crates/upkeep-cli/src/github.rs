//! GitHub delivery preview, inspection, and create-only publication.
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
#[group(id = "GithubPreview")]
pub(super) struct Args {
    /// Operator-owned GitHub target descriptor.
    #[arg(long)]
    target: Option<PathBuf>,
    /// Check the repository, refs and pull request through the GitHub API.
    #[arg(long)]
    inspect: bool,
    /// Replay GitHub responses on loopback without credentials.
    #[arg(long)]
    replay_port: Option<u16>,
    /// Checkout containing the prepared base revision.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    #[command(flatten)]
    evidence: pr_context::Args,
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

pub(super) fn run(args: Args, publish: bool) -> Result<(), Failure> {
    if args.replay_port.is_some() && !args.inspect && !publish {
        return Err(Failure::new(
            5,
            "replay requires remote inspection or publication",
        ));
    }
    let target_path = args
        .target
        .unwrap_or_else(|| args.path.join(".upkeep/github.json"));
    let mut target: Target = serde_json::from_slice(&pr_context::read(&target_path, 64 * 1024)?)
        .map_err(|_| Failure::new(5, "invalid GitHub delivery target"))?;
    if !component(&target.owner)
        || !component(&target.repository)
        || target.repository_id == 0
        || target.bot_id == 0
        || !azure::branch_name(&target.branch)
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
    let (report, title, body) = pr_context::render(&args.evidence, None)?;
    if !sha(&report.base_revision) {
        return Err(Failure::new(5, "GitHub requires a SHA-1 base commit"));
    }
    let embedded = delivery_files::embedded(&report)?;
    let changes = delivery_files::apply(&args.path, &report, &args.evidence.patch)?;
    if embedded.is_some_and(|files| files != changes) {
        return Err(Failure::new(
            5,
            "embedded delivery content differs from verified patch",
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
    // Include the candidate, so a subsequent update never changes an existing ref.
    let key = serde_json::to_vec(&(
        &target,
        &identity,
        &report.base_revision,
        &report.patch_sha256,
    ))
    .map_err(|_| Failure::new(5, "invalid target identity"))?;
    let source = format!("upkeep/{}", &digest_bytes(&key)[..32]);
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
            &target,
            args.replay_port,
            &source,
            &report.base_revision,
            &changes,
            &title,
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
    let output = serde_json::json!({"mode":if publish { "publish" } else { "dry_run" }, "publication":if deferral.is_some() { "deferred" } else { "eligible" }, "reason":deferral, "target":target, "expected_base":report.base_revision,
        "patch_sha256":report.patch_sha256, "files":changes.keys().collect::<Vec<_>>(),
        "pull_request_endpoint":format!("https://api.github.com/repos/{}/{}/pulls",target.owner,target.repository),
        "pull_request":{"head":source,"base":target.branch,"title":title,"body":body,"draft":true}, "observation":observation});
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &output)
        .map_err(|_| Failure::new(1, "cannot write GitHub preview"))?;
    writeln!(out).map_err(|_| Failure::new(1, "cannot write GitHub preview"))
}

struct Remote {
    agent: ureq::Agent,
    repository: String,
    token: Option<String>,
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
        let mut req = self
            .agent
            .get(format!("{}{path}", self.repository))
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "upkeep-bot")
            .header("X-GitHub-Api-Version", "2022-11-28");
        for (k, v) in query {
            req = req.query(*k, *v);
        }
        if let Some(token) = &self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = req
            .call()
            .map_err(|_| Failure::new(5, "GitHub request failed"))?;
        let status = response.status().as_u16();
        if status == 404 && missing {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(Failure::new(
                5,
                format!("GitHub request returned HTTP {status}"),
            ));
        }
        if response.headers().contains_key("link") {
            return Err(Failure::new(
                5,
                "GitHub result was paginated; state is ambiguous",
            ));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| Failure::new(5, "could not read bounded GitHub response"))?;
        serde_json::from_slice(&bytes)
            .map(Some)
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
    fn observe(
        &self,
        target: &Target,
        source: &str,
        expected: &str,
    ) -> Result<serde_json::Value, Failure> {
        #[derive(Deserialize)]
        struct Repository {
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
            number: u64,
            state: String,
            user: User,
            head: Head,
            base: Head,
        }
        let repository: Repository = self.required("", &[])?;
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
        let lookup = |name: &str| -> Result<Option<Reference>, Failure> {
            let reference: Option<Reference> =
                self.get(&format!("/git/ref/heads/{name}"), &[], true)?;
            if reference
                .as_ref()
                .is_some_and(|r| r.name != format!("refs/heads/{name}") || !sha(&r.object.sha))
            {
                return Err(Failure::new(5, "invalid GitHub ref result"));
            }
            Ok(reference)
        };
        let base = lookup(&target.branch)?
            .ok_or_else(|| Failure::new(5, "GitHub target branch does not exist"))?;
        if !base.object.sha.eq_ignore_ascii_case(expected) {
            return Err(Failure::new(
                5,
                "GitHub base advanced; regenerate the plan and patch",
            ));
        }
        let head = lookup(source)?;
        let pair = format!("{}:{source}", target.owner);
        let pulls: Vec<Pull> = self.required(
            "/pulls",
            &[
                ("state", "open"),
                ("head", &pair),
                ("base", &target.branch),
                ("per_page", "100"),
            ],
        )?;
        let pull = match &pulls[..] {
            [] => None,
            [p] if p.number > 0
                && p.state == "open"
                && p.user.id == target.bot_id
                && p.head.name == source
                && p.head.repo.id == target.repository_id
                && p.base.name == target.branch
                && p.base.repo.id == target.repository_id
                && p.base.sha.eq_ignore_ascii_case(&base.object.sha)
                && head
                    .as_ref()
                    .is_some_and(|h| h.object.sha.eq_ignore_ascii_case(&p.head.sha)) =>
            {
                Some(p.number)
            }
            _ => {
                return Err(Failure::new(
                    5,
                    "conflicting or foreign GitHub pull request state",
                ));
            }
        };
        let base_after = lookup(&target.branch)?;
        if !base_after
            .as_ref()
            .is_some_and(|r| r.object.sha.eq_ignore_ascii_case(&base.object.sha))
        {
            return Err(Failure::new(
                5,
                "GitHub target branch moved during inspection",
            ));
        }
        let head_after = lookup(source)?;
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
