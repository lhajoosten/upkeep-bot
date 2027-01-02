//! Read Azure repository state through the fixed service origin or a loopback replay.
pub(super) mod groups;
mod refresh;
use super::{Failure, Target};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::{Duration, Instant};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
// Azure ref updates can outpace the PR list/detail read models. Retry only an
// exact pre-promotion source SHA after the staged CAS and all other PR metadata match.
const POST_CAS_READBACK_ATTEMPTS: usize = 5;
const POST_CAS_READBACK_DELAY: Duration = Duration::from_millis(200);

// A server delay is a minimum. Leave ambiguous or unsupported values (including
// HTTP dates) to a later run instead of guessing when the service is ready.
fn retry_delay(response: &ureq::http::Response<ureq::Body>, attempt: usize) -> Option<Duration> {
    use ring::rand::SecureRandom;

    if !matches!(response.status().as_u16(), 429 | 502..=504) {
        return None;
    }
    let backoff = *[100, 200].get(attempt)?;
    let mut values = response.headers().get_all("Retry-After").iter();
    let seconds = match values.next() {
        None => 0,
        Some(value) => {
            let text = value.to_str().ok()?;
            if values.next().is_some() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            text.parse().ok()?
        }
    };
    let mut jitter = [0];
    ring::rand::SystemRandom::new().fill(&mut jitter).ok()?;
    Duration::from_secs(seconds)
        .max(Duration::from_millis(backoff))
        .checked_add(Duration::from_millis(u64::from(jitter[0] % 64)))
}

pub(super) struct Remote {
    agent: ureq::Agent,
    repository: String,
    bearer: Option<String>,
    organization: String,
    repository_id: String,
    refreshable_groups: bool,
}

#[derive(Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Ledger {
    held: Option<String>,
    ready: bool,
    slots: std::collections::BTreeMap<String, Option<u64>>,
}

struct Guard<'a> {
    name: &'a str,
    bot: &'a str,
    base: &'a str,
    head: String,
    token: String,
    ledger: Ledger,
    limit: Option<u32>,
}

pub(super) struct PostCasReadback<'a> {
    previous_head: &'a str,
    head: &'a str,
    staging: &'a str,
    target_head: &'a str,
    title: &'a serde_json::Value,
    description: &'a serde_json::Value,
}

fn ledger_file(ledger: &Ledger) -> Result<String, Failure> {
    let json = serde_json::to_string(ledger)
        .map_err(|_| Failure::new(5, "invalid coordination ledger"))?;
    Ok(format!("{json}\n"))
}

fn ledger_marker(contents: &str) -> String {
    format!(
        "Upkeep coordination v3: {}",
        super::digest_bytes(contents.as_bytes())
    )
}

#[derive(Deserialize)]
struct Page<T> {
    value: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ref {
    name: String,
    object_id: String,
    creator: Option<Identity>,
}

#[derive(Deserialize)]
struct Identity {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    pull_request_id: u64,
    source_ref_name: String,
    target_ref_name: String,
    status: String,
    fork_source: Option<serde_json::Value>,
}

#[derive(Serialize)]
pub(super) struct Observation {
    base_head: String,
    source_head: Option<String>,
    active_pull_request: Option<u64>,
    iteration_statuses: Option<IterationStatuses>,
}

#[derive(Serialize)]
struct IterationStatuses {
    iteration: u64,
    source_commit: String,
    statuses: Vec<StatusObservation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Iteration {
    id: u64,
    source_ref_commit: Option<Commit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    commit_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    id: u64,
    iteration_id: Option<u64>,
    context: StatusContext,
    state: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct StatusContext {
    name: String,
    #[serde(default)]
    genre: String,
}

#[derive(Serialize)]
struct StatusObservation {
    id: u64,
    context: StatusContext,
    state: String,
}

#[derive(Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct TreeEntry {
    relative_path: String,
    mode: String,
    git_object_type: String,
    object_id: String,
}

fn git_hash(kind: &str, bytes: &[u8]) -> String {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY);
    ctx.update(format!("{kind} {}\0", bytes.len()).as_bytes());
    ctx.update(bytes);
    ctx.finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn oid_bytes(id: &str) -> Result<Vec<u8>, Failure> {
    if id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Failure::new(5, "invalid Azure tree object ID"));
    }
    (0..40)
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&id[i..i + 2], 16)
                .map_err(|_| Failure::new(5, "invalid Azure tree object ID"))
        })
        .collect()
}

fn active_id(
    pulls: &[Pull],
    source: &str,
    base: &str,
    has_source: bool,
) -> Result<Option<u64>, Failure> {
    Ok(match pulls {
        [] => None,
        [pr] if pr.source_ref_name == source
            && pr.target_ref_name == base
            && pr.status == "active"
            && pr.pull_request_id > 0
            && has_source =>
        {
            Some(pr.pull_request_id)
        }
        _ => return Err(Failure::new(5, "conflicting Azure pull request state")),
    })
}

impl TreeEntry {
    fn validate(&self) -> Result<(), Failure> {
        let name = &self.relative_path;
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
            || !matches!(
                (self.mode.as_str(), self.git_object_type.as_str()),
                ("40000", "tree") | ("100644" | "100755" | "120000", "blob") | ("160000", "commit")
            )
        {
            return Err(Failure::new(5, "invalid Azure tree entry"));
        }
        oid_bytes(&self.object_id)?;
        Ok(())
    }
}

fn root_tree(value: &serde_json::Value, expected: &str) -> Result<String, Failure> {
    if value["commitId"] != expected {
        return Err(Failure::new(5, "Azure commit identity mismatch"));
    }
    let id = value["treeId"]
        .as_str()
        .ok_or_else(|| Failure::new(5, "missing Azure root tree"))?;
    oid_bytes(id)?;
    Ok(id.to_owned())
}

fn check_blob(
    old: &TreeEntry,
    new: &TreeEntry,
    base_id: &str,
    content: &str,
) -> Result<(), Failure> {
    if !matches!(old.mode.as_str(), "100644" | "100755")
        || new.mode != old.mode
        || old.git_object_type != "blob"
        || new.git_object_type != "blob"
        || !old.object_id.eq_ignore_ascii_case(base_id)
        || !new
            .object_id
            .eq_ignore_ascii_case(&git_hash("blob", content.as_bytes()))
    {
        return Err(Failure::new(5, "Azure prepared file tree entry mismatch"));
    }
    Ok(())
}

type TreePaths<'a> = Vec<(String, &'a str, String)>;
type PendingTree<'a> = (String, String, TreePaths<'a>);

fn compare_directory<'a>(
    before: &std::collections::BTreeMap<String, TreeEntry>,
    after: &std::collections::BTreeMap<String, TreeEntry>,
    paths: TreePaths<'a>,
    pending: &mut Vec<PendingTree<'a>>,
) -> Result<(), Failure> {
    if before.keys().ne(after.keys()) {
        return Err(Failure::new(5, "unexpected Azure tree entries"));
    }
    let mut groups: std::collections::BTreeMap<&str, TreePaths<'a>> =
        std::collections::BTreeMap::new();
    for (path, content, base_id) in &paths {
        let (name, rest) = path.split_once('/').unwrap_or((path, ""));
        groups
            .entry(name)
            .or_default()
            .push((rest.to_owned(), *content, base_id.clone()));
    }
    for (name, old) in before {
        let new = &after[name];
        if let Some(paths) = groups.remove(name.as_str()) {
            if paths.len() == 1 && paths[0].0.is_empty() {
                check_blob(old, new, &paths[0].2, paths[0].1)?;
            } else {
                check_subtree(old, new, &paths)?;
                pending.push((old.object_id.clone(), new.object_id.clone(), paths));
            }
        } else if old != new {
            return Err(Failure::new(5, "unexpected Azure tree change"));
        }
    }
    if !groups.is_empty() {
        return Err(Failure::new(5, "missing Azure prepared tree entry"));
    }
    Ok(())
}

fn check_subtree(old: &TreeEntry, new: &TreeEntry, paths: &TreePaths<'_>) -> Result<(), Failure> {
    if paths.iter().any(|(p, _, _)| p.is_empty())
        || old.mode != "40000"
        || new.mode != "40000"
        || old.git_object_type != "tree"
        || new.git_object_type != "tree"
    {
        return Err(Failure::new(5, "invalid Azure prepared tree path"));
    }
    Ok(())
}

fn commit_edits(response: &serde_json::Value) -> Result<&[serde_json::Value], Failure> {
    let rows = response["changes"]
        .as_array()
        .filter(|r| r.len() <= 1000)
        .ok_or_else(|| Failure::new(5, "invalid or oversized Azure commit changes"))?;
    let counts = response["changeCounts"]
        .as_object()
        .ok_or_else(|| Failure::new(5, "missing Azure change counts"))?;
    if counts.len() != 1 || counts.get("Edit").and_then(|v| v.as_u64()) != Some(rows.len() as u64) {
        return Err(Failure::new(
            5,
            "incomplete or unexpected Azure commit changes",
        ));
    }
    Ok(rows)
}

impl Pull {
    fn is_current(&self, id: u64, source: &str, base: &str) -> bool {
        self.pull_request_id == id
            && self.source_ref_name == source
            && self.target_ref_name == base
            && self.status == "active"
            && self.fork_source.is_none()
    }
}

mod iteration;
mod ref_result;
use iteration::{latest_iteration, observations};

fn edited_path(row: &serde_json::Value) -> Result<&str, Failure> {
    let path = row
        .pointer("/item/path")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Failure::new(5, "invalid Azure change path"))?;
    if row["changeType"] != "edit" || row.get("originalPath").is_some_and(|v| !v.is_null()) {
        return Err(Failure::new(5, "unexpected Azure change type"));
    }
    Ok(path)
}

