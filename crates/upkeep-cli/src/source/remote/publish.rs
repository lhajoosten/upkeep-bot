//! Independently approved private Source draft. Only the winner of a new-ref push may POST.
use super::*;
use crate::{delivery_git::Git, review::Candidate};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rule {
    pattern: String,
    require_pull: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckSnapshot {
    base: String,
    head_sha: String,
    rules: CheckRules,
    checks: Vec<Check>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckRules {
    require_pull: bool,
}
#[derive(Deserialize)]
struct Check {
    name: String,
    state: String,
}
impl CheckSnapshot {
    fn verify(&self, base: &str, head: &str) -> Result<(), Failure> {
        let mut names = std::collections::BTreeSet::new();
        if self.base != base
            || self.head_sha != head
            || !self.rules.require_pull
            || self.checks.iter().any(|c| {
                c.name.trim().is_empty()
                    || c.state.trim().is_empty()
                    || !names.insert(c.name.trim())
            })
        {
            return Err(error(
                "check snapshot does not identify the protected draft head",
            ));
        }
        Ok(())
    }
}
pub(in crate::source) struct Approval<'a> {
    pub digest: &'a str,
    pub prior: Option<&'a crate::review::Review>,
}

fn preflight<'a>(
    remote: &Remote<'a>,
    target: &Target,
    digest: &str,
) -> Result<InstallationGrant, Failure> {
    if !std::env::var("UPKEEP_SOURCE_APPROVED_DRAFT").is_ok_and(|d| d == digest) {
        return Err(error(
            "publication unsupported without independent draft approval",
        ));
    }
    let repository = target.full_name();
    let secret = authorized_secret(target)?;
    let grant = remote.grant(
        &target.installation_id,
        &secret,
        &repository,
        GrantProfile::Draft,
    )?;
    let metadata: Repository = remote.get(&grant, RepositoryRead::Metadata)?;
    metadata.verify(target)?;
    if metadata.visibility.as_deref() != Some("private") {
        return Err(error(
            "publication requires an independently verified private repository",
        ));
    }
    Ok(grant)
}

pub(in crate::source) fn publish(
    target: &Target,
    proposal: &Proposal<'_>,
    candidate: &Candidate,
    changes: &BTreeMap<PathBuf, String>,
    approval: Approval<'_>,
) -> Result<Value, Failure> {
    let remote = Remote::new(SOURCE);
    let grant = preflight(&remote, target, approval.digest)?;
    let repository = target.full_name();
    let git = Git::new(
        format!("https://source.tanstack.com/@{repository}.git"),
        Some(grant.token.clone()),
        "upkeep-bot[app]",
    )?;
    let head = git.candidate(
        &target.branch,
        &target.base_revision,
        changes,
        proposal.title,
    )?;
    let delivery = Delivery {
        remote: &remote,
        grant: &grant,
        git: &git,
        target,
        proposal,
        head: &head,
    };
    let (id, outcome) = match approval.prior {
        Some(prior) => delivery.replay(prior.id, &prior.head)?,
        None => delivery.run()?,
    };
    candidate.published(
        ("pull_request", outcome),
        id,
        &head,
        (proposal.title, proposal.body),
    )
}

struct Delivery<'a> {
    remote: &'a Remote<'a>,
    grant: &'a InstallationGrant,
    git: &'a Git,
    target: &'a Target,
    proposal: &'a Proposal<'a>,
    head: &'a str,
}

