//! Single-repository Source draft pilot. Only the winner of a new-ref push may POST.
use super::*;
use crate::{delivery_git::Git, review::Candidate};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

const PILOT_REPO: &str = "lhajoosten/source-app-pilot";
const PILOT_REPOSITORY_ID: &str = "11719152-f6ba-441b-b92a-0b72d1a4cce5";
const PILOT_INSTALLATION: &str = "1e95ed1e-803f-4873-b046-64118d55be15";

pub(in crate::source) fn publish(
    target: &Target,
    proposal: &Proposal<'_>,
    candidate: &Candidate,
    changes: &BTreeMap<PathBuf, String>,
) -> Result<Value, Failure> {
    let secret = pilot_secret(target)?;
    let remote = Remote::new(SOURCE);
    let grant = remote.grant(
        &target.installation_id,
        &secret,
        PILOT_REPO,
        GrantProfile::DisposablePilot,
    )?;
    let metadata: Repository = remote.get(&grant, RepositoryRead::Metadata)?;
    metadata.verify(target)?;
    if metadata.visibility.as_deref() != Some("private") {
        return Err(error(
            "publication requires an independently verified private repository",
        ));
    }
    let git = Git::new(
        format!("https://source.tanstack.com/@{PILOT_REPO}.git"),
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
    let (id, outcome) = delivery.run()?;
    candidate.published(
        ("pull_request", outcome),
        id,
        &head,
        (proposal.title, proposal.body),
    )
}

fn pilot_secret(target: &Target) -> Result<String, Failure> {
    if !std::env::var("UPKEEP_SOURCE_PILOT_PUBLISH").is_ok_and(|value| value == "true")
        || target.full_name() != PILOT_REPO
        || target.repository_id != PILOT_REPOSITORY_ID
        || target.installation_id != PILOT_INSTALLATION
        || target.branch != "main"
    {
        return Err(error(
            "publication unsupported outside the explicitly authorized disposable pilot",
        ));
    }
    authorized_secret(target)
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

    fn run(&self) -> Result<(u64, &'static str), Failure> {
        self.check_base()?;
        match self.git.ref_head(self.proposal.branch)?.as_deref() {
            Some(head) if head != self.head => {
                return Err(error("proposal ref already exists with different content"));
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
        self.grant.verify(
            PILOT_REPO,
            GrantProfile::DisposablePilot,
            jiff::Timestamp::now(),
        )?;
        if self.git.push_new(self.proposal.branch, self.head).is_err() {
            return self.existing();
        }
        self.create()
    }

    fn create(&self) -> Result<(u64, &'static str), Failure> {
        self.require_exact_refs()?;
        self.grant.verify(
            PILOT_REPO,
            GrantProfile::DisposablePilot,
            jiff::Timestamp::now(),
        )?;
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
            .post(format!("{}/repos/{PILOT_REPO}/pulls", self.remote.origin))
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