fn verify_changed_paths(
    rows: &[serde_json::Value],
    names: std::collections::BTreeSet<String>,
) -> Result<(), Failure> {
    let mut leaves = std::collections::BTreeSet::new();
    let mut trees = std::collections::BTreeSet::new();
    for row in rows {
        let path = edited_path(row)?;
        match row.pointer("/item/gitObjectType").and_then(|v| v.as_str()) {
            Some("blob") if names.contains(path) && leaves.insert(path.to_owned()) => (),
            Some("tree")
                if names.iter().any(|name| {
                    name.strip_prefix(path)
                        .is_some_and(|suffix| suffix.starts_with('/'))
                }) && trees.insert(path.to_owned()) => {}
            _ => return Err(Failure::new(5, "unexpected Azure commit change")),
        }
    }
    if leaves != names {
        return Err(Failure::new(
            5,
            "Azure commit changes differ from prepared patch",
        ));
    }
    Ok(())
}

fn valid_slots(ledger: &Ledger) -> bool {
    ledger.slots.len() <= 100
        && ledger
            .held
            .as_ref()
            .is_none_or(|token| token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        && ledger.slots.iter().all(|(source, id)| {
            source.starts_with("refs/heads/upkeep/")
                && source.len() == 50
                && source[18..].bytes().all(|b| b.is_ascii_hexdigit())
                && id.is_none_or(|id| id > 0)
        })
}

fn read_ledger(
    item: &serde_json::Value,
    commit: &serde_json::Value,
) -> Result<(Ledger, bool), Failure> {
    let contents = item["content"]
        .as_str()
        .filter(|s| s.len() <= 16 * 1024)
        .ok_or_else(|| Failure::new(5, "invalid coordination ledger file"))?;
    let ledger: Ledger = serde_json::from_str(contents)
        .map_err(|_| Failure::new(5, "invalid coordination ledger file"))?;
    let valid_marker = item["path"] == "/.upkeep-coordination"
        && item["gitObjectType"] == "blob"
        && ledger_file(&ledger).is_ok_and(|canonical| canonical == contents)
        && commit["comment"]
            .as_str()
            .map(|s| s.strip_suffix('\n').unwrap_or(s))
            == Some(ledger_marker(contents).as_str())
        && valid_slots(&ledger);
    Ok((ledger, valid_marker))
}

fn verify_ledger_push(
    push: &serde_json::Value,
    commit: &serde_json::Value,
    (name, head): (&str, &str),
    bot: &str,
    valid_marker: bool,
) -> Result<(), Failure> {
    let refs = push["refUpdates"].as_array();
    if !push
        .pointer("/pushedBy/id")
        .and_then(|v| v.as_str())
        .is_some_and(|id| id.eq_ignore_ascii_case(bot))
        || !refs.is_some_and(|r| {
            r.len() == 1
                && r[0]["name"] == name
                && r[0]["newObjectId"] == head
                && r[0]["oldObjectId"] == commit["parents"][0]
        })
        || commit["commitId"] != head
        || commit["commentTruncated"] == true
        || !commit["parents"].as_array().is_some_and(|p| {
            p.len() == 1
                && p[0]
                    .as_str()
                    .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        || !valid_marker
    {
        return Err(Failure::new(
            5,
            "invalid coordination ownership or marker; operator action required",
        ));
    }
    Ok(())
}

fn coordination_response(
    response: &serde_json::Value,
    name: &str,
    old: &str,
) -> Result<String, Failure> {
    let commits = response["commits"]
        .as_array()
        .filter(|v| v.len() == 1)
        .ok_or_else(|| {
            Failure::new(
                5,
                "coordination push response ambiguous; operator recovery required",
            )
        })?;
    let new = commit_id(commits[0].get("commitId"))?.to_owned();
    let updates = response["refUpdates"]
        .as_array()
        .filter(|v| v.len() == 1)
        .ok_or_else(|| {
            Failure::new(
                5,
                "coordination push response ambiguous; operator recovery required",
            )
        })?;
    if updates[0]["name"] != name
        || updates[0]["oldObjectId"] != old
        || updates[0]["newObjectId"] != new
    {
        return Err(Failure::new(
            5,
            "coordination push response differs; operator recovery required",
        ));
    }
    Ok(new)
}

fn check_slot(
    pr: &serde_json::Value,
    id: u64,
    name: &str,
    guard: &Guard<'_>,
) -> Result<(), Failure> {
    if pr["pullRequestId"] != id
        || pr["sourceRefName"] != name
        || pr["targetRefName"] != guard.base
        || !pr
            .pointer("/createdBy/id")
            .and_then(|v| v.as_str())
            .is_some_and(|id| id.eq_ignore_ascii_case(guard.bot))
        || pr.get("forkSource").is_some_and(|v| !v.is_null())
    {
        return Err(Failure::new(5, "invalid ledger PR identity"));
    }
    Ok(())
}

fn monitored_source<'a>(
    pr: &'a serde_json::Value,
    guard: &Guard<'_>,
) -> Result<Option<&'a str>, Failure> {
    let name = pr["sourceRefName"]
        .as_str()
        .ok_or_else(|| Failure::new(5, "invalid Azure active PR"))?;
    let creator = pr
        .pointer("/createdBy/id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| Failure::new(5, "invalid Azure active PR owner"))?;
    if pr["status"] != "active"
        || pr["targetRefName"] != guard.base
        || !creator.eq_ignore_ascii_case(guard.bot)
    {
        return Err(Failure::new(5, "invalid Azure active PR result"));
    }
    if !name.starts_with("refs/heads/upkeep/") {
        return Ok(None);
    }
    Ok(Some(name))
}

fn counted_id(pr: &serde_json::Value, repository_id: &str) -> Result<u64, Failure> {
    let id = pr["pullRequestId"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or_else(|| Failure::new(5, "invalid Azure active PR identity"))?;
    if pr.get("forkSource").is_some_and(|v| !v.is_null())
        || pr.pointer("/repository/id").is_some_and(|value| {
            !value
                .as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(repository_id))
        })
    {
        return Err(Failure::new(5, "ambiguous Azure active PR count"));
    }
    Ok(id)
}

fn historical_id(
    pr: &serde_json::Value,
    source: &str,
    base: &str,
    bot: &str,
    ids: &mut std::collections::HashSet<u64>,
) -> Result<u64, Failure> {
    if pr["sourceRefName"] != source
        || pr["targetRefName"] != base
        || !pr
            .pointer("/createdBy/id")
            .and_then(|v| v.as_str())
            .is_some_and(|id| id.eq_ignore_ascii_case(bot))
    {
        return Err(Failure::new(
            5,
            "existing Azure pull request belongs to another identity or target",
        ));
    }
    if pr.get("forkSource").is_some_and(|fork| !fork.is_null()) {
        return Err(Failure::new(
            5,
            "Azure pull request history includes a fork",
        ));
    }
    let id = pr["pullRequestId"]
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or_else(|| Failure::new(5, "invalid Azure PR identity"))?;
    if !ids.insert(id) {
        return Err(Failure::new(5, "ambiguous Azure PR history"));
    }
    Ok(id)
}

fn active_marker(commit: &serde_json::Value) -> Result<(&str, &str, &str), Failure> {
    let parent = commit_id(commit.pointer("/parents/0"))?;
    let comment = commit["comment"]
        .as_str()
        .filter(|_| commit["commentTruncated"] != true)
        .map(str::trim_end)
        .ok_or_else(|| Failure::new(5, "invalid Azure active source evidence"))?;
    let prefix = format!("Upkeep dependency update\n\nBase: {parent}\nPatch-SHA256: ");
    let digest = comment
        .strip_prefix(&prefix)
        .filter(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        })
        .ok_or_else(|| Failure::new(5, "invalid Azure active source evidence"))?;
    Ok((parent, comment, digest))
}

fn validate_distinct(
    parent: &str,
    comment: &str,
    digest: &str,
    require_distinct_parent: bool,
    (revision, marker): (&str, &str),
) -> Result<(), Failure> {
    if (require_distinct_parent && parent.eq_ignore_ascii_case(revision))
        || comment == marker
        || digest.is_empty()
    {
        return Err(Failure::new(5, "ambiguous Azure PR history"));
    }
    Ok(())
}

impl Remote {
    pub(super) fn new(target: &Target, port: Option<u16>) -> Result<Self, Failure> {
        let (origin, bearer) = match port {
            Some(port) => (format!("http://127.0.0.1:{port}"), None),
            None => (
                "https://dev.azure.com".to_owned(),
                Some(
                    std::env::var("UPKEEP_AZURE_TOKEN")
                        .ok()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 16384
                                && s.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .ok_or_else(|| Failure::new(5, "provide a scoped Azure bearer token"))?,
                ),
            ),
        };
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(REQUEST_TIMEOUT))
                .http_status_as_error(false)
                .build()
                .new_agent(),
            repository: format!(
                "{origin}/{}/{}/_apis/git/repositories/{}",
                target.organization, target.project_id, target.repository_id
            ),
            organization: format!("{origin}/{}", target.organization),
            repository_id: target.repository_id.clone(),
            refreshable_groups: target.refreshable_groups,
            bearer,
        })
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T, Failure> {
        self.get_url(&format!("{}/{}", self.repository, path), "7.1", query)
    }

    fn get_url<T: DeserializeOwned>(
        &self,
        url: &str,
        version: &str,
        query: &[(&str, &str)],
    ) -> Result<T, Failure> {
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        let mut attempt = 0;
        loop {
            let mut req = self
                .agent
                .get(url)
                .query("api-version", version)
                .header("Accept", "application/json");
            for (key, value) in query {
                req = req.query(*key, *value);
            }
            if let Some(token) = &self.bearer {
                req = req.header("Authorization", format!("Bearer {token}"));
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .filter(|time| !time.is_zero())
                .ok_or_else(|| Failure::new(5, "Azure read deadline exceeded"))?;
            let response = req
                .config()
                .timeout_global(Some(remaining))
                .build()
                .call()
                .map_err(|_| Failure::new(5, "Azure request failed"))?;
            let Some(delay) = retry_delay(&response, attempt)
                .filter(|delay| *delay < deadline.saturating_duration_since(Instant::now()))
            else {
                return Self::decode(response);
            };
            drop(response);
            std::thread::sleep(delay);
            attempt += 1;
        }
    }

    fn decode<T: DeserializeOwned>(
        mut response: ureq::http::Response<ureq::Body>,
    ) -> Result<T, Failure> {
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(Failure::new(
                5,
                format!("Azure request returned HTTP {status}"),
            ));
        }
        if response.headers().contains_key("x-ms-continuationtoken") {
            return Err(Failure::new(
                5,
                "Azure result was paginated; ownership is ambiguous",
            ));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_to_vec()
            .map_err(|_| Failure::new(5, "could not read bounded Azure response"))?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::new(5, "invalid Azure response"))
    }

    fn post(&self, path: &str, body: &serde_json::Value) -> Result<serde_json::Value, Failure> {
        let mut req = self
            .agent
            .post(format!("{}/{}", self.repository, path))
            .query("api-version", "7.1")
            .header("Content-Type", "application/json")
            .header("Accept", "application/json");
        if let Some(token) = &self.bearer {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let bytes =
            serde_json::to_vec(body).map_err(|_| Failure::new(5, "invalid Azure request"))?;
        let response = req
            .send(bytes.as_slice())
            .map_err(|_| Failure::new(5, "Azure write outcome unknown; rerun to reconcile"))?;
        Self::decode(response)
    }

    fn verify_files(
        &self,
        report: &super::pr_context::Prepared,
        merged: Option<&str>,
    ) -> Result<(), Failure> {
        self.verify_files_with(report, merged, |_, _| {})
    }

    fn verify_files_with(
        &self,
        report: &super::pr_context::Prepared,
        merged: Option<&str>,
        mut verified: impl FnMut(&std::path::Path, &str),
    ) -> Result<(), Failure> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Item {
            path: String,
            git_object_type: String,
            content: String,
        }
        for (path, digests) in &report.files {
            let name = format!(
                "/{}",
                path.to_str()
                    .ok_or_else(|| Failure::new(5, "invalid delivery path"))?
            );
            let item: Item = self.get(
                "items",
                &[
                    ("path", &name),
                    ("includeContent", "true"),
                    ("versionDescriptor.versionType", "commit"),
                    (
                        "versionDescriptor.version",
                        merged.unwrap_or(&report.base_revision),
                    ),
                ],
            )?;
            if item.path != name
                || item.git_object_type != "blob"
                || super::digest_bytes(item.content.as_bytes())
                    != *if merged.is_some() {
                        &digests.after
                    } else {
                        &digests.before
                    }
            {
                return Err(Failure::new(
                    5,
                    "Azure file differs from verified preparation evidence",
                ));
            }
            verified(path, &item.content);
        }
        Ok(())
    }

    fn reference(&self, name: &str) -> Result<Option<Ref>, Failure> {
        let filter = name
            .strip_prefix("refs/")
            .ok_or_else(|| Failure::new(5, "invalid ref"))?;
        let page: Page<Ref> = self.get("refs", &[("filter", filter)])?;
        let mut matched = page
            .value
            .into_iter()
            .filter(|reference| reference.name == name);
        let first = matched.next();
        if matched.next().is_some()
            || first.as_ref().is_some_and(|r| {
                r.object_id.len() != 40 || !r.object_id.bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            return Err(Failure::new(5, "invalid Azure ref result"));
        }
        Ok(first)
    }

    fn head(&self, name: &str) -> Result<Option<String>, Failure> {
        Ok(self.reference(name)?.map(|r| r.object_id))
    }

    fn reserve(&self, source: &str, base: &str, bot: &str) -> Result<String, Failure> {
        if self.reference(source)?.is_none() {
            let request = serde_json::json!([{
                "name": source,
                "oldObjectId": "0000000000000000000000000000000000000000",
                "newObjectId": base,
            }]);
            match self.post("refs", &request) {
                Ok(reply) => ref_result::verify(&reply, source, &"0".repeat(40), base)?,
                Err(error) if self.reference(source)?.is_none() => return Err(error),
                Err(_) => {}
            }
        }
        let reference = self
            .reference(source)?
            .filter(|r| {
                r.creator
                    .as_ref()
                    .is_some_and(|c| c.id.eq_ignore_ascii_case(bot))
            })
            .ok_or_else(|| Failure::new(5, "source branch reservation is foreign or missing"))?;
        Ok(reference.object_id)
    }

    pub(super) fn observe(
        &self,
        base: &str,
        source: &str,
        expected: &str,
    ) -> Result<Observation, Failure> {
        let base_head = self
            .head(base)?
            .ok_or_else(|| Failure::new(5, "Azure target branch does not exist"))?;
        if !base_head.eq_ignore_ascii_case(expected) {
            return Err(Failure::new(
                5,
                "Azure base advanced; regenerate the plan and patch",
            ));
        }
        let source_head = self.head(source)?;
        let page: Page<Pull> = self.get(
            "pullrequests",
            &[
                ("searchCriteria.sourceRefName", source),
                ("searchCriteria.targetRefName", base),
                ("searchCriteria.status", "active"),
            ],
        )?;
        let active_pull_request = active_id(&page.value, source, base, source_head.is_some())?;
        Ok(Observation {
            base_head,
            source_head,
            active_pull_request,
            iteration_statuses: None,
        })
    }

    pub(super) fn inspect(
        &self,
        base: &str,
        source: &str,
        expected: &str,
    ) -> Result<Observation, Failure> {
        let mut observation = self.observe(base, source, expected)?;
        observation.iteration_statuses = match (
            observation.active_pull_request,
            observation.source_head.as_deref(),
        ) {
            (Some(id), Some(head)) => self.iteration_statuses(id, source, base, head)?,
            _ => None,
        };
        Ok(observation)
    }

    // The list can truncate descriptions. Only the detail response can bind
    // the active draft to the exact text rendered from the retained evidence.
    fn check_active_detail(
        &self,
        identity: &PullIdentity<'_>,
        head: &str,
        draft: &serde_json::Value,
    ) -> Result<(), Failure> {
        let detail: serde_json::Value = self.get(&format!("pullrequests/{}", identity.id), &[])?;
        if !identity.matches_detail(&detail, head, draft) {
            return Err(Failure::new(
                5,
                "Azure draft title, description or ownership differs from verified review context; review the existing PR",
            ));
        }
        Ok(())
    }

    fn check_active_pr(
        &self,
        identity: &PullIdentity<'_>,
        head: &str,
        draft: &serde_json::Value,
    ) -> Result<(), Failure> {
        let page: Page<serde_json::Value> = self.get(
            "pullrequests",
            &[
                ("searchCriteria.sourceRefName", identity.source),
                ("searchCriteria.status", "active"),
                ("$top", "101"),
            ],
        )?;
        let [pr] = &page.value[..] else {
            return Err(Failure::new(5, "ambiguous Azure active PR"));
        };
        if !identity.matches_draft(pr, head) {
            return Err(Failure::new(5, "Azure active PR identity changed"));
        }
        self.check_active_detail(identity, head, draft)
    }

    fn check_post_cas_refs(
        &self,
        identity: &PullIdentity<'_>,
        readback: &PostCasReadback<'_>,
    ) -> Result<(), Failure> {
        if self.head(identity.source)?.as_deref() != Some(readback.head)
            || self.head(readback.staging)?.as_deref() != Some(readback.head)
            || self.head(identity.base)?.as_deref() != Some(readback.target_head)
        {
            return Err(Failure::new(
                5,
                "Azure refs changed after refresh promotion",
            ));
        }
        Ok(())
    }

    fn post_cas_merge_queued(pr: &serde_json::Value) -> Result<bool, Failure> {
        // A newly promoted source can still be queued for Azure merge evaluation.
        // Never confirm the promotion until both reads report successful evaluation.
        match pr["mergeStatus"].as_str() {
            Some("succeeded") => Ok(false),
            Some("queued") => Ok(true),
            _ => Err(Failure::new(5, "Azure merge evaluation was not successful")),
        }
    }

    fn check_post_cas_pr(
        &self,
        identity: &PullIdentity<'_>,
        readback: &PostCasReadback<'_>,
        pr: &serde_json::Value,
    ) -> Result<bool, Failure> {
        if !identity.matches(pr)
            || pr["isDraft"] != true
            || pr.get("title") != Some(readback.title)
            || pr
                .pointer("/lastMergeTargetCommit/commitId")
                .and_then(|value| value.as_str())
                != Some(readback.target_head)
        {
            return Err(Failure::new(5, "Azure active PR identity changed"));
        }
        let queued = Self::post_cas_merge_queued(pr)?;
        match pr
            .pointer("/lastMergeSourceCommit/commitId")
            .and_then(|value| value.as_str())
        {
            Some(observed) if observed == readback.head => Ok(queued),
            Some(observed) if observed == readback.previous_head => Ok(true),
            _ => Err(Failure::new(
                5,
                "Azure active PR source head changed during refresh readback",
            )),
        }
    }

    fn check_active_pr_after_cas(
        &self,
        identity: &PullIdentity<'_>,
        readback: &PostCasReadback<'_>,
    ) -> Result<(), Failure> {
        for attempt in 0..POST_CAS_READBACK_ATTEMPTS {
            self.check_post_cas_refs(identity, readback)?;
            let page: Page<serde_json::Value> = self.get(
                "pullrequests",
                &[
                    ("searchCriteria.sourceRefName", identity.source),
                    ("searchCriteria.status", "active"),
                    ("$top", "101"),
                ],
            )?;
            let [listed] = &page.value[..] else {
                return Err(Failure::new(5, "ambiguous Azure active PR"));
            };
            let mut stale_readback = self.check_post_cas_pr(identity, readback, listed)?;
            let detail: serde_json::Value =
                self.get(&format!("pullrequests/{}", identity.id), &[])?;
            // Azure truncates descriptions in list results. Verify the complete
            // metadata on the detail response on every attempt, including retries.
            if detail.get("description") != Some(readback.description) {
                return Err(Failure::new(5, "Azure active PR description changed"));
            }
            stale_readback |= self.check_post_cas_pr(identity, readback, &detail)?;
            self.check_post_cas_refs(identity, readback)?;
            if !stale_readback {
                return Ok(());
            }
            if attempt + 1 < POST_CAS_READBACK_ATTEMPTS {
                std::thread::sleep(POST_CAS_READBACK_DELAY);
            }
        }
        Err(Failure::new(
            5,
            "Azure active PR source head readback remained stale after refresh promotion",
        ))
    }

    pub(super) fn verify_active_after_cas(
        &self,
        identity: &PullIdentity<'_>,
        report: &super::pr_context::Prepared,
        changes: &std::collections::BTreeMap<std::path::PathBuf, String>,
        readback: &PostCasReadback<'_>,
    ) -> Result<serde_json::Value, Failure> {
        let PullIdentity {
            id,
            bot,
            base,
            source,
        } = *identity;
        let target_head = self
            .head(base)?
            .ok_or_else(|| Failure::new(5, "missing Azure target"))?;
        if target_head != report.base_revision || target_head != readback.target_head {
            return Err(Failure::new(
                5,
                "Azure base advanced after refresh promotion",
            ));
        }
        if self.head(source)?.as_deref() != Some(readback.head) {
            return Err(Failure::new(
                5,
                "Azure source changed after refresh promotion",
            ));
        }
        self.check_active_pr_after_cas(identity, readback)?;
        let marker = self.marker(report)?;
        let (base_tree, source_tree, depth) =
            self.verify_active_commit(identity, (readback.head, &marker), report, changes)?;
        self.check_active_pr_after_cas(identity, readback)?;
        self.ensure_heads(source, readback.head, base, &target_head)?;
        Ok(
            serde_json::json!({"mode":"verify_active", "result":"verified", "pull_request_id":id,
            "base":report.base_revision, "target_ref":base, "repository_id":self.repository_id,
            "bot_id":bot,
            "target_head":target_head, "source_ref":source,
            "source_head":readback.head, "source_depth":depth, "base_tree":base_tree, "source_tree":source_tree, "patch_sha256":report.patch_sha256}),
        )
    }

    pub(super) fn verify_active(
        &self,
        draft: &serde_json::Value,
        identity: &PullIdentity<'_>,
        report: &super::pr_context::Prepared,
        changes: &std::collections::BTreeMap<std::path::PathBuf, String>,
    ) -> Result<serde_json::Value, Failure> {
        let PullIdentity {
            id,
            bot,
            base,
            source,
        } = *identity;
        let target_head = self
            .head(base)?
            .ok_or_else(|| Failure::new(5, "missing Azure target"))?;
        let head = self
            .head(source)?
            .ok_or_else(|| Failure::new(5, "missing Azure active source"))?;
        self.check_active_pr(identity, &head, draft)?;
        let marker = self.marker(report)?;
        let (base_tree, source_tree, depth) =
            self.verify_active_commit(identity, (&head, &marker), report, changes)?;
        self.check_active_pr(identity, &head, draft)?;
        self.ensure_heads(source, &head, base, &target_head)?;
        Ok(
            serde_json::json!({"mode":"verify_active", "result":"verified", "pull_request_id":id,
            "base":report.base_revision, "target_ref":base, "repository_id":self.repository_id,
            "bot_id":bot,
            "target_head":target_head, "source_ref":source,
            "source_head":head, "source_depth":depth, "base_tree":base_tree, "source_tree":source_tree, "patch_sha256":report.patch_sha256}),
        )
    }

    fn ensure_heads(
        &self,
        source: &str,
        head: &str,
        base: &str,
        target_head: &str,
    ) -> Result<(), Failure> {
        if self.head(source)?.as_deref() != Some(head)
            || self.head(base)?.as_deref() != Some(target_head)
        {
            return Err(Failure::new(
                5,
                "Azure refs changed during active verification",
            ));
        }
        Ok(())
    }

    fn verify_active_commit(
        &self,
        identity: &PullIdentity<'_>,
        (head, marker): (&str, &str),
        report: &super::pr_context::Prepared,
        changes: &std::collections::BTreeMap<std::path::PathBuf, String>,
    ) -> Result<(String, String, usize), Failure> {
        let PullIdentity { source, bot, .. } = *identity;
        let depth = self.verify_tip(source, (head, marker), bot, &report.base_revision)?;
        let commit: serde_json::Value = self.get(&format!("commits/{head}"), &[])?;
        if commit["commentTruncated"] == true {
            return Err(Failure::new(5, "truncated Azure commit marker"));
        }
        let (before, after) = self.verify_active_files(report, head, &commit, changes)?;
        Ok((before, after, depth))
    }

    fn verify_active_files(
        &self,
        report: &super::pr_context::Prepared,
        head: &str,
        commit: &serde_json::Value,
        changes: &std::collections::BTreeMap<std::path::PathBuf, String>,
    ) -> Result<(String, String), Failure> {
        let mut base_ids = std::collections::BTreeMap::new();
        self.verify_files_with(report, None, |path, content| {
            base_ids.insert(path.to_path_buf(), git_hash("blob", content.as_bytes()));
        })?;
        self.verify_files(report, Some(head))?;
        // Appended commits can also revert removed group members. Check the
        // parent-relative delta during staging and the entire target tree here.
        if !self.refreshable_groups
            || commit["parents"] == serde_json::json!([report.base_revision])
        {
            self.verify_commit_changes(head, changes)?;
        }
        self.verify_tree_delta((&report.base_revision, head), commit, changes, &base_ids)
    }

    fn tree(
        &self,
        id: &str,
        budget: &mut usize,
    ) -> Result<std::collections::BTreeMap<String, TreeEntry>, Failure> {
        oid_bytes(id)?;
        let response: serde_json::Value = self.get(&format!("trees/{id}"), &[])?;
        if response["objectId"]
            .as_str()
            .is_none_or(|v| !v.eq_ignore_ascii_case(id))
        {
            return Err(Failure::new(5, "Azure tree identity mismatch"));
        }
        let entries: Vec<TreeEntry> = serde_json::from_value(response["treeEntries"].clone())
            .map_err(|_| Failure::new(5, "invalid Azure tree entries"))?;
        *budget = budget
            .checked_sub(entries.len())
            .ok_or_else(|| Failure::new(5, "Azure tree entry limit exceeded"))?;
        let mut names = std::collections::BTreeMap::new();
        for entry in entries {
            entry.validate()?;
            let name = &entry.relative_path;
            if names.insert(name.clone(), entry.clone()).is_some() {
                return Err(Failure::new(5, "duplicate Azure tree entry"));
            }
        }
        let mut sorted: Vec<_> = names.values().collect();
        sorted.sort_by_cached_key(|entry| {
            let mut key = entry.relative_path.as_bytes().to_vec();
            if entry.git_object_type == "tree" {
                key.push(b'/');
            }
            key
        });
        let mut tree_bytes = Vec::new();
        for entry in sorted {
            tree_bytes.extend_from_slice(entry.mode.as_bytes());
            tree_bytes.push(b' ');
            tree_bytes.extend_from_slice(entry.relative_path.as_bytes());
            tree_bytes.push(0);
            tree_bytes.extend(oid_bytes(&entry.object_id)?);
        }
        if !git_hash("tree", &tree_bytes).eq_ignore_ascii_case(id) {
            return Err(Failure::new(5, "Azure tree content hash mismatch"));
        }
        Ok(names)
    }

    fn verify_tree_delta(
        &self,
        (base, head): (&str, &str),
        commit: &serde_json::Value,
        changes: &std::collections::BTreeMap<std::path::PathBuf, String>,
        base_ids: &std::collections::BTreeMap<std::path::PathBuf, String>,
    ) -> Result<(String, String), Failure> {
        let base_commit: serde_json::Value = self.get(&format!("commits/{base}"), &[])?;
        let base_tree = root_tree(&base_commit, base)?;
        let source_tree = root_tree(commit, head)?;
        let mut pending = vec![(
            base_tree.clone(),
            source_tree.clone(),
            changes
                .iter()
                .map(|(path, content)| {
                    let name = path
                        .to_str()
                        .ok_or_else(|| Failure::new(5, "invalid prepared path"))?;
                    let id = base_ids
                        .get(path)
                        .ok_or_else(|| Failure::new(5, "missing prepared base file evidence"))?;
                    Ok((name.to_owned(), content.as_str(), id.clone()))
                })
                .collect::<Result<Vec<_>, _>>()?,
        )];
        let mut entries_left = 100_000usize;
        let mut directories = 0usize;
        while let Some((before_id, after_id, paths)) = pending.pop() {
            directories += 1;
            if directories > 256 {
                return Err(Failure::new(5, "Azure tree directory limit exceeded"));
            }
            let before = self.tree(&before_id, &mut entries_left)?;
            let after = self.tree(&after_id, &mut entries_left)?;
            compare_directory(&before, &after, paths, &mut pending)?;
        }
        Ok((base_tree, source_tree))
    }

    fn verify_commit_changes(
        &self,
        head: &str,
        expected: &std::collections::BTreeMap<std::path::PathBuf, String>,
    ) -> Result<(), Failure> {
        let response: serde_json::Value = self.get(
            &format!("commits/{head}/changes"),
            &[("top", "1001"), ("skip", "0")],
        )?;
        let rows = commit_edits(&response)?;
        let names: std::collections::BTreeSet<String> = expected
            .keys()
            .map(|p| format!("/{}", p.display()))
            .collect();
        verify_changed_paths(rows, names)?;
        Ok(())
    }

    fn is_current_pull(
        &self,
        id: u64,
        source: &str,
        base: &str,
        head: &str,
    ) -> Result<bool, Failure> {
        let detail: Pull = self.get(&format!("pullrequests/{id}"), &[])?;
        Ok(detail.is_current(id, source, base) && self.head(source)?.as_deref() == Some(head))
    }

    fn latest_iteration(&self, path: &str, head: &str) -> Result<Option<u64>, Failure> {
        let page: Page<Iteration> = self.get(&format!("{path}/iterations"), &[])?;
        latest_iteration(&page.value, head)
    }

    fn iteration_statuses(
        &self,
        id: u64,
        source: &str,
        base: &str,
        head: &str,
    ) -> Result<Option<IterationStatuses>, Failure> {
        let path = format!("pullrequests/{id}");
        if !self.is_current_pull(id, source, base, head)? {
            return Ok(None);
        }
        let Some(latest) = self.latest_iteration(&path, head)? else {
            return Ok(None);
        };
        let statuses: Page<Status> =
            self.get(&format!("{path}/iterations/{}/statuses", latest), &[])?;
        let observations = observations(statuses.value, latest)?;
        if self.latest_iteration(&path, head)? != Some(latest) {
            return Ok(None);
        }
        if !self.is_current_pull(id, source, base, head)? {
            return Ok(None);
        }
        Ok(Some(IterationStatuses {
            iteration: latest,
            source_commit: head.to_owned(),
            statuses: observations,
        }))
    }
}

