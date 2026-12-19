//! Durable per-repository review state on a reserved, append-only Git history.
//! A pending intent is committed before the candidate publisher can write.
//! Only the exact same candidate may reconcile an interrupted publication.
use super::{Failure, Remote, Tree, base_tree, git_blob, sha, text};
use crate::review::{Candidate, Review};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const BRANCH: &str = "upkeep/state";
const FILE: &str = "state.json";
const MAX_BYTES: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    prior: Option<Review>,
    pending: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sync: Option<SyncIntent>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct SyncIntent {
    pub base: String,
    pub head: String,
}

impl Entry {
    fn validate_sync(&self) -> Result<(), Failure> {
        if let Some(intent) = &self.sync {
            let prior = self.prior.as_ref().ok_or_else(invalid)?;
            if self.pending.is_some()
                || !sha(&intent.base)
                || !sha(&intent.head)
                || intent.head == prior.head
                || intent.head == intent.base
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u8,
    entries: BTreeMap<String, Entry>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: 1,
            entries: BTreeMap::new(),
        }
    }
}

fn invalid() -> Failure {
    Failure::new(5, "invalid or unverified GitHub publication state")
}

fn fingerprint(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Document {
    fn validate(&self) -> Result<(), Failure> {
        if self.version != 1 || self.entries.len() > MAX_ENTRIES {
            return Err(invalid());
        }
        for (scope, entry) in &self.entries {
            if !fingerprint(scope)
                || entry.pending.as_deref().is_some_and(|p| !fingerprint(p))
                || (entry.prior.is_none() && entry.pending.is_none())
            {
                return Err(invalid());
            }
            entry.validate_sync()?;
            if let Some(review) = &entry.prior {
                review.validate(scope)?;
            }
        }
        Ok(())
    }

    fn from_bytes(raw: &str, blob: &str) -> Result<Self, Failure> {
        if raw.len() > MAX_BYTES || git_blob(raw) != blob {
            return Err(invalid());
        }
        let doc: Self = serde_json::from_str(raw).map_err(|_| invalid())?;
        doc.validate()?;
        Ok(doc)
    }

    fn encode(&self) -> Result<String, Failure> {
        self.validate()?;
        let encoded = serde_json::to_string(self).map_err(|_| invalid())?;
        if encoded.len() > MAX_BYTES {
            return Err(invalid());
        }
        Ok(encoded)
    }
}

pub(super) struct State {
    head: Option<String>,
    document: Document,
    scope: String,
    candidate: String,
    source: String,
}

impl State {
    pub(super) fn load(
        remote: &Remote,
        candidate: &Candidate,
        title: &str,
        body: &str,
    ) -> Result<Self, Failure> {
        verify_rules(remote)?;
        let head = remote.reference(BRANCH)?;
        let document = match &head {
            Some(commit) => read_document(remote, commit)?,
            None => Document::default(),
        };
        if document.entries.values().any(|entry| entry.sync.is_some()) {
            return Err(Failure::new(
                5,
                "GitHub synchronization is interrupted; reconcile it first",
            ));
        }
        let state = Self {
            head,
            document,
            scope: candidate.scope().into(),
            candidate: candidate.publication_fingerprint(title, body)?,
            source: candidate.source.clone(),
        };
        state.check_intent()?;
        Ok(state)
    }

    fn check_intent(&self) -> Result<(), Failure> {
        if self
            .document
            .entries
            .get(&self.scope)
            .and_then(|entry| entry.pending.as_ref())
            .is_some_and(|pending| pending != &self.candidate)
        {
            return Err(Failure::new(
                5,
                "GitHub publication state has an interrupted candidate; replay its exact inputs",
            ));
        }
        Ok(())
    }

    pub(super) fn has_pending(&self) -> bool {
        self.document
            .entries
            .get(&self.scope)
            .is_some_and(|entry| entry.pending.is_some())
    }

    pub(super) fn prior(&self) -> Option<Review> {
        self.document.entries.get(&self.scope)?.prior.clone()
    }

    pub(super) fn reserve(&mut self, remote: &Remote) -> Result<(), Failure> {
        self.check_intent()?;
        if remote.reference(BRANCH)? != self.head {
            return Err(Failure::new(
                5,
                "GitHub publication state moved; retry from current state",
            ));
        }
        let entry = self.document.entries.entry(self.scope.clone()).or_default();
        if entry.pending.as_deref() == Some(&self.candidate) {
            return Ok(());
        }
        entry.pending = Some(self.candidate.clone());
        self.persist(remote)
    }

    pub(super) fn complete(&mut self, remote: &Remote, observation: &Value) -> Result<(), Failure> {
        // A deferral during submission can leave a source ref behind. Retain the
        // pending intent so changed candidates cannot bypass reconciliation.
        if !matches!(
            observation["outcome"].as_str(),
            Some("created" | "existing" | "reconciled")
        ) {
            return Ok(());
        }
        let review: Review =
            serde_json::from_value(observation["review"].clone()).map_err(|_| invalid())?;
        review.validate(&self.scope)?;
        if review.source != self.source {
            return Err(invalid());
        }
        self.document.entries.insert(
            self.scope.clone(),
            Entry {
                prior: Some(review),
                pending: None,
                sync: None,
            },
        );
        self.persist(remote)
    }

    fn persist(&mut self, remote: &Remote) -> Result<(), Failure> {
        persist_snapshot(remote, &mut self.head, &self.document)
    }
}

fn check_snapshot(remote: &Remote, head: &Option<String>) -> Result<(), Failure> {
    if &remote.reference(BRANCH)? != head {
        return Err(Failure::new(
            5,
            "GitHub publication state moved; retry from current state",
        ));
    }
    Ok(())
}

fn persist_snapshot(
    remote: &Remote,
    head: &mut Option<String>,
    document: &Document,
) -> Result<(), Failure> {
    check_snapshot(remote, head)?;
    let raw = document.encode()?;
    let tree = write_tree(remote, &raw)?;
    let commit = write_commit(remote, &tree, head.as_deref())?;
    update_ref(remote, &commit, head.is_some())?;
    *head = Some(commit);
    Ok(())
}

pub(super) enum SyncSelection {
    Ready(SyncState),
    Deferred(&'static str),
}

pub(super) struct SyncState {
    head: Option<String>,
    document: Document,
    scope: String,
}

impl SyncState {
    pub(super) fn load(remote: &Remote, requested: Option<u64>) -> Result<SyncSelection, Failure> {
        let Some(head) = remote.reference(BRANCH)? else {
            return Ok(SyncSelection::Deferred("untracked"));
        };
        verify_rules(remote)?;
        let document = read_document(remote, &head)?;
        let scope = match Self::select(&document, requested)? {
            Ok(scope) => scope,
            Err(reason) => return Ok(SyncSelection::Deferred(reason)),
        };
        Ok(SyncSelection::Ready(Self {
            head: Some(head),
            document,
            scope,
        }))
    }

    fn select(
        document: &Document,
        requested: Option<u64>,
    ) -> Result<Result<String, &'static str>, Failure> {
        if document
            .entries
            .values()
            .any(|entry| entry.pending.is_some())
        {
            return Ok(Err("publication_pending"));
        }
        let pending: Vec<_> = document
            .entries
            .iter()
            .filter(|(_, entry)| entry.sync.is_some())
            .collect();
        match pending.as_slice() {
            [(scope, entry)] => {
                if requested
                    .is_some_and(|id| entry.prior.as_ref().is_none_or(|review| review.id != id))
                {
                    return Ok(Err("sync_pending"));
                }
                return Ok(Ok((*scope).clone()));
            }
            [] => {}
            _ => return Err(invalid()),
        }
        let Some(id) = requested else {
            return Ok(Err("no_pending"));
        };
        let matches: Vec<_> = document
            .entries
            .iter()
            .filter(|(_, entry)| entry.prior.as_ref().is_some_and(|review| review.id == id))
            .collect();
        match matches.as_slice() {
            [(scope, _)] => Ok(Ok((*scope).clone())),
            [] => Ok(Err("untracked")),
            _ => Err(invalid()),
        }
    }

    pub(super) fn prior(&self) -> Result<&Review, Failure> {
        self.document
            .entries
            .get(&self.scope)
            .and_then(|entry| entry.prior.as_ref())
            .ok_or_else(invalid)
    }

    pub(super) fn intent(&self) -> Option<&SyncIntent> {
        self.document.entries.get(&self.scope)?.sync.as_ref()
    }

    pub(super) fn check(&self, remote: &Remote) -> Result<(), Failure> {
        check_snapshot(remote, &self.head)
    }

    pub(super) fn reserve(&mut self, remote: &Remote, intent: SyncIntent) -> Result<(), Failure> {
        let entry = self
            .document
            .entries
            .get_mut(&self.scope)
            .ok_or_else(invalid)?;
        if entry.sync.is_some() {
            return Err(invalid());
        }
        entry.sync = Some(intent);
        persist_snapshot(remote, &mut self.head, &self.document)
    }

    pub(super) fn finish(&mut self, remote: &Remote, advanced: bool) -> Result<(), Failure> {
        let entry = self
            .document
            .entries
            .get_mut(&self.scope)
            .ok_or_else(invalid)?;
        let intent = entry.sync.take().ok_or_else(invalid)?;
        let prior = entry.prior.as_mut().ok_or_else(invalid)?;
        if advanced {
            prior.head = intent.head;
            prior.synchronized_base = Some(intent.base);
        }
        persist_snapshot(remote, &mut self.head, &self.document)
    }
}

fn verify_rules(remote: &Remote) -> Result<(), Failure> {
    let rules: Vec<Value> = remote.required("/rules/branches/upkeep%2Fstate", &[])?;
    for kind in ["creation", "update", "deletion", "non_fast_forward"] {
        if !rules.iter().any(|rule| rule["type"] == kind) {
            return Err(Failure::new(
                5,
                "GitHub receipt state requires active creation, update, deletion and history rules",
            ));
        }
    }
    Ok(())
}

fn read_document(remote: &Remote, commit: &str) -> Result<Document, Failure> {
    let tree = remote.tree(&base_tree(remote, commit)?)?;
    let (mode, kind, blob) = tree.get(FILE).ok_or_else(invalid)?;
    if tree.len() != 1 || mode != "100644" || kind != "blob" {
        return Err(invalid());
    }
    let raw = read_blob(remote, blob)?;
    Document::from_bytes(&raw, blob)
}

fn read_blob(remote: &Remote, blob: &str) -> Result<String, Failure> {
    let mut request = remote
        .agent
        .get(format!("{}/git/blobs/{blob}", remote.repository))
        .header("Accept", "application/vnd.github.raw+json")
        .header("User-Agent", "upkeep-bot")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(token) = &remote.token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = request.call().map_err(|_| invalid())?;
    if response.status().as_u16() != 200 {
        return Err(invalid());
    }
    let raw = response
        .body_mut()
        .with_config()
        .limit(MAX_BYTES as u64)
        .read_to_vec()
        .map_err(|_| invalid())?;
    String::from_utf8(raw).map_err(|_| invalid())
}

fn write_tree(remote: &Remote, raw: &str) -> Result<String, Failure> {
    let hash = git_blob(raw);
    let blob = remote.post("/git/blobs", &json!({"content":raw,"encoding":"utf-8"}))?;
    if text(&blob, "/sha")? != hash {
        return Err(invalid());
    }
    let tree = remote.post(
        "/git/trees",
        &json!({"tree":[{"path":FILE,"mode":"100644","type":"blob","sha":hash}]}),
    )?;
    let id = text(&tree, "/sha")?;
    let expected = Tree::from([(FILE.into(), ("100644".into(), "blob".into(), hash))]);
    if !sha(id) || remote.tree(id)? != expected {
        return Err(invalid());
    }
    Ok(id.into())
}

fn write_commit(remote: &Remote, tree: &str, parent: Option<&str>) -> Result<String, Failure> {
    let parents: Vec<_> = parent.into_iter().collect();
    let commit = remote.post(
        "/git/commits",
        &json!({"message":"chore(upkeep): record publication state","tree":tree,"parents":parents}),
    )?;
    let id = text(&commit, "/sha")?;
    if !sha(id) {
        return Err(invalid());
    }
    let verified: Value = remote.required(&format!("/git/commits/{id}"), &[])?;
    let actual_parents = verified["parents"].as_array().ok_or_else(invalid)?;
    if text(&verified, "/sha")? != id
        || text(&verified, "/tree/sha")? != tree
        || actual_parents.len() != parents.len()
        || actual_parents
            .iter()
            .zip(parents)
            .any(|(actual, parent)| actual["sha"] != parent)
    {
        return Err(invalid());
    }
    Ok(id.into())
}

fn update_ref(remote: &Remote, commit: &str, exists: bool) -> Result<(), Failure> {
    // All updates are fast-forward from the verified snapshot. GitHub refuses
    // siblings of a concurrently advanced head. Reconcile only the exact
    // proposed commit after an uncertain API response.
    let result = if exists {
        remote.patch(
            "/git/refs/heads/upkeep/state",
            &json!({"sha":commit,"force":false}),
        )
    } else {
        remote.post(
            "/git/refs",
            &json!({"ref":format!("refs/heads/{BRANCH}"),"sha":commit}),
        )
    };
    if remote.reference(BRANCH)?.as_deref() != Some(commit) {
        return Err(Failure::new(
            5,
            "GitHub publication state update did not converge",
        ));
    }
    // A verified readback of our exact immutable commit reconciles an
    // ambiguous write response without resending the write.
    drop(result);
    Ok(())
}

#[cfg(test)]
mod tests;
