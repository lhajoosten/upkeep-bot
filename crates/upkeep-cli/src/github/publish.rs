//! Create-only publication. Occupied refs require independently verifiable PR provenance.
mod state;
use super::{Failure, RefreshReview, Remote, Target, sha};
use crate::branch_handoff::{self, Handoff};
use crate::review::{Candidate, Review};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

fn text<'a>(v: &'a Value, p: &str) -> Result<&'a str, Failure> {
    v.pointer(p)
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::new(5, "invalid GitHub response"))
}
fn git_blob(content: &str) -> String {
    let bytes = format!("blob {}\0{content}", content.len());
    ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, bytes.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
type Tree = BTreeMap<String, (String, String, String)>;

fn write_category(path: &str) -> &'static str {
    match path.split('/').nth(2) {
        Some("blobs") => "blob",
        Some("trees") => "tree",
        Some("commits") => "commit",
        Some("refs") => "ref",
        _ if path == "/pulls" => "pull",
        _ => "other",
    }
}

impl Remote {
    fn post(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        self.write(path, body, false)
    }

    fn patch(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        self.write(path, body, true)
    }

    fn write(&self, path: &str, body: &Value, update: bool) -> Result<Value, Failure> {
        let url = format!("{}{path}", self.repository);
        let mut req = if update {
            self.agent.patch(url)
        } else {
            self.agent.post(url)
        }
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "upkeep-bot")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("Content-Type", "application/json");
        if let Some(token) = &self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = req
            .send(body.to_string().as_bytes())
            .map_err(|_| Failure::new(5, "GitHub write outcome is ambiguous"))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let category = write_category(path);
            return Err(Failure::new(
                5,
                format!("GitHub write rejected ({category}, HTTP {status})"),
            ));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| Failure::new(5, "GitHub write outcome is ambiguous"))?;
        serde_json::from_slice(&bytes)
            .map_err(|_| Failure::new(5, "GitHub write outcome is ambiguous"))
    }
    fn reference(&self, name: &str) -> Result<Option<String>, Failure> {
        let result: Option<Value> = self.get(&format!("/git/ref/heads/{name}"), &[], true)?;
        result
            .map(|r| {
                if text(&r, "/ref")? != format!("refs/heads/{name}") {
                    return Err(Failure::new(5, "invalid GitHub ref"));
                }
                let id = text(&r, "/object/sha")?;
                if !sha(id) {
                    return Err(Failure::new(5, "invalid GitHub ref"));
                }
                Ok(id.to_owned())
            })
            .transpose()
    }
    fn tree(&self, id: &str) -> Result<Tree, Failure> {
        let result: Value = self.required(&format!("/git/trees/{id}"), &[("recursive", "1")])?;
        if text(&result, "/sha")? != id || result["truncated"] != false {
            return Err(Failure::new(5, "GitHub tree is incomplete"));
        }
        parse_tree(&result)
    }
}

fn parse_tree(result: &Value) -> Result<Tree, Failure> {
    let entries = result["tree"]
        .as_array()
        .ok_or_else(|| Failure::new(5, "invalid GitHub tree"))?;
    let mut tree = BTreeMap::new();
    for e in entries {
        let path = text(e, "/path")?.to_owned();
        let mode = text(e, "/mode")?.to_owned();
        let kind = text(e, "/type")?.to_owned();
        let hash = text(e, "/sha")?.to_owned();
        if !sha(&hash) {
            return Err(Failure::new(5, "invalid GitHub tree"));
        }
        // Directory IDs change when descendants change, but their paths and modes must remain.
        let hash = if kind == "tree" { String::new() } else { hash };
        if tree.insert(path, (mode, kind, hash)).is_some() {
            return Err(Failure::new(5, "invalid GitHub tree"));
        }
    }
    Ok(tree)
}

pub(super) struct Publication<'a> {
    pub base: &'a str,
    pub changes: &'a BTreeMap<PathBuf, String>,
    pub title: &'a str,
    pub body: &'a str,
    pub pin_input: Option<&'a BTreeMap<String, &'a str>>,
    pub persist_state: bool,
    pub reconcile_only: bool,
    pub refresh_review: Option<&'a RefreshReview>,
}