pub(super) struct PullIdentity<'a> {
    pub(super) id: u64,
    pub(super) source: &'a str,
    pub(super) base: &'a str,
    pub(super) bot: &'a str,
}

impl PullIdentity<'_> {
    fn matches_detail(
        &self,
        pr: &serde_json::Value,
        head: &str,
        draft: &serde_json::Value,
    ) -> bool {
        self.matches_draft(pr, head)
            && ["title", "description"]
                .into_iter()
                .all(|field| draft[field].as_str().is_some_and(|text| pr[field] == text))
    }

    fn matches_draft(&self, pr: &serde_json::Value, head: &str) -> bool {
        self.matches(pr) && pr["isDraft"] == true && pr["lastMergeSourceCommit"]["commitId"] == head
    }

    fn matches(&self, pr: &serde_json::Value) -> bool {
        pr["pullRequestId"].as_u64() == Some(self.id)
            && pr["sourceRefName"] == self.source
            && pr["targetRefName"] == self.base
            && pr["status"] == "active"
            && pr.get("forkSource").is_none_or(|v| v.is_null())
            && pr
                .pointer("/createdBy/id")
                .and_then(|v| v.as_str())
                .is_some_and(|owner| owner.eq_ignore_ascii_case(self.bot))
    }
}

enum PriorPull {
    Active(u64),
    Completed {
        id: u64,
        head: String,
        merge: String,
    },
}

