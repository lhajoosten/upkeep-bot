//! TanStack Source installation preflight and read-only REST observations.
use super::{Failure, Target, revision};
mod picked;
mod publish;
pub(super) use publish::{Approval, publish};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::Duration;

const READ_ACTIONS: [&str; 2] = ["contents:read", "pulls:read"];
const DRAFT_ACTIONS: [&str; 4] = [
    "contents:read",
    "contents:write",
    "pulls:read",
    "pulls:create",
];
const PILOT_ACTIONS: [&str; 5] = [
    "contents:read",
    "contents:write",
    "pulls:read",
    "pulls:create",
    "surfaces:write",
];
const SOURCE: &str = "https://source.tanstack.com/api/v1";

#[derive(Clone, Copy)]
pub(super) enum GrantProfile {
    ReadOnly,
    Draft,
    DisposablePilot,
}

impl GrantProfile {
    fn actions(self) -> &'static [&'static str] {
        match self {
            Self::Draft => &DRAFT_ACTIONS,
            Self::ReadOnly => &READ_ACTIONS,
            Self::DisposablePilot => &PILOT_ACTIONS,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RepositoryScope {
    Picked(Vec<String>),
    All(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallationGrant {
    token: String,
    expires_at: Expiration,
    actions: Vec<String>,
    repos: RepositoryScope,
    #[serde(skip)]
    bound_repository: String,
    #[serde(skip)]
    binding: Option<PickedBinding>,
}

struct PickedBinding {
    target: String,
    approved: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Expiration {
    Milliseconds(i64),
    Timestamp(String),
}

impl InstallationGrant {
    fn scope_matches(&self, target: &Target, profile: GrantProfile, allow_all_repos: bool) -> bool {
        match (&self.binding, &self.repos) {
            (None, RepositoryScope::Picked(repos)) => repos.as_slice() == [target.full_name()],
            (None, RepositoryScope::All(value)) => {
                value == "all" && target.allow_all_repos && allow_all_repos
            }
            (Some(binding), RepositoryScope::Picked(repos)) => {
                matches!(profile, GrantProfile::DisposablePilot)
                    && binding.target == target.full_name()
                    && picked::matches(repos, &binding.target, &binding.approved)
            }
            (Some(_), RepositoryScope::All(_)) => false,
        }
    }

    fn actions_match(&self, profile: GrantProfile) -> bool {
        let expected = profile.actions();
        let surface_extra = matches!(profile, GrantProfile::Draft)
            && self.actions.len() == expected.len() + 1
            && self.actions.iter().any(|action| action == "surfaces:write");
        (self.actions.len() == expected.len() || surface_extra)
            && expected
                .iter()
                .all(|action| self.actions.iter().any(|grant| grant == action))
            && self.actions.iter().all(|action| {
                expected.contains(&action.as_str())
                    || (matches!(profile, GrantProfile::Draft) && action == "surfaces:write")
            })
    }

    fn verify(
        &self,
        target: &Target,
        profile: GrantProfile,
        allow_all_repos: bool,
        now: jiff::Timestamp,
    ) -> Result<(), Failure> {
        let expiry = match &self.expires_at {
            Expiration::Milliseconds(value) => jiff::Timestamp::from_millisecond(*value)
                .map_err(|_| error("invalid installation token expiration"))?,
            Expiration::Timestamp(value) => value
                .parse()
                .map_err(|_| error("invalid installation token expiration"))?,
        };
        let remaining = expiry.as_millisecond() - now.as_millisecond();
        if !self.scope_matches(target, profile, allow_all_repos)
            || !self.actions_match(profile)
            || !credential(&self.token)
            || !(1..=3_600_000).contains(&remaining)
        {
            return Err(error(
                "installation token is expired or differs from the required allowlisted grant profile",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    id: String,
    owner: String,
    name: String,
    default_branch: String,
    object_format: String,
    archived: bool,
    viewer_can_administer: bool,
    visibility: Option<String>,
}

impl Repository {
    fn verify(&self, target: &Target) -> Result<(), Failure> {
        if self.id != target.repository_id
            || self.owner != target.owner
            || self.name != target.repository
            || self.default_branch != target.branch
            || self.object_format != "sha1"
            || self.archived
            || self.viewer_can_administer
        {
            return Err(error(
                "repository identity, default branch or access differs from target",
            ));
        }
        Ok(())
    }

    fn verify_private(&self, target: &Target) -> Result<(), Failure> {
        self.verify(target)?;
        if self.visibility.as_deref() != Some("private") {
            return Err(error(
                "publication requires an independently verified private repository",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct PullPage {
    items: Vec<PullSummary>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullSummary {
    number: u64,
    head_sha: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    merged_at: Option<i64>,
    merge_commit_sha: Option<String>,
    number: u64,
    state: String,
    draft: bool,
    author: String,
    base: String,
    head: String,
    head_repo: String,
    base_sha: String,
    head_sha: String,
    title: String,
    body: String,
}

#[derive(Serialize)]
pub(super) struct Observation {
    active_draft: Option<u64>,
    head: Option<String>,
    // PR comparison facts do not attest the live ref or branch ownership.
    ref_verified: bool,
}

fn error(message: &str) -> Failure {
    Failure::new(5, format!("Source {message}"))
}

fn credential(value: &str) -> bool {
    !value.is_empty() && value.len() <= 16_384 && value.bytes().all(|byte| byte.is_ascii_graphic())
}

// The installation token can authorize writes at Source. Keep this transport
// limited to named reads and construct every route from the verified repository.
enum RepositoryRead<'a> {
    Metadata,
    Rules,
    Checks(u64),
    Pulls {
        head: &'a str,
        state: &'static str,
        cursor: Option<&'a str>,
    },
    Pull {
        number: u64,
    },
}

fn bearer(value: &str) -> Result<ureq::http::HeaderValue, Failure> {
    let mut header = ureq::http::HeaderValue::from_str(&format!("Bearer {value}"))
        .map_err(|_| error("invalid credential header"))?;
    header.set_sensitive(true);
    Ok(header)
}

struct Remote<'a> {
    agent: ureq::Agent,
    origin: &'a str,
}

impl<'a> Remote<'a> {
    fn new(origin: &'a str) -> Self {
        Self {
            agent: ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(15)))
                .http_status_as_error(false)
                .build()
                .new_agent(),
            origin,
        }
    }

    fn inspect_installation(
        &self,
        target: &Target,
        secret: &str,
        profile: GrantProfile,
        proposal: &Proposal<'_>,
    ) -> Result<Observation, Failure> {
        let grant = self.grant(target, secret, profile, all_repos_authorized(target))?;
        self.observe(&grant, target, proposal)
    }

    fn grant(
        &self,
        target: &Target,
        app_secret: &str,
        profile: GrantProfile,
        allow_all_repos: bool,
    ) -> Result<InstallationGrant, Failure> {
        let response = self
            .agent
            .post(format!(
                "{}/app/installs/{}/token",
                self.origin, target.installation_id
            ))
            .header("Authorization", bearer(app_secret)?)
            .send(&[][..]);
        let mut grant: InstallationGrant = decode(response, "installation token exchange")?;
        grant.bound_repository = target.full_name();
        if matches!(profile, GrantProfile::DisposablePilot)
            && let Some(value) = std::env::var_os("UPKEEP_SOURCE_PICKED_REPOSITORIES")
        {
            grant.binding = Some(PickedBinding {
                target: target.full_name(),
                approved: value
                    .into_string()
                    .map_err(|_| error("invalid picked list"))?,
            });
        }
        grant.verify(target, profile, allow_all_repos, jiff::Timestamp::now())?;
        Ok(grant)
    }

    fn get<T: DeserializeOwned>(
        &self,
        grant: &InstallationGrant,
        operation: RepositoryRead<'_>,
    ) -> Result<T, Failure> {
        let base = format!("{}/repos/{}", self.origin, grant.bound_repository);
        let request = match operation {
            RepositoryRead::Metadata => self.agent.get(base),
            RepositoryRead::Rules => self.agent.get(format!("{base}/ci/rules")),
            RepositoryRead::Checks(id) => self.agent.get(format!("{base}/pulls/{id}/checks")),
            RepositoryRead::Pulls {
                head,
                state,
                cursor,
            } => {
                let request = self
                    .agent
                    .get(format!("{base}/pulls"))
                    .query("state", state)
                    .query("head", head);
                if let Some(next) = cursor {
                    request.query("cursor", next)
                } else {
                    request
                }
            }
            RepositoryRead::Pull { number } => self.agent.get(format!("{base}/pulls/{number}")),
        }
        .header("Authorization", bearer(&grant.token)?);
        decode(request.call(), "repository inspection")
    }

    fn observe(
        &self,
        grant: &InstallationGrant,
        target: &Target,
        proposal: &Proposal<'_>,
    ) -> Result<Observation, Failure> {
        let metadata: Repository = self.get(grant, RepositoryRead::Metadata)?;
        metadata.verify(target)?;
        self.observe_pulls(grant, target, proposal, "open")
    }

    fn pull_matches(
        &self,
        grant: &InstallationGrant,
        head: &str,
        state: &'static str,
    ) -> Result<Vec<PullSummary>, Failure> {
        let mut cursor = None;
        let mut seen = std::collections::BTreeSet::new();
        let mut items = Vec::new();
        for _ in 0..4 {
            let page: PullPage = self.get(
                grant,
                RepositoryRead::Pulls {
                    head,
                    state,
                    cursor: cursor.as_deref(),
                },
            )?;
            items.extend(page.items);
            if items.len() > 1 {
                return Err(error("pull request matches are ambiguous"));
            }
            let Some(next) = page.next else {
                return Ok(items);
            };
            if next.trim().is_empty() || next.len() > 1024 || !seen.insert(next.clone()) {
                return Err(error("invalid pull request cursor"));
            }
            cursor = Some(next);
        }
        Err(error("pull request pagination budget exhausted"))
    }

    fn observe_pulls(
        &self,
        grant: &InstallationGrant,
        target: &Target,
        proposal: &Proposal<'_>,
        state: &'static str,
    ) -> Result<Observation, Failure> {
        let pulls = self.pull_matches(grant, proposal.branch, state)?;
        match pulls.as_slice() {
            [] => Ok(Observation {
                active_draft: None,
                head: None,
                ref_verified: false,
            }),
            [item] if item.number > 0 && revision(&item.head_sha) => {
                let pull: Pull = self.get(
                    grant,
                    RepositoryRead::Pull {
                        number: item.number,
                    },
                )?;
                verify_pull(&pull, item, target, proposal)?;
                Ok(Observation {
                    active_draft: Some(pull.number),
                    head: Some(pull.head_sha),
                    ref_verified: false,
                })
            }
            _ => Err(error("pull request matches are ambiguous")),
        }
    }
}

fn decode<T: DeserializeOwned>(
    result: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    operation: &str,
) -> Result<T, Failure> {
    let mut response = result.map_err(|_| error(&format!("{operation} request failed")))?;
    let status = response.status();
    if !status.is_success() {
        return Err(error(&format!(
            "{operation} returned HTTP {}",
            status.as_u16()
        )));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_vec()
        .map_err(|_| {
            error(&format!(
                "{operation} returned an unreadable or oversized response"
            ))
        })?;
    serde_json::from_slice(&bytes)
        .map_err(|_| error(&format!("{operation} returned an invalid response")))
}

pub(super) struct Proposal<'a> {
    pub branch: &'a str,
    pub title: &'a str,
    pub body: &'a str,
}

fn require_open(pull: &Pull) -> Result<(), Failure> {
    if pull.state == "merged" {
        return Err(
            if pull.merged_at.is_some_and(|v| v > 0)
                && pull.merge_commit_sha.as_deref().is_some_and(revision)
            {
                error("proposal history includes a merge; review the current base")
            } else {
                error("incomplete merge identity")
            },
        );
    }
    if pull.merge_commit_sha.is_some()
        || pull.merged_at.is_some()
        || pull.state != "open"
        || !pull.draft
    {
        return Err(error("expected an open unmerged draft"));
    }
    Ok(())
}

fn verify_pull(
    pull: &Pull,
    summary: &PullSummary,
    target: &Target,
    proposal: &Proposal<'_>,
) -> Result<(), Failure> {
    require_open(pull)?;
    if pull.number != summary.number
        || pull.author != target.actor()
        || pull.base != target.branch
        || pull.head != proposal.branch
        || pull.head_repo != target.full_name()
        || pull.base_sha != target.base_revision
        || pull.head_sha != summary.head_sha
        || pull.title != proposal.title
        || pull.body != proposal.body
    {
        return Err(error(
            "existing pull request differs from the expected draft; operator review required",
        ));
    }
    Ok(())
}

pub(super) fn inspect(
    target: &Target,
    profile: GrantProfile,
    proposal: &Proposal<'_>,
) -> Result<Observation, Failure> {
    let secret = authorized_secret(target)?;
    Remote::new(SOURCE).inspect_installation(target, &secret, profile, proposal)
}

struct RunnerBinding<'a> {
    app: &'a str,
    owner: &'a str,
    repository: &'a str,
    repository_id: &'a str,
    installation_id: &'a str,
}

fn all_repos_authorized(target: &Target) -> bool {
    let binding = RunnerBinding {
        app: &std::env::var("UPKEEP_SOURCE_APP_SLUG").unwrap_or_default(),
        owner: &std::env::var("UPKEEP_SOURCE_OWNER").unwrap_or_default(),
        repository: &std::env::var("UPKEEP_SOURCE_REPOSITORY").unwrap_or_default(),
        repository_id: &std::env::var("UPKEEP_SOURCE_REPOSITORY_ID").unwrap_or_default(),
        installation_id: &std::env::var("UPKEEP_SOURCE_INSTALLATION_ID").unwrap_or_default(),
    };
    runner_binding_matches(
        target,
        std::env::var("UPKEEP_SOURCE_ALLOW_ALL_REPOS").is_ok_and(|v| v == "true"),
        &binding,
    )
}

fn runner_binding_matches(target: &Target, allow_all: bool, binding: &RunnerBinding<'_>) -> bool {
    target.allow_all_repos
        && allow_all
        && binding.app == target.app_slug
        && binding.owner == target.owner
        && binding.repository == target.repository
        && binding.repository_id == target.repository_id
        && binding.installation_id == target.installation_id
}

fn authorized_secret(target: &Target) -> Result<String, Failure> {
    let app =
        std::env::var_os("UPKEEP_SOURCE_APP_SLUG").unwrap_or_else(|| super::DEFAULT_APP.into());
    if app != target.app_slug.as_str()
        || !std::env::var("UPKEEP_SOURCE_OWNER").is_ok_and(|value| value == target.owner)
        || !std::env::var("UPKEEP_SOURCE_REPOSITORY").is_ok_and(|value| value == target.repository)
        || !std::env::var("UPKEEP_SOURCE_REPOSITORY_ID")
            .is_ok_and(|value| value == target.repository_id)
        || !std::env::var("UPKEEP_SOURCE_INSTALLATION_ID")
            .is_ok_and(|value| value == target.installation_id)
    {
        return Err(error(
            "runner must allowlist the repository and installation IDs and app slug",
        ));
    }
    std::env::var("UPKEEP_SOURCE_APP_SECRET")
        .ok()
        .filter(|value| value.starts_with("tsk_") && credential(value))
        .ok_or_else(|| error("installation inspection requires the protected app secret"))
}

#[cfg(test)]
mod tests;