pub(super) fn create(
    options: &branch_handoff::Args,
    target: &Target,
    port: Option<u16>,
    candidate: &mut Candidate,
    publication: Publication<'_>,
) -> Result<Value, Failure> {
    let Publication {
        base,
        changes,
        title,
        body,
        pin_input,
        persist_state,
        reconcile_only,
        refresh_review,
    } = publication;
    authorize_runner(target)?;
    let remote = Remote::new(target, port)?;
    verify_scope(&remote, target)?;
    let mut state = if persist_state {
        Some(state::State::load(&remote, candidate, title, body)?)
    } else {
        None
    };
    if let Some(state) = &state {
        candidate.prior = state.prior();
    }
    let draft = Draft {
        candidate,
        target,
        source: candidate.source.as_str(),
        base,
        title,
        body,
        pin_input,
        replay: port.is_some(),
        reconcile_only,
        refresh_review,
        refresh_pending: state.as_ref().is_some_and(state::State::has_pending),
    };
    draft.run(&remote, options, changes, state.as_mut())
}

impl Draft<'_> {
    fn run(
        &self,
        remote: &Remote,
        options: &branch_handoff::Args,
        changes: &BTreeMap<PathBuf, String>,
        mut state: Option<&mut state::State>,
    ) -> Result<Value, Failure> {
        if self.reconcile_only {
            let state =
                state.ok_or_else(|| Failure::new(5, "reconciliation requires durable state"))?;
            return self.reconcile_pending(remote, changes, state);
        }
        let (base_tree, expected, edits) = self.prepare(remote, changes)?;
        if let Some(result) = self.prior_decision(remote, &expected)? {
            return Ok(result);
        }
        if let Some(state) = &mut state {
            state.reserve(remote)?;
        }
        let observation = self.deliver(remote, options, base_tree, expected, edits)?;
        if let Some(state) = &mut state {
            state.complete(remote, &observation)?;
        }
        Ok(observation)
    }

    fn reconcile_pending(
        &self,
        remote: &Remote,
        changes: &BTreeMap<PathBuf, String>,
        state: &mut state::State,
    ) -> Result<Value, Failure> {
        let deferred = || json!({"outcome":"deferred", "reason":"capacity"});
        if !state.has_pending() {
            return Ok(deferred());
        }
        let (_, expected, _) = self.prepare(remote, changes)?;
        let Some((id, head)) = self.reconcile(remote, &expected, None)? else {
            return Ok(deferred());
        };
        let observation = self.published("reconciled", id, &head)?;
        state.complete(remote, &observation)?;
        Ok(observation)
    }

    fn deliver(
        &self,
        remote: &Remote,
        options: &branch_handoff::Args,
        base_tree: String,
        expected: Tree,
        edits: Vec<Edit<'_>>,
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
                "github-v1",
                self.replay,
                target,
                target.app_id,
                source,
                base,
                title,
                body,
            ),
        )?;
        if let Some((id, head)) = self.reconcile(remote, &expected, handoff.head())? {
            return self.published("existing", id, &head);
        }
        if let Some(head) = handoff.head() {
            return self.resume(remote, head, &expected, &handoff);
        }
        let tree_id = create_tree(remote, &base_tree, edits, &expected)?;
        let commit_id = create_commit(remote, title, base, &tree_id)?;
        self.publish(remote, &commit_id, &expected, &handoff)
    }

    fn published(&self, outcome: &str, id: u64, head: &str) -> Result<Value, Failure> {
        self.candidate
            .published("pull_request", outcome, id, head, self.title, self.body)
    }

    fn prior_decision(&self, remote: &Remote, expected: &Tree) -> Result<Option<Value>, Failure> {
        let Some(old) = &self.candidate.prior else {
            if self.refresh_review.is_some() {
                return Err(Failure::new(
                    5,
                    "stale review approval has no matching receipt",
                ));
            }
            return Ok(None);
        };
        let (detail, active) = self.prior_detail(remote, expected, old)?;
        let head = remote.reference(&old.source)?;
        if self.refresh_review.is_some()
            || (self.refresh_pending && !active && self.candidate.same_targets(old))
        {
            self.verify_refresh(remote, old, &detail, head.as_deref())?;
            return Ok(None);
        }
        self.candidate.decision(
            old,
            active,
            head.as_deref(),
            "pull_request",
            self.title,
            self.body,
        )
    }

    fn prior_detail(
        &self,
        remote: &Remote,
        expected: &Tree,
        old: &Review,
    ) -> Result<(Value, bool), Failure> {
        let detail: Value = remote.required(&format!("/pulls/{}", old.id), &[])?;
        old.check_text(&detail["title"], &detail["body"])?;
        let active = self.check_prior(&detail, old)?;
        if active
            && old.source == self.source
            && self
                .reconcile(remote, expected, Some(&old.head))?
                .map(|(id, _)| id)
                != Some(old.id)
        {
            return Err(Failure::new(5, "prior GitHub pull request history changed"));
        }
        Ok((detail, active))
    }

    fn verify_refresh(
        &self,
        remote: &Remote,
        old: &Review,
        detail: &Value,
        head: Option<&str>,
    ) -> Result<(), Failure> {
        if !self.valid_refresh(old, detail, head) {
            return Err(Failure::new(
                5,
                "stale review approval differs from the closed dependency receipt",
            ));
        }
        let commit: Value = remote.required(&format!("/git/commits/{}", old.head), &[])?;
        let parent = commit["parents"]
            .as_array()
            .and_then(|parents| match parents.as_slice() {
                [parent] => parent["sha"].as_str(),
                _ => None,
            });
        if commit["sha"] != old.head
            || parent.is_none_or(|parent| !sha(parent) || parent == self.base)
        {
            return Err(Failure::new(
                5,
                "stale review does not have a different verified base",
            ));
        }
        Ok(())
    }

    fn valid_refresh(&self, old: &Review, detail: &Value, head: Option<&str>) -> bool {
        self.pin_input.is_none()
            && self
                .refresh_review
                .is_none_or(|approval| approval.id == old.id && approval.head == old.head)
            && detail["state"] == "closed"
            && detail["merged"] == false
            && head.is_none_or(|head| head == old.head)
            && self.candidate.same_targets(old)
            && self.source != old.source
    }

    fn check_prior(&self, p: &Value, old: &Review) -> Result<bool, Failure> {
        if p["number"] != old.id
            || p["user"]["id"] != self.target.bot_id
            || p["head"]["repo"]["id"] != self.target.repository_id
            || p["base"]["repo"]["id"] != self.target.repository_id
            || p["head"]["ref"] != old.source
            || p["head"]["sha"] != old.head
            || p["base"]["ref"] != self.target.branch
        {
            return Err(Failure::new(
                5,
                "prior GitHub pull request identity changed",
            ));
        }

        match p["state"].as_str() {
            Some("open") if p["draft"] == true => Ok(true),
            Some("closed") => Ok(false),
            _ => Err(Failure::new(
                5,
                "prior GitHub pull request state requires review",
            )),
        }
    }
}

