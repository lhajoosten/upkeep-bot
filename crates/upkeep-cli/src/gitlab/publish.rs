//! GitLab create-only transport and draft merge request publication.
use super::{Failure, Remote, Target};
use crate::branch_handoff::{self, Handoff};
use crate::delivery_git::Git;
use crate::review::{Candidate, Review};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

fn git_transport(
    target: &Target,
    replay: Option<&Path>,
    token: Option<String>,
) -> Result<Git, Failure> {
    let destination = match replay {
        Some(path) => path
            .canonicalize()
            .ok()
            .and_then(|p| url::Url::from_file_path(p).ok())
            .map(|url| url.to_string())
            .ok_or_else(|| Failure::new(5, "invalid replay repository"))?,
        None => format!("https://gitlab.com/{}.git", target.project_path),
    };
    Git::new(destination, token, "oauth2")
}

impl Remote {
    fn post_merge_request(&self, body: &Value) -> Result<(), Failure> {
        let mut request = self
            .agent
            .post(format!("{}/merge_requests", self.project))
            .header("User-Agent", "upkeep-bot")
            .header("Content-Type", "application/json");
        if let Some(token) = &self.token {
            request = request.header("PRIVATE-TOKEN", token);
        }
        let response = request
            .send(body.to_string().as_bytes())
            .map_err(|_| Failure::new(5, "GitLab merge request creation outcome is ambiguous"))?;
        if !(200..300).contains(&response.status().as_u16()) {
            return Err(Failure::new(
                5,
                "GitLab merge request creation rejected or ambiguous",
            ));
        }
        Ok(())
    }
    fn user(&self) -> Result<u64, Failure> {
        let origin = self
            .project
            .split("/api/v4/projects/")
            .next()
            .ok_or_else(|| Failure::new(5, "invalid GitLab origin"))?;
        let mut request = self
            .agent
            .get(format!("{origin}/api/v4/user"))
            .header("User-Agent", "upkeep-bot");
        if let Some(token) = &self.token {
            request = request.header("PRIVATE-TOKEN", token);
        }
        let mut response = request
            .call()
            .map_err(|_| Failure::new(5, "cannot verify GitLab bot"))?;
        if response.status().as_u16() != 200 {
            return Err(Failure::new(5, "cannot verify GitLab bot"));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(65536)
            .read_to_vec()
            .map_err(|_| Failure::new(5, "cannot verify GitLab bot"))?;
        let user: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Failure::new(5, "cannot verify GitLab bot"))?;
        user["id"]
            .as_u64()
            .ok_or_else(|| Failure::new(5, "cannot verify GitLab bot"))
    }
}

pub(super) struct Publication<'a> {
    pub base: &'a str,
    pub changes: &'a BTreeMap<PathBuf, String>,
    pub title: &'a str,
    pub body: &'a str,
}

pub(super) fn create(
    options: &branch_handoff::Args,
    target: &Target,
    (port, replay): (Option<u16>, Option<&Path>),
    candidate: &Candidate,
    publication: Publication<'_>,
) -> Result<Value, Failure> {
    let Publication {
        base,
        changes,
        title,
        body,
    } = publication;
    let source = candidate.source.as_str();
    authorize_runner(target)?;
    let remote = verified_remote(target, port)?;
    let git = git_transport(target, replay, remote.token.clone())?;
    let commit = git.candidate(&target.branch, base, changes, title)?;
    let draft = Draft {
        candidate,
        target,
        base,
        source,
        title,
        body,
        commit: &commit,
    };
    if let Some(result) = draft.prior_decision(&remote)? {
        return Ok(result);
    }
    draft.deliver(&remote, &git, options, port)
}