impl Delivery<'_> {
    fn protected(&self) -> Result<(), Failure> {
        self.grant.verify(
            &self.target.full_name(),
            GrantProfile::Draft,
            jiff::Timestamp::now(),
        )?;
        let rules: Vec<Rule> = self.remote.get(self.grant, RepositoryRead::Rules)?;
        if !rules
            .iter()
            .any(|r| r.pattern == self.target.branch && r.require_pull)
        {
            return Err(error("an exact protected target rule is required"));
        }
        self.check_base()
    }
    fn check_base(&self) -> Result<(), Failure> {
        if self.git.ref_head(&self.target.branch)?.as_deref() != Some(&self.target.base_revision) {
            return Err(error("base moved; no publication receipt can be issued"));
        }
        Ok(())
    }

    fn require_exact_refs(&self) -> Result<(), Failure> {
        self.check_base()?;
        if self.git.ref_head(self.proposal.branch)?.as_deref() != Some(self.head) {
            return Err(error(
                "proposal ref is missing or differs from the prepared commit",
            ));
        }
        Ok(())
    }

    fn observe(&self) -> Result<Option<u64>, Failure> {
        let observation =
            self.remote
                .observe_pulls(self.grant, self.target, self.proposal, "all")?;
        if let Some(id) = observation.active_draft {
            if observation.head.as_deref() != Some(self.head) {
                return Err(error("draft head differs from the prepared commit"));
            }
            let checks: CheckSnapshot = self.remote.get(self.grant, RepositoryRead::Checks(id))?;
            checks.verify(&self.target.branch, self.head)?;
            self.require_exact_refs()?;
            return Ok(Some(id));
        }
        Ok(None)
    }

    fn reconcile(&self) -> Result<Option<u64>, Failure> {
        for wait in [0, 200, 600] {
            std::thread::sleep(Duration::from_millis(wait));
            if let Some(id) = self.observe()? {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    fn replay(&self, id: u64, head: &str) -> Result<(u64, &'static str), Failure> {
        if self.head != head {
            return Err(error("prior head differs from the prepared tree"));
        }
        self.require_exact_refs()?;
        let observed = self.existing()?;
        if observed.0 != id {
            return Err(error("prior draft identity changed"));
        }
        Ok(observed)
    }
    fn run(&self) -> Result<(u64, &'static str), Failure> {
        self.check_base()?;
        match self.git.ref_head(self.proposal.branch)?.as_deref() {
            Some(head) if head != self.head => {
                return Err(error(
                    "proposal ref already exists with different content; conditional same-draft refresh unsupported",
                ));
            }
            Some(_) => return self.existing(),
            None => {}
        }
        if self.observe()?.is_some() {
            return Err(error(
                "proposal ref changed during publication; inspect existing draft",
            ));
        }
        self.check_base()?;
        self.protected()?;
        if self.git.push_new(self.proposal.branch, self.head).is_err() {
            return self.existing();
        }
        self.create()
    }

    fn create(&self) -> Result<(u64, &'static str), Failure> {
        self.protected()?;
        self.require_exact_refs()?;
        let issued = self.post_draft()?;
        let id = self.reconcile()?.ok_or_else(|| {
            error("Source draft creation is unconfirmed; preserve the branch and inspect manually")
        })?;
        if issued.is_some_and(|number| number != id) {
            return Err(error("created draft differs from reconciled draft"));
        }
        Ok((
            id,
            if issued.is_some() {
                "created"
            } else {
                "reconciled"
            },
        ))
    }

    fn existing(&self) -> Result<(u64, &'static str), Failure> {
        let id = self.reconcile()?.ok_or_else(|| error(
            "proposal ref creation was not won or an existing draft is unconfirmed; no create retry",
        ))?;
        Ok((id, "existing"))
    }

    fn post_draft(&self) -> Result<Option<u64>, Failure> {
        let body = json!({
            "title": self.proposal.title,
            "body": self.proposal.body,
            "base": self.target.branch,
            "head": self.proposal.branch,
            "draft": true,
        });
        let result = self
            .remote
            .agent
            .post(format!(
                "{}/repos/{}/pulls",
                self.remote.origin,
                self.target.full_name()
            ))
            .header("Authorization", bearer(&self.grant.token)?)
            .header("Content-Type", "application/json")
            .send(body.to_string().as_bytes());
        if let Ok(response) = &result {
            let status = response.status().as_u16();
            if (400..500).contains(&status) && !matches!(status, 408 | 409 | 422 | 429) {
                return Err(error(&format!("draft creation returned HTTP {status}")));
            }
        }
        #[derive(Deserialize)]
        struct Created {
            number: u64,
        }
        Ok(decode::<Created>(result, "draft creation")
            .ok()
            .map(|draft| draft.number))
    }
}

#[cfg(all(test, unix))]
mod tests;