fn authorize_runner(target: &Target) -> Result<(), Failure> {
    let authorize = |key: &str, expected: &str| std::env::var(key).is_ok_and(|v| v == expected);
    if target.app_id == 0
        || !authorize(
            "UPKEEP_GITHUB_REPOSITORY_ID",
            &target.repository_id.to_string(),
        )
        || !authorize(
            "UPKEEP_GITHUB_TARGET_REF",
            &format!("refs/heads/{}", target.branch),
        )
        || !authorize("UPKEEP_GITHUB_APP_ID", &target.app_id.to_string())
        || !authorize("UPKEEP_GITHUB_BOT_ID", &target.bot_id.to_string())
    {
        return Err(Failure::new(
            5,
            "runner must authorize the GitHub repository, base ref, App and bot identity",
        ));
    }
    Ok(())
}

fn verify_scope(remote: &Remote, target: &Target) -> Result<(), Failure> {
    let repo: Value = remote.required("", &[])?;
    if repo["id"].as_u64() != Some(target.repository_id)
        || !text(&repo, "/full_name")?
            .eq_ignore_ascii_case(&format!("{}/{}", target.owner, target.repository))
    {
        return Err(Failure::new(
            5,
            "GitHub repository identity differs from target",
        ));
    }
    let install = installation(remote)?;
    let repos = install["repositories"].as_array();
    if install["total_count"].as_u64() != Some(1)
        || repos.is_none_or(|r| {
            r.len() != 1
                || r[0]["id"].as_u64() != Some(target.repository_id)
                || !r[0]["full_name"].as_str().is_some_and(|n| {
                    n.eq_ignore_ascii_case(&format!("{}/{}", target.owner, target.repository))
                })
        })
    {
        return Err(Failure::new(
            5,
            "GitHub installation token must be scoped to the target repository",
        ));
    }
    Ok(())
}