impl Draft<'_> {
    fn deliver(
        &self,
        remote: &Remote,
        git: &Git,
        options: &branch_handoff::Args,
        port: Option<u16>,
    ) -> Result<Value, Failure> {
        let Self {
            source,
            target,
            candidate,
            title,
            body,
            base,
            ..
        } = *self;
        let handoff = options.prepare(
            candidate.prior.as_ref(),
            (
                "gitlab-v1",
                port.is_some(),
                target,
                source,
                base,
                title,
                body,
            ),
        )?;
        if let Some(id) = self.reconcile(remote, handoff.head())? {
            return self.published("existing", id);
        }
        if handoff.head().is_some() {
            self.check_branch(remote)?;
            handoff.claim()?;
            return self.submit(remote);
        }
        self.publish(remote, git, &handoff)
    }

    fn published(&self, outcome: &str, id: u64) -> Result<Value, Failure> {
        self.candidate.published(
            ("merge_request", outcome),
            id,
            self.commit,
            (self.title, self.body),
        )
    }

    fn prior_decision(&self, remote: &Remote) -> Result<Option<Value>, Failure> {
        let Some(old) = &self.candidate.prior else {
            return Ok(None);
        };
        self.check_base(remote)?;
        let detail: Value = remote.required(&format!("/merge_requests/{}", old.id), &[])?;
        old.check_text(&detail["title"], &detail["description"])?;
        let active = self.check_prior(&detail, old)?;
        if active
            && old.source == self.source
            && self.reconcile(remote, Some(&old.head))? != Some(old.id)
        {
            return Err(Failure::new(
                5,
                "prior GitLab merge request history changed",
            ));
        }
        let head = remote.branch(&old.source)?.map(|b| b.commit.id);
        self.candidate.decision(
            old,
            (active, head.as_deref()),
            "merge_request",
            (self.title, self.body),
        )
    }

    fn check_prior(&self, m: &Value, old: &Review) -> Result<bool, Failure> {
        if m["iid"] != old.id
            || m["author"]["id"] != self.target.bot_id
            || m["source_project_id"] != self.target.project_id
            || m["target_project_id"] != self.target.project_id
            || m["source_branch"] != old.source
            || m["sha"] != old.head
            || m["target_branch"] != self.target.branch
        {
            return Err(Failure::new(
                5,
                "prior GitLab merge request identity changed",
            ));
        }

        match m["state"].as_str() {
            Some("opened") if m["draft"] == true => Ok(true),
            Some("closed" | "merged") => Ok(false),
            _ => Err(Failure::new(
                5,
                "prior GitLab merge request state requires review",
            )),
        }
    }
}

fn authorize_runner(target: &Target) -> Result<(), Failure> {
    let authorized = |key: &str, value: &str| std::env::var(key).is_ok_and(|v| v == value);
    if !authorized("UPKEEP_GITLAB_PROJECT_ID", &target.project_id.to_string())
        || !authorized(
            "UPKEEP_GITLAB_TARGET_REF",
            &format!("refs/heads/{}", target.branch),
        )
        || !authorized("UPKEEP_GITLAB_BOT_ID", &target.bot_id.to_string())
        || !authorized(
            "UPKEEP_GITLAB_TOKEN_PROJECT_ID",
            &target.project_id.to_string(),
        )
        || !authorized("UPKEEP_GITLAB_TOKEN_KIND", "project")
    {
        return Err(Failure::new(
            5,
            "runner must authorize GitLab project, base ref, bot and project-scoped token",
        ));
    }
    Ok(())
}

fn verified_remote(target: &Target, port: Option<u16>) -> Result<Remote, Failure> {
    let remote = Remote::new(target, port)?;
    let project: Value = remote.required("", &[])?;
    if project["id"].as_u64() != Some(target.project_id)
        || project["path_with_namespace"] != target.project_path
        || remote.user()? != target.bot_id
    {
        return Err(Failure::new(
            5,
            "GitLab project or bot identity differs from target",
        ));
    }
    Ok(remote)
}

struct Draft<'a> {
    candidate: &'a Candidate,
    target: &'a Target,
    base: &'a str,
    source: &'a str,
    title: &'a str,
    body: &'a str,
    commit: &'a str,
}

