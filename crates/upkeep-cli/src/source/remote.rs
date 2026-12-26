//! TanStack Source installation preflight and read-only REST observations.
use super::{Failure, Target, revision};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::Duration;

const READ_ACTIONS: [&str; 2] = ["contents:read", "pulls:read"];
const SOURCE: &str = "https://source.tanstack.com/api/v1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallationGrant {
    token: String,
    expires_at: Expiration,
    actions: Vec<String>,
    // Source returns a list for picked repositories and "all" for account-wide scope.
    repos: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Expiration {
    Milliseconds(i64),
    Timestamp(String),
}

impl InstallationGrant {
    fn verify(&self, repository: &str, now: jiff::Timestamp) -> Result<(), Failure> {
        let expiry = match &self.expires_at {
            Expiration::Milliseconds(value) => jiff::Timestamp::from_millisecond(*value)
                .map_err(|_| error("invalid installation token expiration"))?,
            Expiration::Timestamp(value) => value
                .parse()
                .map_err(|_| error("invalid installation token expiration"))?,
        };
        let remaining = expiry.as_millisecond() - now.as_millisecond();
        if self.repos != [repository]
            || self.actions.len() != READ_ACTIONS.len()
            || !READ_ACTIONS
                .iter()
                .all(|action| self.actions.iter().any(|grant| grant == action))
            || !credential(&self.token)
            || !(1..=3_600_000).contains(&remaining)
        {
            return Err(error(
                "installation token is expired or differs from the single-repository read scope",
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

    fn grant(
        &self,
        installation: &str,
        app_secret: &str,
        repository: &str,
    ) -> Result<InstallationGrant, Failure> {
        let response = self
            .agent
            .post(format!("{}/app/installs/{installation}/token", self.origin))
            .header("Authorization", format!("Bearer {app_secret}"))
            .send(&[][..]);
        let grant: InstallationGrant = decode(response, "installation token exchange")?;
        grant.verify(repository, jiff::Timestamp::now())?;
        Ok(grant)
    }

    fn get<T: DeserializeOwned>(
        &self,
        grant: &InstallationGrant,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, Failure> {
        let mut request = self
            .agent
            .get(format!("{}{path}", self.origin))
            .header("Authorization", format!("Bearer {}", grant.token));
        for (name, value) in query {
            request = request.query(*name, *value);
        }
        decode(request.call(), "repository inspection")
    }

    fn observe(
        &self,
        grant: &InstallationGrant,
        target: &Target,
        proposal: &Proposal<'_>,
    ) -> Result<Observation, Failure> {
        let repository = target.full_name();
        let path = format!("/repos/{repository}");
        let metadata: Repository = self.get(grant, &path, &[])?;
        metadata.verify(target)?;
        let pulls: PullPage = self.get(
            grant,
            &format!("{path}/pulls"),
            &[("state", "open"), ("head", proposal.branch)],
        )?;
        if pulls.next.is_some() {
            return Err(error("pull request result is paginated"));
        }
        match pulls.items.as_slice() {
            [] => Ok(Observation {
                active_draft: None,
                head: None,
                ref_verified: false,
            }),
            [item] if item.number > 0 && revision(&item.head_sha) => {
                let pull: Pull = self.get(grant, &format!("{path}/pulls/{}", item.number), &[])?;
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

fn verify_pull(
    pull: &Pull,
    summary: &PullSummary,
    target: &Target,
    proposal: &Proposal<'_>,
) -> Result<(), Failure> {
    if pull.number != summary.number
        || pull.state != "open"
        || !pull.draft
        || pull.author != "upkeep-bot[app]"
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

pub(super) fn inspect(target: &Target, proposal: &Proposal<'_>) -> Result<Observation, Failure> {
    if !std::env::var("UPKEEP_SOURCE_REPOSITORY_ID")
        .is_ok_and(|value| value == target.repository_id)
        || !std::env::var("UPKEEP_SOURCE_INSTALLATION_ID")
            .is_ok_and(|value| value == target.installation_id)
    {
        return Err(error(
            "runner must allowlist the repository and installation IDs",
        ));
    }
    let secret = std::env::var("UPKEEP_SOURCE_APP_SECRET")
        .ok()
        .filter(|value| value.starts_with("tsk_") && credential(value))
        .ok_or_else(|| error("installation inspection requires the protected app secret"))?;
    let remote = Remote::new(SOURCE);
    let grant = remote.grant(&target.installation_id, &secret, &target.full_name())?;
    remote.observe(&grant, target, proposal)
}

#[cfg(test)]
mod tests;