fn installation(remote: &Remote) -> Result<Value, Failure> {
    // The trusted runner mints the App token; GitHub confirms its single-repository scope.
    let origin = remote
        .repository
        .split("/repos/")
        .next()
        .ok_or_else(|| Failure::new(5, "invalid GitHub origin"))?;
    let mut req = remote
        .agent
        .get(format!("{origin}/installation/repositories"))
        .query("per_page", "100")
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "upkeep-bot")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(token) = &remote.token {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let mut res = req
        .call()
        .map_err(|_| Failure::new(5, "cannot verify GitHub App installation"))?;
    if res.status().as_u16() != 200 || res.headers().contains_key("link") {
        return Err(Failure::new(5, "cannot verify GitHub App installation"));
    }
    let data = res
        .body_mut()
        .with_config()
        .limit(65536)
        .read_to_vec()
        .map_err(|_| Failure::new(5, "invalid GitHub App installation"))?;
    let install: Value = serde_json::from_slice(&data)
        .map_err(|_| Failure::new(5, "invalid GitHub App installation"))?;
    Ok(install)
}

fn base_tree(remote: &Remote, base: &str) -> Result<String, Failure> {
    let base_commit: Value = remote.required(&format!("/git/commits/{base}"), &[])?;
    if text(&base_commit, "/sha")? != base {
        return Err(Failure::new(5, "invalid GitHub base commit"));
    }
    let base_tree = text(&base_commit, "/tree/sha")?;
    if !sha(base_tree) {
        return Err(Failure::new(5, "invalid GitHub base tree"));
    }
    Ok(base_tree.to_owned())
}

struct Edit<'a> {
    path: &'a str,
    mode: String,
    hash: String,
    content: &'a str,
}

fn prepare_edits<'a>(
    expected: &mut Tree,
    changes: &'a BTreeMap<PathBuf, String>,
) -> Result<Vec<Edit<'a>>, Failure> {
    let mut edits = Vec::new();
    for (path, content) in changes {
        let path = path
            .to_str()
            .ok_or_else(|| Failure::new(5, "invalid delivery path"))?;
        let entry = expected
            .get_mut(path)
            .ok_or_else(|| Failure::new(5, "missing GitHub base file"))?;
        if entry.1 != "blob" || !matches!(entry.0.as_str(), "100644" | "100755") {
            return Err(Failure::new(5, "invalid GitHub base file mode"));
        }
        entry.2 = git_blob(content);
        edits.push(Edit {
            path,
            mode: entry.0.clone(),
            hash: entry.2.clone(),
            content,
        });
    }
    Ok(edits)
}

struct Draft<'a> {
    candidate: &'a Candidate,
    target: &'a Target,
    source: &'a str,
    base: &'a str,
    title: &'a str,
    body: &'a str,
    pin_input: Option<&'a BTreeMap<String, &'a str>>,
    replay: bool,
    reconcile_only: bool,
    refresh_review: Option<&'a RefreshReview>,
    refresh_pending: bool,
}