impl Draft<'_> {
    fn check_base(&self, remote: &Remote) -> Result<(), Failure> {
        if !remote
            .branch(&self.target.branch)?
            .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(self.base))
        {
            return Err(Failure::new(
                5,
                "GitLab base advanced; regenerate the plan and patch",
            ));
        }
        Ok(())
    }

    fn matches(&self, m: &Value) -> bool {
        let Self {
            target,
            source,
            title,
            body,
            commit,
            ..
        } = *self;
        m["iid"].as_u64().is_some_and(|id| id > 0)
            && m["state"] == "opened"
            && m["draft"] == true
            && m["title"] == title
            && m["description"] == body
            && m["author"]["id"].as_u64() == Some(target.bot_id)
            && m["source_project_id"].as_u64() == Some(target.project_id)
            && m["target_project_id"].as_u64() == Some(target.project_id)
            && m["source_branch"] == source
            && m["target_branch"] == target.branch
            && m["sha"] == commit
    }

    fn vacant_or_staged(
        &self,
        expected: Option<&str>,
        observed: Option<&str>,
    ) -> Result<bool, Failure> {
        if let Some(head) = expected
            && (head != self.commit || observed != Some(head))
        {
            return Err(Failure::new(5, "GitLab source differs from staged head"));
        }
        Ok(observed.is_none() || expected.is_some())
    }

    fn reconcile(&self, remote: &Remote, resume: Option<&str>) -> Result<Option<u64>, Failure> {
        let Self { source, commit, .. } = *self;
        self.check_base(remote)?;
        let head = remote.branch(source)?;
        let requests: Vec<Value> = remote.required(
            "/merge_requests",
            &[
                ("state", "all"),
                ("source_branch", source),
                ("per_page", "100"),
            ],
        )?;
        let ready = self.vacant_or_staged(resume, head.as_ref().map(|b| b.commit.id.as_str()))?;
        if requests.is_empty() {
            return if ready {
                Ok(None)
            } else {
                Err(Failure::new(
                    5,
                    "occupied GitLab source has no trusted merge request",
                ))
            };
        }
        if requests.len() != 1 {
            return Err(Failure::new(5, "conflicting GitLab merge requests"));
        }
        let mr = &requests[0];
        if !self.matches(mr)
            || !head
                .as_ref()
                .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(commit))
        {
            return Err(Failure::new(
                5,
                "conflicting or foreign GitLab merge request",
            ));
        }
        let id = mr["iid"]
            .as_u64()
            .ok_or_else(|| Failure::new(5, "invalid GitLab merge request"))?;
        self.verify_readback(remote, id)?;
        Ok(Some(id))
    }

    fn verify_readback(&self, remote: &Remote, id: u64) -> Result<(), Failure> {
        let current: Value = remote.required(&format!("/merge_requests/{id}"), &[])?;
        if current["iid"].as_u64() != Some(id) || !self.matches(&current) {
            return Err(Failure::new(5, "GitLab merge request moved"));
        }
        self.check_base(remote)?;
        if !remote
            .branch(self.source)?
            .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(self.commit))
        {
            return Err(Failure::new(5, "GitLab source moved"));
        }
        Ok(())
    }

    fn publish(&self, remote: &Remote, git: &Git, handoff: &Handoff) -> Result<Value, Failure> {
        let Self { source, commit, .. } = *self;
        self.check_base(remote)?;
        if git.push_new(source, commit).is_err() {
            return match self.reconcile(remote, None)? {
                Some(id) => self.published("reconciled", id),
                None => Err(Failure::new(
                    5,
                    "GitLab source creation outcome is ambiguous",
                )),
            };
        }
        self.check_branch(remote)?;
        if let Some(result) = handoff.record(commit)? {
            return Ok(result);
        }
        self.submit(remote)
    }

    fn check_branch(&self, remote: &Remote) -> Result<(), Failure> {
        if !remote
            .branch(self.source)?
            .is_some_and(|b| b.commit.id.eq_ignore_ascii_case(self.commit))
        {
            return Err(Failure::new(5, "GitLab source moved during creation"));
        }
        self.check_base(remote)
    }

    fn submit(&self, remote: &Remote) -> Result<Value, Failure> {
        let Self {
            target,
            source,
            title,
            body,
            ..
        } = *self;
        // A maintainer can reactivate an older review during staging.
        if let Some(result) = self.prior_decision(remote)? {
            return Ok(result);
        }
        let posted = remote.post_merge_request(&json!({"source_branch":source,"target_branch":target.branch,"title":title,"description":body}));
        match self.reconcile(remote, None)? {
            Some(id) => self.published(
                if posted.is_ok() {
                    "created"
                } else {
                    "reconciled"
                },
                id,
            ),
            None => Err(Failure::new(
                5,
                "GitLab merge request creation outcome is ambiguous",
            )),
        }
    }
}