fn commit_id(value: Option<&serde_json::Value>) -> Result<&str, Failure> {
    value
        .and_then(|v| v.as_str())
        .filter(|id| {
            id.len() == 40
                && id.bytes().all(|c| c.is_ascii_hexdigit())
                && id.bytes().any(|c| c != b'0')
        })
        .ok_or_else(|| Failure::new(5, "missing Azure merge commit evidence"))
}

impl Remote {
    fn assert_bot(&self, bot: &str) -> Result<(), Failure> {
        let data: serde_json::Value = self.get_url(
            &format!("{}/_apis/connectionData", self.organization),
            "7.1-preview.1",
            &[],
        )?;
        if !data
            .pointer("/authenticatedUser/id")
            .and_then(|v| v.as_str())
            .is_some_and(|id| id.eq_ignore_ascii_case(bot))
        {
            return Err(Failure::new(
                5,
                "authenticated Azure identity differs from configured bot",
            ));
        }
        Ok(())
    }

    fn pull_history(&self, source: &str) -> Result<Page<serde_json::Value>, Failure> {
        let page: Page<serde_json::Value> = self.get(
            "pullrequests",
            &[
                ("searchCriteria.sourceRefName", source),
                ("searchCriteria.status", "all"),
                ("$top", "101"),
            ],
        )?;
        // The PR list also supports offset paging without a continuation header.
        if page.value.len() > 100 {
            return Err(Failure::new(
                5,
                "Azure PR history exceeds the reconciliation limit",
            ));
        }
        Ok(page)
    }

