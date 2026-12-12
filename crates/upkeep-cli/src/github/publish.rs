//! Create-only publication. Occupied refs require independently verifiable PR provenance.
use super::{Failure, Remote, Target, sha};
use crate::branch_handoff::{self, Handoff};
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

impl Remote {
    fn post(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        let mut req = self
            .agent
            .post(format!("{}{path}", self.repository))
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
        if !(200..300).contains(&response.status().as_u16()) {
            return Err(Failure::new(
                5,
                "GitHub write was rejected or outcome is ambiguous",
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

#[allow(clippy::too_many_arguments)]
pub(super) fn create(
    options: &branch_handoff::Args,
    target: &Target,
    port: Option<u16>,
    source: &str,
    base: &str,
    changes: &BTreeMap<PathBuf, String>,
    title: &str,
    body: &str,
) -> Result<Value, Failure> {
    authorize_runner(target)?;
    let remote = Remote::new(target, port)?;
    verify_scope(&remote, target)?;
    let draft = Draft {
        target,
        source,
        base,
        title,
        body,
    };
    let (base_tree, expected, edits) = draft.prepare(&remote, changes)?;
    let handoff = options.prepare((
        "github-v1",
        port.is_some(),
        target,
        target.app_id,
        source,
        base,
        title,
        body,
    ))?;
    if let Some(id) = draft.reconcile(&remote, &expected, handoff.head())? {
        return Ok(json!({"outcome":"existing", "pull_request":id}));
    }
    if let Some(head) = handoff.head() {
        return draft.resume(&remote, head, &expected, &handoff);
    }
    let tree_id = create_tree(&remote, &base_tree, edits, &expected)?;
    let commit_id = create_commit(&remote, title, base, &tree_id)?;
    draft.publish(&remote, &commit_id, &expected, &handoff)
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
    target: &'a Target,
    source: &'a str,
    base: &'a str,
    title: &'a str,
    body: &'a str,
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
                Some(id) => Ok(json!({"outcome":"reconciled", "pull_request":id})),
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
        let posted = remote.post(
            "/pulls",
            &json!({"head":source,"base":target.branch,"title":title,"body":body,"draft":true}),
        );
        // Even a successful response must be corroborated with an independently fetched PR.
        match self.reconcile(remote, expected, None)? {
            Some(id) => Ok(
                json!({"outcome": if posted.is_ok() { "created" } else { "reconciled" }, "pull_request":id}),
            ),
            None => Err(Failure::new(
                5,
                "GitHub pull request creation outcome is ambiguous",
            )),
        }
    }

    fn check_base(&self, remote: &Remote) -> Result<(), Failure> {
        if remote.reference(&self.target.branch)?.as_deref() != Some(self.base) {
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
            base,
        } = *self;
        if p["user"]["id"].as_u64() != Some(target.bot_id)
            || p["state"] != "open"
            || p["draft"] != true
            || p["title"] != title
            || p["body"] != body
            || p["head"]["ref"] != source
            || p["head"]["sha"] != h
            || p["head"]["repo"]["id"].as_u64() != Some(target.repository_id)
            || p["base"]["ref"] != target.branch
            || p["base"]["repo"]["id"].as_u64() != Some(target.repository_id)
            || p["base"]["sha"] != base
        {
            return Err(Failure::new(
                5,
                "conflicting or foreign GitHub pull request state",
            ));
        }
        Ok(())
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
    ) -> Result<Option<u64>, Failure> {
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
        self.verify_identity(p, &h)?;
        self.verify_content(remote, &h, expected)?;
        p["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .map(Some)
            .ok_or_else(|| Failure::new(5, "invalid GitHub pull request"))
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