impl Draft<'_> {
    fn prepare<'a>(
        &self,
        remote: &Remote,
        changes: &'a BTreeMap<PathBuf, String>,
    ) -> Result<(String, Tree, Vec<Edit<'a>>), Failure> {
        self.check_base(remote)?;
        let base_tree = base_tree(remote, self.base)?;
        let mut expected = remote.tree(&base_tree)?;
        if let Some(originals) = self.pin_input
            && originals.iter().any(|(path, original)| {
                expected
                    .get(path)
                    .is_none_or(|(_, _, id)| id != &git_blob(original))
            })
        {
            return Err(Failure::new(
                5,
                "reviewed workflow differs from GitHub base blob",
            ));
        }
        let edits = prepare_edits(&mut expected, changes)?;
        Ok((base_tree, expected, edits))
    }

    fn publish(
        &self,
        remote: &Remote,
        commit_id: &str,
        expected: &Tree,
        handoff: &Handoff,
    ) -> Result<Value, Failure> {
        let source = self.source;
        self.check_base(remote)?;
        if remote
            .post(
                "/git/refs",
                &json!({"ref":format!("refs/heads/{source}"),"sha":commit_id}),
            )
            .is_err()
        {
            return match self.reconcile(remote, expected, None)? {
                Some((id, head)) => self.published("reconciled", id, &head),
                None => Err(Failure::new(
                    5,
                    "GitHub source creation outcome is ambiguous",
                )),
            };
        }
        if remote.reference(source)?.as_deref() != Some(commit_id) {
            return Err(Failure::new(5, "GitHub source moved during creation"));
        }
        self.check_base(remote)?;
        if let Some(result) = handoff.record(commit_id)? {
            return Ok(result);
        }
        self.submit(remote, expected)
    }

    fn resume(
        &self,
        remote: &Remote,
        head: &str,
        expected: &Tree,
        handoff: &Handoff,
    ) -> Result<Value, Failure> {
        self.verify_content(remote, head, expected)?;
        handoff.claim()?;
        self.submit(remote, expected)
    }

    fn submit(&self, remote: &Remote, expected: &Tree) -> Result<Value, Failure> {
        let Self {
            source,
            target,
            title,
            body,
            ..
        } = *self;
        // A maintainer can reactivate an older review during staging.
        if let Some(result) = self.prior_decision(remote, expected)? {
            return Ok(result);
        }
        let posted = remote.post(
            "/pulls",
            &json!({"head":source,"base":target.branch,"title":title,"body":body,"draft":true}),
        );
        // Even a successful response must be corroborated with an independently fetched PR.
        match self.reconcile(remote, expected, None)? {
            Some((id, head)) => self.published(
                if posted.is_ok() {
                    "created"
                } else {
                    "reconciled"
                },
                id,
                &head,
            ),
            None => Err(Failure::new(
                5,
                "GitHub pull request creation outcome is ambiguous",
            )),
        }
    }

    fn check_base(&self, remote: &Remote) -> Result<(), Failure> {
        if self.pin_input.is_some() {
            let repo: Value = remote.required("", &[])?;
            if repo["id"] != self.target.repository_id
                || repo["default_branch"] != self.target.branch
            {
                return Err(Failure::new(
                    5,
                    "GitHub default branch differs from pin target",
                ));
            }
        }
        if !self.reconcile_only
            && remote.reference(&self.target.branch)?.as_deref() != Some(self.base)
        {
            return Err(Failure::new(
                5,
                "GitHub base advanced; regenerate the plan and patch",
            ));
        }
        Ok(())
    }
    fn verify_identity(&self, p: &Value, h: &str) -> Result<(), Failure> {
        let Self {
            target,
            title,
            body,
            source,
            ..
        } = *self;
        if p["user"]["id"].as_u64() != Some(target.bot_id)
            || p["state"] != "open"
            || p["draft"] != true
            || p["title"] != title
            || p["body"] != body
            || p["head"]["ref"] != source
            || p["head"]["sha"] != h
            || p["head"]["repo"]["id"].as_u64() != Some(target.repository_id)
            || !self.matches_base(p)
        {
            return Err(Failure::new(
                5,
                "conflicting or foreign GitHub pull request state",
            ));
        }
        Ok(())
    }

    fn matches_base(&self, pull: &Value) -> bool {
        let base = &pull["base"];
        base["ref"] == self.target.branch
            && base["repo"]["id"].as_u64() == Some(self.target.repository_id)
            && base["sha"].as_str().is_some_and(sha)
            && (self.reconcile_only || base["sha"] == self.base)
    }

    fn verify_content(&self, remote: &Remote, h: &str, expected: &Tree) -> Result<(), Failure> {
        let Self { source, base, .. } = *self;
        let commit: Value = remote.required(&format!("/git/commits/{h}"), &[])?;
        if text(&commit, "/sha")? != h
            || commit["parents"]
                .as_array()
                .is_none_or(|p| p.len() != 1 || p[0]["sha"] != base)
            || remote.tree(text(&commit, "/tree/sha")?)? != *expected
        {
            return Err(Failure::new(
                5,
                "GitHub pull request content differs from verified candidate",
            ));
        }
        self.check_base(remote)?;
        if remote.reference(source)?.as_deref() != Some(h) {
            return Err(Failure::new(5, "GitHub source moved during verification"));
        }
        Ok(())
    }

    fn reconcile(
        &self,
        remote: &Remote,
        expected: &Tree,
        resume: Option<&str>,
    ) -> Result<Option<(u64, String)>, Failure> {
        let Self { target, source, .. } = *self;
        let pair = format!("{}:{source}", target.owner);
        let head = remote.reference(source)?;
        let pulls: Vec<Value> = remote.required(
            "/pulls",
            &[("state", "all"), ("head", &pair), ("per_page", "100")],
        )?;
        if resume.is_some() && resume != head.as_deref() {
            return Err(Failure::new(5, "GitHub source differs from staged head"));
        }
        if pulls.is_empty() {
            return if head.is_none() || resume.is_some() {
                Ok(None)
            } else {
                Err(Failure::new(
                    5,
                    "occupied GitHub source ref has no trusted pull request",
                ))
            };
        }
        if pulls.len() != 1 {
            return Err(Failure::new(5, "conflicting GitHub pull requests"));
        }
        let p = &pulls[0];
        let h = head.ok_or_else(|| Failure::new(5, "missing GitHub source ref"))?;
        let id = self.verify_review(remote, p, &h, expected)?;
        Ok(Some((id, h)))
    }

    fn verify_review(
        &self,
        remote: &Remote,
        p: &Value,
        h: &str,
        expected: &Tree,
    ) -> Result<u64, Failure> {
        self.verify_identity(p, h)?;
        let id = p["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or_else(|| Failure::new(5, "invalid GitHub pull request"))?;
        let detail: Value = remote.required(&format!("/pulls/{id}"), &[])?;
        if detail["number"] != id {
            return Err(Failure::new(5, "GitHub pull request moved"));
        }
        self.verify_identity(&detail, h)?;
        self.verify_content(remote, h, expected)?;
        Ok(id)
    }
}