    fn history(
        &self,
        (source, base): (&str, &str),
        bot: &str,
        revision: &str,
        marker: &str,
    ) -> Result<Option<PriorPull>, Failure> {
        let page = self.pull_history(source)?;
        let mut active = None;
        let mut completed = None;
        let mut ids = std::collections::HashSet::new();
        for pr in page.value {
            let id = historical_id(&pr, source, base, bot, &mut ids)?;
            if pr["status"] == "active" {
                record_unique(&mut active, (id, pr))?;
            } else if let Some(candidate) =
                self.closed_candidate(&pr, id, (revision, marker), bot)?
            {
                record_unique(&mut completed, candidate)?;
            }
        }
        if let (Some((_, pr)), Some(_)) = (&active, &completed) {
            self.verify_distinct_active((source, base, bot), (revision, marker), pr, true)?;
        }
        Ok(completed.or_else(|| active.map(|(id, _)| PriorPull::Active(id))))
    }

    fn source_marker<'a>(
        &self,
        commit: &'a serde_json::Value,
    ) -> Result<(&'a str, &'a str, &'a str), Failure> {
        if self.refreshable_groups {
            groups::parse(commit)
        } else {
            active_marker(commit)
        }
    }

    fn verify_distinct_active(
        &self,
        (source, base, bot): (&str, &str, &str),
        (revision, marker): (&str, &str),
        pr: &serde_json::Value,
        require_distinct_parent: bool,
    ) -> Result<(String, String, String), Failure> {
        let id = pr["pullRequestId"]
            .as_u64()
            .ok_or_else(|| Failure::new(5, "invalid Azure PR identity"))?;
        let head = self
            .head(source)?
            .ok_or_else(|| Failure::new(5, "missing Azure active source"))?;
        if commit_id(pr.pointer("/lastMergeSourceCommit/commitId"))? != head {
            return Err(Failure::new(5, "ambiguous Azure active source evidence"));
        }
        let commit: serde_json::Value = self.get(&format!("commits/{head}"), &[])?;
        let (parent, comment, digest) = self.source_marker(&commit)?;
        validate_distinct(
            parent,
            comment,
            digest,
            require_distinct_parent,
            (revision, marker),
        )?;
        self.verify_tip(source, (&head, comment), bot, parent)?;
        self.confirm_active(source, base, id, &head)?;
        Ok((head, parent.to_owned(), digest.to_owned()))
    }

    fn confirm_active(&self, source: &str, base: &str, id: u64, head: &str) -> Result<(), Failure> {
        let page: Page<Pull> = self.get(
            "pullrequests",
            &[
                ("searchCriteria.sourceRefName", source),
                ("searchCriteria.targetRefName", base),
                ("searchCriteria.status", "active"),
            ],
        )?;
        if !matches!(&page.value[..], [current] if current.pull_request_id == id
            && current.source_ref_name == source && current.target_ref_name == base && current.status == "active")
            || self.head(source)?.as_deref() != Some(head)
        {
            return Err(Failure::new(5, "ambiguous Azure active source evidence"));
        }
        Ok(())
    }

    fn closed_candidate(
        &self,
        pr: &serde_json::Value,
        id: u64,
        (revision, marker): (&str, &str),
        bot: &str,
    ) -> Result<Option<PriorPull>, Failure> {
        match pr["status"].as_str() {
            Some("completed") => self.completed_candidate(pr, id, (revision, marker), bot),
            Some("abandoned") => Err(Failure::new(
                5,
                "Azure update PR was abandoned; review before reopening",
            )),
            _ => Err(Failure::new(5, "ambiguous Azure PR history")),
        }
    }

    fn matches_completed(
        &self,
        commit: &serde_json::Value,
        head: &str,
        (revision, marker): (&str, &str),
        bot: &str,
    ) -> Result<bool, Failure> {
        if commit["commitId"] != head
            || !commit["parents"].is_array()
            || !commit["comment"].is_string()
            || commit["commentTruncated"] == true
        {
            return Err(Failure::new(5, "invalid Azure completed source evidence"));
        }
        if commit["comment"].as_str().map(str::trim_end) != Some(marker) {
            return Ok(false);
        }
        if self.refreshable_groups {
            self.completed_group(head, revision, bot)?;
        } else if commit["parents"] != serde_json::json!([revision]) {
            return Ok(false);
        }
        Ok(true)
    }

    fn completed_candidate(
        &self,
        pr: &serde_json::Value,
        id: u64,
        (revision, marker): (&str, &str),
        bot: &str,
    ) -> Result<Option<PriorPull>, Failure> {
        let head = commit_id(pr.pointer("/lastMergeSourceCommit/commitId"))?;
        let commit: serde_json::Value = self.get(&format!("commits/{head}"), &[])?;
        if !self.matches_completed(&commit, head, (revision, marker), bot)? {
            return Ok(None);
        }
        let pushed_by_bot = commit
            .pointer("/push/pushedBy/id")
            .and_then(|v| v.as_str())
            .is_some_and(|id| id.eq_ignore_ascii_case(bot));
        if !pushed_by_bot || pr["mergeStatus"] != "succeeded" {
            return Err(Failure::new(5, "ambiguous Azure completed PR evidence"));
        }
        let merge = commit_id(pr.pointer("/lastMergeCommit/commitId"))?;
        Ok(Some(PriorPull::Completed {
            id,
            head: head.into(),
            merge: merge.into(),
        }))
    }

    fn verify_push(
        &self,
        source: &str,
        head: &str,
        bot: &str,
        previous: Option<&str>,
    ) -> Result<(), Failure> {
        let pushes: Page<serde_json::Value> = self.get(
            "pushes",
            &[
                ("searchCriteria.refName", source),
                ("searchCriteria.includeRefUpdates", "true"),
                ("$top", "1"),
            ],
        )?;
        let [push] = &pushes.value[..] else {
            return Err(Failure::new(5, "missing Azure source ownership evidence"));
        };
        let by_bot = push
            .pointer("/pushedBy/id")
            .and_then(|v| v.as_str())
            .is_some_and(|id| id.eq_ignore_ascii_case(bot));
        let exact_ref = push["refUpdates"].as_array().is_some_and(|refs| {
            refs.iter().any(|r| {
                r["name"] == source
                    && r["newObjectId"] == head
                    && previous.is_none_or(|old| r["oldObjectId"] == old)
            })
        });
        if !by_bot || !exact_ref {
            return Err(Failure::new(
                5,
                "source branch contains changes outside the verified update; review before refreshing",
            ));
        }
        Ok(())
    }

    fn verify_tip(
        &self,
        source: &str,
        (head, marker): (&str, &str),
        bot: &str,
        base: &str,
    ) -> Result<usize, Failure> {
        if self.refreshable_groups {
            return self.group_history(source, (head, marker), bot, base);
        }
        self.verify_push(source, head, bot, None)?;
        let commit: serde_json::Value = self.get(&format!("commits/{head}"), &[])?;
        if commit["commitId"] != head
            || commit["parents"] != serde_json::json!([base])
            || commit["comment"].as_str().map(str::trim_end) != Some(marker)
        {
            return Err(Failure::new(
                5,
                "source branch contains changes outside the verified update; review before refreshing",
            ));
        }
        Ok(1)
    }

    fn verify_completed_review(
        &self,
        identity: &PullIdentity<'_>,
        draft: &serde_json::Value,
    ) -> Result<(), Failure> {
        let PullIdentity {
            id,
            source,
            base,
            bot,
        } = *identity;
        let full: serde_json::Value = self.get(&format!("pullrequests/{id}"), &[])?;
        if self.refreshable_groups && full["title"] != draft["title"] {
            return Err(Failure::new(5, "completed Azure group title differs"));
        }
        if full["pullRequestId"].as_u64() != Some(id)
            || full["sourceRefName"] != source
            || full["targetRefName"] != base
            || full["status"] != "completed"
            || !full
                .pointer("/createdBy/id")
                .and_then(|v| v.as_str())
                .is_some_and(|owner| owner.eq_ignore_ascii_case(bot))
            || full["description"].as_str() != draft["description"].as_str()
            || draft["description"].as_str().is_none()
        {
            return Err(Failure::new(
                5,
                "Azure advisory PR description or ownership differs from verified review context; review the existing PR",
            ));
        }
        Ok(())
    }

    // This primitive intentionally leaves the ref locked after any uncertain write or
    // publication error. Only an operator may recover it after checking all writers.
    fn coordination_tip(&self, name: &str, bot: &str) -> Result<(String, Ledger), Failure> {
        let reference = self
            .reference(name)?
            .filter(|r| {
                r.creator
                    .as_ref()
                    .is_some_and(|creator| creator.id.eq_ignore_ascii_case(bot))
            })
            .ok_or_else(|| {
                Failure::new(
                    5,
                    "coordination ref missing or foreign; operator action required",
                )
            })?;
        let head = reference.object_id;
        let pushes: Page<serde_json::Value> = self.get(
            "pushes",
            &[
                ("searchCriteria.refName", name),
                ("searchCriteria.includeRefUpdates", "true"),
                ("$top", "1"),
            ],
        )?;
        let [push] = &pushes.value[..] else {
            return Err(Failure::new(5, "missing coordination ownership evidence"));
        };

        let commit: serde_json::Value = self.get(&format!("commits/{head}"), &[])?;
        let item: serde_json::Value = self.get(
            "items",
            &[
                ("path", "/.upkeep-coordination"),
                ("includeContent", "true"),
                ("versionDescriptor.versionType", "commit"),
                ("versionDescriptor.version", &head),
            ],
        )?;
        let (ledger, valid_marker) = read_ledger(&item, &commit)?;
        verify_ledger_push(push, &commit, (name, &head), bot, valid_marker)?;
        Ok((head, ledger))
    }

    fn coordination_push(
        &self,
        name: &str,
        old: &str,
        ledger: &Ledger,
        bot: &str,
    ) -> Result<String, Failure> {
        let contents = ledger_file(ledger)?;
        let marker = ledger_marker(&contents);
        let request = serde_json::json!({"refUpdates":[{"name":name,"oldObjectId":old}],
            "commits":[{"comment":marker,"changes":[{"changeType":"edit",
            "item":{"path":"/.upkeep-coordination"},
            "newContent":{"content":contents,"contentType":"rawtext"}}]}]});
        let response = self.post("pushes", &request).map_err(|_| {
            Failure::new(
                5,
                "coordination push outcome unknown; operator recovery required",
            )
        })?;
        let new = coordination_response(&response, name, old)?;
        let (observed, observed_marker) = self.coordination_tip(name, bot)?;
        let commit: serde_json::Value = self.get(&format!("commits/{new}"), &[])?;
        if observed != new
            || observed_marker != *ledger
            || commit["parents"] != serde_json::json!([old])
        {
            return Err(Failure::new(
                5,
                "coordination push unconfirmed; operator recovery required",
            ));
        }
        Ok(new)
    }

    fn persist_guard(&self, guard: &mut Guard<'_>) -> Result<(), Failure> {
        guard.head = self.coordination_push(guard.name, &guard.head, &guard.ledger, guard.bot)?;
        Ok(())
    }

    fn retire_slots(&self, guard: &mut Guard<'_>, retired: Vec<String>) -> Result<(), Failure> {
        if !retired.is_empty() {
            for name in retired {
                guard.ledger.slots.remove(&name);
            }
            self.persist_guard(guard)?;
        }
        Ok(())
    }

    fn refresh_slots(
        &self,
        guard: &mut Guard<'_>,
    ) -> Result<std::collections::BTreeMap<u64, String>, Failure> {
        if guard.ledger.slots.values().any(Option::is_none) {
            return Err(Failure::new(
                5,
                "pending Azure publication requires operator recovery",
            ));
        }
        let mut active = std::collections::BTreeMap::new();
        let mut retired = Vec::new();
        for (name, id) in &guard.ledger.slots {
            let id = id.ok_or_else(|| {
                Failure::new(5, "pending Azure publication requires operator recovery")
            })?;
            let pr: serde_json::Value = self.get(&format!("pullrequests/{id}"), &[])?;
            check_slot(&pr, id, name, guard)?;
            match pr["status"].as_str() {
                Some("active" | "abandoned") => {
                    if active.insert(id, name.clone()).is_some() {
                        return Err(Failure::new(5, "duplicate coordination PR identity"));
                    }
                }
                Some("completed") => retired.push(name.clone()),
                _ => return Err(Failure::new(5, "invalid ledger PR status")),
            }
        }
        self.retire_slots(guard, retired)?;
        Ok(active)
    }

    fn merge_active(
        &self,
        guard: &Guard<'_>,
        active: &mut std::collections::BTreeMap<u64, String>,
    ) -> Result<std::collections::BTreeMap<String, u64>, Failure> {
        let page: Page<serde_json::Value> = self.get(
            "pullrequests",
            &[
                ("searchCriteria.targetRefName", guard.base),
                ("searchCriteria.status", "active"),
                ("searchCriteria.creatorId", guard.bot),
                ("searchCriteria.sourceRepositoryId", &self.repository_id),
                ("$top", "101"),
            ],
        )?;
        if page.value.len() > 100 {
            return Err(Failure::new(
                5,
                "Azure active PR count exceeds reconciliation limit",
            ));
        }
        let mut observed_sources = std::collections::BTreeMap::new();
        for pr in page.value {
            let Some(name) = monitored_source(&pr, guard)? else {
                continue;
            };
            let id = counted_id(&pr, &self.repository_id)?;
            if guard
                .ledger
                .slots
                .get(name)
                .is_some_and(|known| *known != Some(id))
                || observed_sources
                    .insert(name.to_owned(), id)
                    .is_some_and(|known| known != id)
            {
                return Err(Failure::new(5, "conflicting Azure source PR identity"));
            }
            if let Some(previous) = active.insert(id, name.to_owned())
                && previous != name
            {
                return Err(Failure::new(5, "duplicate Azure active PR identity"));
            }
        }
        Ok(observed_sources)
    }

    fn admit(&self, guard: &mut Guard<'_>, source: &str, reserve: bool) -> Result<bool, Failure> {
        let Some(limit) = guard.limit else {
            return Ok(true);
        };
        let mut active = self.refresh_slots(guard)?;
        let observed_sources = self.merge_active(guard, &mut active)?;
        if active.len() >= limit as usize {
            return Ok(false);
        }
        if observed_sources.contains_key(source) {
            return Err(Failure::new(
                5,
                "active PR list conflicts with source history",
            ));
        }
        if guard.ledger.slots.len() >= 100 {
            return Err(Failure::new(5, "coordination ledger full"));
        }
        if reserve {
            if guard.ledger.slots.contains_key(source) {
                return Err(Failure::new(
                    5,
                    "coordination source slot already occupied; operator review required",
                ));
            }
            guard.ledger.slots.insert(source.to_owned(), None);
            self.persist_guard(guard)?;
        }
        Ok(true)
    }

    fn acquire<'a>(
        &self,
        coordination: &'a str,
        base: &'a str,
        bot: &'a str,
        limit: Option<u32>,
    ) -> Result<Guard<'a>, Failure> {
        use ring::rand::SecureRandom;
        let (old, mut ledger) = self.coordination_tip(coordination, bot)?;
        if limit.is_some() && !ledger.ready {
            return Err(Failure::new(
                5,
                "initialize a verified coordination ledger before enabling capacity",
            ));
        }
        if ledger.held.is_some() {
            return Err(Failure::new(
                5,
                "coordination ref held; operator recovery may be required",
            ));
        }
        if ledger.slots.values().any(Option::is_none) {
            return Err(Failure::new(
                5,
                "pending Azure publication requires operator recovery",
            ));
        }
        let mut random = [0u8; 16];
        ring::rand::SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| Failure::new(5, "cannot generate coordination token"))?;
        let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
        ledger.held = Some(token.clone());
        let mut guard = Guard {
            name: coordination,
            bot,
            base,
            head: old,
            token,
            ledger,
            limit,
        };
        self.persist_guard(&mut guard)?;
        Ok(guard)
    }

    fn release_if_safe(&self, guard: &mut Guard<'_>) -> Result<(), Failure> {
        if guard.ledger.slots.values().all(Option::is_some)
            && let Ok((head, ledger)) = self.coordination_tip(guard.name, guard.bot)
            && head == guard.head
            && ledger == guard.ledger
            && guard.ledger.held.as_deref() == Some(&guard.token)
        {
            guard.ledger.held = None;
            self.persist_guard(guard)?;
        }
        Ok(())
    }

    fn record_publication(
        &self,
        guard: &mut Guard<'_>,
        source: &str,
        result: &serde_json::Value,
    ) -> Result<(), Failure> {
        if let Some(id) = result.get("pull_request_id").and_then(|id| id.as_u64())
            && result["result"] != "completed"
        {
            if guard
                .ledger
                .slots
                .get(source)
                .is_some_and(|existing| existing.is_some_and(|existing| existing != id))
            {
                return Err(Failure::new(
                    5,
                    "coordination source slot conflicts with PR identity",
                ));
            }
            guard.ledger.slots.insert(source.to_owned(), Some(id));
            self.persist_guard(guard)?;
        }
        Ok(())
    }

    fn release_guard(&self, guard: &mut Guard<'_>) -> Result<(), Failure> {
        if guard.ledger.slots.values().any(Option::is_none) {
            return Err(Failure::new(
                5,
                "pending Azure publication requires operator recovery",
            ));
        }
        let (current, current_marker) = self.coordination_tip(guard.name, guard.bot)?;
        if current != guard.head
            || current_marker != guard.ledger
            || guard.ledger.held.as_deref() != Some(&guard.token)
        {
            return Err(Failure::new(
                5,
                "coordination ownership changed; operator recovery required",
            ));
        }
        guard.ledger.held = None;
        self.persist_guard(guard)?;
        Ok(())
    }

    pub(super) fn publish_coordinated(
        &self,
        bot: &str,
        limit: Option<u32>,
        delivery: &super::Delivery,
    ) -> Result<serde_json::Value, Failure> {
        let base = delivery.base.as_str();
        let source = delivery.source.as_str();
        self.assert_bot(bot)?;
        let coordination = format!(
            "refs/heads/upkeep/coordination/{}",
            &super::digest_bytes(base.as_bytes())[..32]
        );
        let coordination = coordination.as_str();
        let mut guard = self.acquire(coordination, base, bot, limit)?;
        let result = match self.publish_internal(bot, delivery, Some(&mut guard)) {
            Ok(result) => result,
            Err(error) => {
                self.release_if_safe(&mut guard)?;
                return Err(error);
            }
        };
        self.record_publication(&mut guard, source, &result)?;
        self.release_guard(&mut guard)?;
        Ok(result)
    }

    pub(super) fn publish(
        &self,
        bot: &str,
        delivery: &super::Delivery,
    ) -> Result<serde_json::Value, Failure> {
        self.publish_internal(bot, delivery, None)
    }

    // A changed proposal can only be deferred after its prior ownership and
    // both branch heads have been confirmed. This path performs no writes.
    fn changed_candidate(
        &self,
        identity: &PullIdentity<'_>,
        (head, observed_id): (&str, Option<u64>),
        report: &super::pr_context::Prepared,
        marker: &str,
    ) -> Result<Option<serde_json::Value>, Failure> {
        let commit: serde_json::Value = self.get(&format!("commits/{head}"), &[])?;
        if (self.refreshable_groups
            || commit["parents"] == serde_json::json!([report.base_revision]))
            && commit["comment"].as_str().map(str::trim_end) == Some(marker)
        {
            return Ok(None);
        }
        let PullIdentity {
            id,
            source,
            base,
            bot,
        } = *identity;
        let detail: serde_json::Value = self.get(&format!("pullrequests/{id}"), &[])?;
        if !identity.matches(&detail) || observed_id != Some(id) {
            return Err(Failure::new(5, "Azure active PR identity changed"));
        }
        let (prior_head, prior_base, prior_patch) = self.verify_distinct_active(
            (source, base, bot),
            (&report.base_revision, marker),
            &detail,
            false,
        )?;
        if prior_head != head || self.head(base)?.as_deref() != Some(&report.base_revision) {
            return Err(Failure::new(
                5,
                "Azure base or source changed during candidate inspection",
            ));
        }
        Ok(Some(serde_json::json!({
            "mode":"publish", "result":"deferred", "reason":"changed_candidate",
            "pull_request_id":id, "source_ref":source, "source_head":prior_head,
            "previous_base":prior_base, "previous_patch_sha256":prior_patch,
            "base":report.base_revision, "patch_sha256":report.patch_sha256
        })))
    }

    fn push_update(
        &self,
        (source, base): (&str, &str),
        revision: &str,
        marker: &str,
        changes: &std::collections::BTreeMap<std::path::PathBuf, String>,
    ) -> Result<String, Failure> {
        if self.head(base)?.as_deref() != Some(revision) {
            return Err(Failure::new(5, "Azure base changed before push"));
        }
        self.push_edits(source, revision, marker, changes)
    }

    fn push_edits(
        &self,
        source: &str,
        revision: &str,
        marker: &str,
        changes: &super::Changes,
    ) -> Result<String, Failure> {
        let edits: Vec<_> = changes
            .iter()
            .map(|(path, content)| {
                serde_json::json!({
                    "changeType": "edit",
                    "item": {"path": format!("/{}", path.display())},
                    "newContent": {"content": content, "contentType": "rawtext"}
                })
            })
            .collect();
        let request = serde_json::json!({
            "refUpdates": [{"name": source, "oldObjectId": revision}],
            "commits": [{"comment": marker, "changes": edits}]
        });
        let push = self.post("pushes", &request);
        // Even a failed response can follow a successful push. Observe the
        // ref before reporting failure and let the caller verify the tip.
        let head = self.head(source)?.filter(|head| head != revision);
        let Some(head) = head else {
            return Err(push.err().unwrap_or_else(|| {
                Failure::new(5, "Azure push outcome unconfirmed; rerun to reconcile")
            }));
        };
        Ok(head)
    }

    fn publish_internal(
        &self,
        bot: &str,
        delivery: &super::Delivery,
        guard: Option<&mut Guard<'_>>,
    ) -> Result<serde_json::Value, Failure> {
        let super::Delivery {
            base,
            source,
            report,
            draft,
            changes,
            ..
        } = delivery;
        self.assert_bot(bot)?;
        self.verify_files(report, None)?;
        let marker = self.marker(report)?;
        let publication = Publication {
            remote: self,
            base,
            bot,
            source,
            report,
            draft,
            marker,
        };
        publication.run(changes, guard)
    }
}

