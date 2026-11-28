//! Create-only publication. Occupied refs require independently verifiable PR provenance.
use super::{Failure, Remote, Target, sha};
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
    fn tree(&self, id: &str) -> Result<BTreeMap<String, (String, String, String)>, Failure> {
        let result: Value = self.required(&format!("/git/trees/{id}"), &[("recursive", "1")])?;
        if text(&result, "/sha")? != id || result["truncated"] != false {
            return Err(Failure::new(5, "GitHub tree is incomplete"));
        }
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
}

#[allow(clippy::too_many_arguments)]
pub(super) fn create(
    target: &Target,
    port: Option<u16>,
    source: &str,
    base: &str,
    changes: &BTreeMap<PathBuf, String>,
    title: &str,
    body: &str,
) -> Result<Value, Failure> {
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
    let remote = Remote::new(target, port)?;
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
    let check_base = || -> Result<(), Failure> {
        if remote.reference(&target.branch)?.as_deref() != Some(base) {
            return Err(Failure::new(
                5,
                "GitHub base advanced; regenerate the plan and patch",
            ));
        }
        Ok(())
    };
    check_base()?;
    let base_commit: Value = remote.required(&format!("/git/commits/{base}"), &[])?;
    if text(&base_commit, "/sha")? != base {
        return Err(Failure::new(5, "invalid GitHub base commit"));
    }
    let base_tree = text(&base_commit, "/tree/sha")?;
    if !sha(base_tree) {
        return Err(Failure::new(5, "invalid GitHub base tree"));
    }
    let mut expected = remote.tree(base_tree)?;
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
        edits.push((path.to_owned(), entry.0.clone(), entry.2.clone(), content));
    }
    let pair = format!("{}:{source}", target.owner);
    let reconcile = || -> Result<Option<u64>, Failure> {
        let head = remote.reference(source)?;
        let pulls: Vec<Value> = remote.required(
            "/pulls",
            &[
                ("state", "all"),
                ("head", &pair),
                ("base", &target.branch),
                ("per_page", "100"),
            ],
        )?;
        if pulls.is_empty() {
            return if head.is_none() {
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
        let commit: Value = remote.required(&format!("/git/commits/{h}"), &[])?;
        if text(&commit, "/sha")? != h
            || commit["parents"]
                .as_array()
                .is_none_or(|p| p.len() != 1 || p[0]["sha"] != base)
            || remote.tree(text(&commit, "/tree/sha")?)? != expected
        {
            return Err(Failure::new(
                5,
                "GitHub pull request content differs from verified candidate",
            ));
        }
        check_base()?;
        if remote.reference(source)?.as_deref() != Some(&h) {
            return Err(Failure::new(5, "GitHub source moved during verification"));
        }
        p["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .map(Some)
            .ok_or_else(|| Failure::new(5, "invalid GitHub pull request"))
    };
    if let Some(id) = reconcile()? {
        return Ok(json!({"outcome":"existing", "pull_request":id}));
    }
    let mut entries = Vec::new();
    for (path, mode, hash, content) in edits {
        let blob = remote.post("/git/blobs", &json!({"content":content,"encoding":"utf-8"}))?;
        if text(&blob, "/sha")? != hash {
            return Err(Failure::new(5, "GitHub blob differs from verified content"));
        }
        entries.push(json!({"path":path,"mode":mode,"type":"blob","sha":hash}));
    }
    let tree = remote.post("/git/trees", &json!({"base_tree":base_tree,"tree":entries}))?;
    let tree_id = text(&tree, "/sha")?;
    if !sha(tree_id) || remote.tree(tree_id)? != expected {
        return Err(Failure::new(
            5,
            "GitHub tree differs from verified candidate",
        ));
    }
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
    check_base()?;
    if remote
        .post(
            "/git/refs",
            &json!({"ref":format!("refs/heads/{source}"),"sha":commit_id}),
        )
        .is_err()
    {
        return match reconcile()? {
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
    check_base()?;
    let posted = remote.post(
        "/pulls",
        &json!({"head":source,"base":target.branch,"title":title,"body":body,"draft":true}),
    );
    // Even a successful response must be corroborated with an independently fetched PR.
    match reconcile()? {
        Some(id) => Ok(
            json!({"outcome": if posted.is_ok() { "created" } else { "reconciled" }, "pull_request":id}),
        ),
        None => Err(Failure::new(
            5,
            "GitHub pull request creation outcome is ambiguous",
        )),
    }
}