fn create_tree(
    remote: &Remote,
    base_tree: &str,
    edits: Vec<Edit<'_>>,
    expected: &Tree,
) -> Result<String, Failure> {
    let mut entries = Vec::new();
    for Edit {
        path,
        mode,
        hash,
        content,
    } in edits
    {
        let blob = remote.post("/git/blobs", &json!({"content":content,"encoding":"utf-8"}))?;
        if text(&blob, "/sha")? != hash {
            return Err(Failure::new(5, "GitHub blob differs from verified content"));
        }
        entries.push(json!({"path":path,"mode":mode,"type":"blob","sha":hash}));
    }
    let tree = remote.post("/git/trees", &json!({"base_tree":base_tree,"tree":entries}))?;
    let tree_id = text(&tree, "/sha")?;
    if !sha(tree_id) || remote.tree(tree_id)? != *expected {
        return Err(Failure::new(
            5,
            "GitHub tree differs from verified candidate",
        ));
    }
    Ok(tree_id.to_owned())
}

fn create_commit(
    remote: &Remote,
    title: &str,
    base: &str,
    tree_id: &str,
) -> Result<String, Failure> {
    let commit = remote.post(
        "/git/commits",
        &json!({"message":title,"tree":tree_id,"parents":[base]}),
    )?;
    let commit_id = text(&commit, "/sha")?;
    if !sha(commit_id) {
        return Err(Failure::new(5, "invalid GitHub commit"));
    }
    let verified_commit: Value = remote.required(&format!("/git/commits/{commit_id}"), &[])?;
    if text(&verified_commit, "/sha")? != commit_id
        || verified_commit["parents"]
            .as_array()
            .is_none_or(|p| p.len() != 1 || p[0]["sha"] != base)
        || text(&verified_commit, "/tree/sha")? != tree_id
    {
        return Err(Failure::new(
            5,
            "GitHub commit differs from verified candidate",
        ));
    }
    Ok(commit_id.to_owned())
}