// One immutable proposal binds every verification and write to the same target.
// Only the optional coordination guard changes while the proposal is reconciled.
struct Publication<'a> {
    remote: &'a Remote,
    base: &'a str,
    bot: &'a str,
    source: &'a str,
    report: &'a super::pr_context::Prepared,
    draft: &'a serde_json::Value,
    marker: String,
}

impl Publication<'_> {
    fn history(&self) -> Result<Option<PriorPull>, Failure> {
        self.remote.history(
            (self.source, self.base),
            self.bot,
            &self.report.base_revision,
            &self.marker,
        )
    }

    fn completed_receipt(
        &self,
        pr: Option<&PriorPull>,
    ) -> Result<Option<serde_json::Value>, Failure> {
        let Some(PriorPull::Completed { id, head, merge }) = pr else {
            return Ok(None);
        };
        if self.report.security.is_some() || self.report.runtime || self.remote.refreshable_groups {
            self.remote.verify_completed_review(
                &PullIdentity {
                    id: *id,
                    source: self.source,
                    base: self.base,
                    bot: self.bot,
                },
                self.draft,
            )?;
        }
        self.remote.verify_files(self.report, Some(merge))?;
        Ok(Some(serde_json::json!({
            "mode":"publish","result":"completed","pull_request_id":id,
            "base":self.report.base_revision, "source_ref":self.source, "source_head":head,"merge_commit":merge
        })))
    }

    fn run(
        &self,
        changes: &std::collections::BTreeMap<std::path::PathBuf, String>,
        mut guard: Option<&mut Guard<'_>>,
    ) -> Result<serde_json::Value, Failure> {
        let prior = self.history()?;
        if let Some(done) = self.completed_receipt(prior.as_ref())? {
            return Ok(done);
        }
        if prior.is_none()
            && let Some(g) = guard.as_mut()
            && !self.remote.admit(g, self.source, false)?
        {
            return Ok(capacity_deferral());
        }
        let state = self
            .remote
            .observe(self.base, self.source, &self.report.base_revision)?;
        if let Some(deferred) = self.defer_changed(prior.as_ref(), &state)? {
            return Ok(deferred);
        }
        let head = self.ensure_branch(state.source_head, prior.is_some(), changes)?;
        self.reconcile(&head, guard)
    }

    fn defer_changed(
        &self,
        prior: Option<&PriorPull>,
        state: &Observation,
    ) -> Result<Option<serde_json::Value>, Failure> {
        let (Some(PriorPull::Active(id)), Some(head)) = (prior, &state.source_head) else {
            return Ok(None);
        };
        let identity = PullIdentity {
            id: *id,
            source: self.source,
            base: self.base,
            bot: self.bot,
        };
        self.remote.changed_candidate(
            &identity,
            (head, state.active_pull_request),
            self.report,
            &self.marker,
        )
    }

    fn ensure_branch(
        &self,
        source_head: Option<String>,
        exists: bool,
        changes: &std::collections::BTreeMap<std::path::PathBuf, String>,
    ) -> Result<String, Failure> {
        let revision = &self.report.base_revision;
        let initial = match source_head {
            Some(head) if head != *revision => head,
            _ if exists => return Err(Failure::new(5, "active PR lost its source branch")),
            _ => self.remote.reserve(self.source, revision, self.bot)?,
        };
        let head = if initial != *revision {
            initial
        } else {
            self.remote
                .push_update((self.source, self.base), revision, &self.marker, changes)?
        };
        self.remote
            .verify_tip(self.source, (&head, &self.marker), self.bot, revision)?;
        let checked = self.remote.observe(self.base, self.source, revision)?;
        if checked.source_head.as_deref() != Some(&head) {
            return Err(Failure::new(
                5,
                "Azure source changed before PR publication",
            ));
        }
        Ok(head)
    }

    fn reconcile(
        &self,
        head: &str,
        mut guard: Option<&mut Guard<'_>>,
    ) -> Result<serde_json::Value, Failure> {
        let before = self.history()?;
        if let Some(done) = self.completed_receipt(before.as_ref())? {
            return Ok(done);
        }
        if let Some(PriorPull::Active(id)) = before {
            return self.confirm_active(head, id, "unchanged");
        }
        if let Some(g) = guard.as_mut() {
            if !self.remote.admit(g, self.source, true)? {
                return Ok(capacity_deferral());
            }
            self.check_reserved_refs(g, head)?;
        }
        self.create(head, guard)
    }

    fn check_reserved_refs(&self, guard: &mut Guard<'_>, head: &str) -> Result<(), Failure> {
        let current_base = self.remote.head(self.base)?;
        let current_source = self.remote.head(self.source)?;
        if current_base.as_deref() != Some(&self.report.base_revision)
            || current_source.as_deref() != Some(head)
        {
            if guard.ledger.slots.get(self.source) != Some(&None) {
                return Err(Failure::new(5, "coordination pending slot changed"));
            }
            guard.ledger.slots.remove(self.source);
            self.remote.persist_guard(guard)?;
            return Err(Failure::new(
                5,
                "Azure base or source changed before PR creation",
            ));
        }
        Ok(())
    }

    fn create(
        &self,
        head: &str,
        guard: Option<&mut Guard<'_>>,
    ) -> Result<serde_json::Value, Failure> {
        let creation = self.remote.post("pullrequests", self.draft);
        // Keep ambiguous coordinated writes frozen. Without the ledger, observe
        // history after a lost response instead of sending a second request.
        let creation = if guard.is_some() {
            Ok(creation?)
        } else {
            creation
        };
        let after = self.history()?;
        if let Some(done) = self.completed_receipt(after.as_ref())? {
            if let Some(g) = guard {
                self.record_completed(g, &done, creation.as_ref().ok())?;
            }
            return Ok(done);
        }
        let (id, outcome) = creation_outcome(after, creation)?;
        self.confirm_active(head, id, outcome)
    }

    fn record_completed(
        &self,
        guard: &mut Guard<'_>,
        done: &serde_json::Value,
        creation: Option<&serde_json::Value>,
    ) -> Result<(), Failure> {
        let id = done["pull_request_id"]
            .as_u64()
            .ok_or_else(|| Failure::new(5, "invalid completed PR receipt"))?;
        if creation.and_then(|response| response["pullRequestId"].as_u64()) != Some(id)
            || guard.ledger.slots.get(self.source) != Some(&None)
        {
            return Err(Failure::new(
                5,
                "completed PR differs from pending creation",
            ));
        }
        guard.ledger.slots.insert(self.source.to_owned(), Some(id));
        self.remote.persist_guard(guard)
    }

    fn confirm_active(
        &self,
        head: &str,
        id: u64,
        outcome: &str,
    ) -> Result<serde_json::Value, Failure> {
        let confirmed = self
            .remote
            .observe(self.base, self.source, &self.report.base_revision)?;
        if confirmed.active_pull_request != Some(id)
            || confirmed.source_head.as_deref() != Some(head)
        {
            return Err(Failure::new(
                5,
                "Azure PR state changed during reconciliation",
            ));
        }
        self.remote.check_active_detail(
            &PullIdentity {
                id,
                source: self.source,
                base: self.base,
                bot: self.bot,
            },
            head,
            self.draft,
        )?;
        self.remote
            .ensure_heads(self.source, head, self.base, &self.report.base_revision)?;
        Ok(
            serde_json::json!({"mode":"publish","result":outcome,"pull_request_id":id,"base":self.report.base_revision,"source_ref":self.source,"source_head":head}),
        )
    }
}

fn capacity_deferral() -> serde_json::Value {
    serde_json::json!({"mode":"publish","result":"deferred","reason":"max_active_prs"})
}

fn record_unique<T>(slot: &mut Option<T>, value: T) -> Result<(), Failure> {
    if slot.is_some() {
        return Err(Failure::new(5, "ambiguous Azure PR history"));
    }
    *slot = Some(value);
    Ok(())
}

fn creation_outcome(
    after: Option<PriorPull>,
    creation: Result<serde_json::Value, Failure>,
) -> Result<(u64, &'static str), Failure> {
    let Some(PriorPull::Active(id)) = after else {
        return Err(creation.err().unwrap_or_else(|| {
            Failure::new(5, "Azure PR creation unconfirmed; rerun to reconcile")
        }));
    };
    let outcome = match creation {
        Ok(response) if response["pullRequestId"].as_u64() == Some(id) => "created",
        Ok(_) => return Err(Failure::new(5, "Azure PR identity changed during creation")),
        Err(_) => "unchanged",
    };
    Ok((id, outcome))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_creation_requires_an_observed_active_pr() {
        let lost = || Err(Failure::new(5, "lost response"));
        assert!(creation_outcome(None, lost()).is_err());
        assert_eq!(
            creation_outcome(Some(PriorPull::Active(3)), lost()).ok(),
            Some((3, "unchanged"))
        );
        let created = || Ok(serde_json::json!({"pullRequestId":3}));
        assert!(creation_outcome(Some(PriorPull::Active(4)), created()).is_err());
        assert_eq!(
            creation_outcome(Some(PriorPull::Active(3)), created()).ok(),
            Some((3, "created"))
        );
    }

    #[test]
    fn latest_iteration_requires_a_unique_matching_head() {
        let iteration = |id, head: &str| Iteration {
            id,
            source_ref_commit: Some(Commit {
                commit_id: head.to_owned(),
            }),
        };
        let latest = |iterations: &[Iteration]| latest_iteration(iterations, "abc").ok();
        assert_eq!(
            latest(&[iteration(1, "old"), iteration(2, "ABC")]),
            Some(Some(2))
        );
        assert_eq!(
            latest(&[iteration(1, "abc"), iteration(2, "new")]),
            Some(None)
        );
        assert_eq!(
            latest(&[iteration(2, "abc"), iteration(2, "abc")]),
            Some(None)
        );
        assert_eq!(latest(&[iteration(0, "abc")]), Some(None));
    }

    #[test]
    fn ledger_slots_bind_positive_ids_to_bot_refs() {
        let mut ledger = Ledger::default();
        let name = format!("refs/heads/upkeep/{}", "a".repeat(32));
        ledger.slots.insert(name.clone(), None);
        assert!(valid_slots(&ledger));
        ledger.slots.insert(name.clone(), Some(0));
        assert!(!valid_slots(&ledger));
        ledger.slots.insert(name, Some(8));
        assert!(valid_slots(&ledger));
        ledger.slots.insert("refs/heads/main".into(), Some(9));
        assert!(!valid_slots(&ledger));
    }
}
