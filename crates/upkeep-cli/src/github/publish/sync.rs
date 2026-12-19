//! Fast-forward synchronization of an existing, receipt-bound GitHub proposal.
use super::{
    Failure, Remote, Review, Target, Tree, authorize_runner, base_tree, sha,
    state::{SyncIntent, SyncSelection, SyncState},
    text, verify_scope,
};
use serde_json::{Value, json};
use std::{path::PathBuf, thread, time::Duration};

const READBACK_ATTEMPTS: usize = 30;

#[derive(clap::Args)]
pub(crate) struct SyncArgs {
    /// Trusted runner-owned GitHub target descriptor.
    #[arg(long)]
    target: PathBuf,
    /// Existing PR to synchronize. Omit to recover an interrupted synchronization only.
    #[arg(long)]
    pull_request: Option<u64>,
    /// Replay GitHub responses on loopback without credentials.
    #[arg(long)]
    replay_port: Option<u16>,
}

pub(crate) fn run(args: SyncArgs) -> Result<(), Failure> {
    let target: Target = serde_json::from_slice(&crate::pr_context::read(&args.target, 64 * 1024)?)
        .map_err(|_| Failure::new(5, "invalid GitHub synchronization target"))?;
    let target = super::super::validate_target(target)?;
    if args.pull_request == Some(0) {
        return Err(invalid());
    }
    if let Some(reason) = target.rollout.deferral_without_scope() {
        return super::super::write_preview(&deferred(reason));
    }
    authorize_runner(&target)?;
    let remote = Remote::new(&target, args.replay_port)?;
    verify_scope(&remote, &target)?;
    let result = synchronize(&remote, &target, args.pull_request)?;
    super::super::write_preview(&result)
}

pub(super) fn synchronize(
    remote: &Remote,
    target: &Target,
    requested: Option<u64>,
) -> Result<Value, Failure> {
    let mut state = match SyncState::load(remote, requested)? {
        SyncSelection::Ready(state) => state,
        SyncSelection::Deferred(reason) => return Ok(deferred(reason)),
    };
    let prior = state.prior()?.clone();
    let runner = SyncRunner {
        remote,
        target,
        prior,
    };
    runner.verify_protection()?;
    if state.intent().is_some() {
        return runner.resume(&mut state, "reconciled");
    }
    runner.start(&mut state)
}

fn invalid() -> Failure {
    Failure::new(5, "invalid or unverified GitHub synchronization evidence")
}

fn deferred(reason: &str) -> Value {
    json!({"outcome":"deferred","reason":reason})
}

/// The original create-only receipt has a single parent. A synchronization
/// records the independently verified main revision, which is its second parent.
pub(super) fn review_base<'a>(review: &Review, commit: &'a Value) -> Result<&'a str, Failure> {
    if commit["sha"] != review.head {
        return Err(invalid());
    }
    let parents = commit["parents"].as_array().ok_or_else(invalid)?;
    let parent = matching_parent(parents, review.synchronized_base.as_deref())?;
    if !sha(parent) || parent == review.head {
        return Err(invalid());
    }
    Ok(parent)
}

fn matching_parent<'a>(parents: &'a [Value], recorded: Option<&str>) -> Result<&'a str, Failure> {
    match (parents, recorded) {
        ([parent], None) => text(parent, "/sha"),
        ([previous, base], Some(recorded))
            if base["sha"] == recorded
                && previous["sha"] != recorded
                && sha(text(previous, "/sha")?) =>
        {
            text(base, "/sha")
        }
        _ => Err(invalid()),
    }
}

fn ancestor(remote: &Remote, old: &str, new: &str) -> Result<bool, Failure> {
    if old == new {
        return Ok(true);
    }
    let comparison: Value = remote.required(&format!("/compare/{old}...{new}"), &[])?;
    Ok(comparison["base_commit"]["sha"] == old
        && comparison["merge_base_commit"]["sha"] == old
        && comparison["status"] == "ahead")
}

struct MergeTree {
    expected: Tree,
    edits: Vec<Value>,
}

impl MergeTree {
    // The existing publisher changes only regular files in place. Preserve each
    // exact reviewed blob and mode; a touched path modified on main needs a new review.
    fn transplant(
        original: &Tree,
        reviewed: &Tree,
        mut current: Tree,
    ) -> Result<Option<Self>, Failure> {
        if original.keys().ne(reviewed.keys()) {
            return Err(invalid());
        }
        let mut edits = Vec::new();
        for (path, before) in original {
            let after = reviewed.get(path).ok_or_else(invalid)?;
            if before == after {
                continue;
            }
            if before.0 != after.0
                || before.1 != "blob"
                || after.1 != "blob"
                || !matches!(before.0.as_str(), "100644" | "100755")
            {
                return Err(invalid());
            }
            if current.get(path) != Some(before) {
                return Ok(None);
            }
            current.insert(path.clone(), after.clone());
            edits.push(json!({"path":path,"mode":after.0,"type":"blob","sha":after.2}));
        }
        if edits.is_empty() {
            return Err(invalid());
        }
        Ok(Some(Self {
            expected: current,
            edits,
        }))
    }
}

fn reviewed_tree(remote: &Remote, source: &Value) -> Result<Tree, Failure> {
    let id = text(source, "/tree/sha")?;
    if !sha(id) {
        return Err(invalid());
    }
    remote.tree(id)
}

struct MergePlan {
    base_tree: String,
    tree: MergeTree,
}

impl MergePlan {
    fn build(remote: &Remote, prior: &Review, new_base: &str) -> Result<Option<Self>, Failure> {
        let source: Value = remote.required(&format!("/git/commits/{}", prior.head), &[])?;
        let old_base = review_base(prior, &source)?;
        if !ancestor(remote, old_base, new_base)? {
            return Ok(None);
        }
        let original = remote.tree(&base_tree(remote, old_base)?)?;
        let reviewed = reviewed_tree(remote, &source)?;
        let base_tree = base_tree(remote, new_base)?;
        let current = remote.tree(&base_tree)?;
        Ok(MergeTree::transplant(&original, &reviewed, current)?
            .map(|tree| Self { base_tree, tree }))
    }

    fn write(&self, remote: &Remote, prior: &Review, base: &str) -> Result<SyncIntent, Failure> {
        let tree = remote.post(
            "/git/trees",
            &json!({"base_tree":self.base_tree,"tree":self.tree.edits}),
        )?;
        let id = text(&tree, "/sha")?;
        if !sha(id) || remote.tree(id)? != self.tree.expected {
            return Err(invalid());
        }
        let commit = remote.post("/git/commits", &json!({"message":"chore(upkeep): synchronize proposal with base","tree":id,"parents":[prior.head,base]}))?;
        let head = text(&commit, "/sha")?;
        if !sha(head) || head == prior.head {
            return Err(invalid());
        }
        let intent = SyncIntent {
            base: base.into(),
            head: head.into(),
        };
        self.verify(remote, prior, &intent)?;
        Ok(intent)
    }

    fn verify(&self, remote: &Remote, prior: &Review, intent: &SyncIntent) -> Result<(), Failure> {
        let commit: Value = remote.required(&format!("/git/commits/{}", intent.head), &[])?;
        if commit["sha"] != intent.head
            || commit["parents"].as_array().is_none_or(|parents| {
                parents.len() != 2
                    || parents[0]["sha"] != prior.head
                    || parents[1]["sha"] != intent.base
            })
        {
            return Err(invalid());
        }
        let id = text(&commit, "/tree/sha")?;
        if !sha(id) || remote.tree(id)? != self.tree.expected {
            return Err(invalid());
        }
        Ok(())
    }
}

fn pull_is_open(pull: &Value) -> Result<bool, Failure> {
    match pull["state"].as_str() {
        Some("open") => Ok(true),
        Some("closed") => Ok(false),
        _ => Err(invalid()),
    }
}

struct Snapshot {
    head: String,
    open: bool,
}

struct SyncRunner<'a> {
    remote: &'a Remote,
    target: &'a Target,
    prior: Review,
}

impl SyncRunner<'_> {
    fn verify_protection(&self) -> Result<(), Failure> {
        let repo: Value = self.remote.required("", &[])?;
        let branch: Value = self
            .remote
            .required(&format!("/branches/{}", self.target.branch), &[])?;
        if repo["default_branch"] != self.target.branch
            || branch["protected"] != true
            || branch["name"] != self.target.branch
        {
            return Err(Failure::new(
                5,
                "GitHub synchronization requires the protected default branch",
            ));
        }
        let path = format!("/rules/branches/{}", self.prior.source.replace('/', "%2F"));
        let rules: Vec<Value> = self.remote.required(&path, &[])?;
        if ["creation", "update", "non_fast_forward"]
            .iter()
            .any(|kind| !rules.iter().any(|rule| rule["type"] == *kind))
        {
            return Err(Failure::new(
                5,
                "GitHub synchronization requires protected proposal branch writes and history",
            ));
        }
        Ok(())
    }

    fn base(&self) -> Result<String, Failure> {
        self.remote
            .reference(&self.target.branch)?
            .ok_or_else(invalid)
    }

    fn same_review(&self, pull: &Value) -> bool {
        pull["number"] == self.prior.id
            && pull["user"]["id"] == self.target.bot_id
            && pull["head"]["repo"]["id"] == self.target.repository_id
            && pull["base"]["repo"]["id"] == self.target.repository_id
            && pull["head"]["ref"] == self.prior.source
            && pull["base"]["ref"] == self.target.branch
            && self.prior.check_text(&pull["title"], &pull["body"]).is_ok()
    }

    fn snapshot(&self) -> Result<Option<Snapshot>, Failure> {
        let pull: Value = self
            .remote
            .required(&format!("/pulls/{}", self.prior.id), &[])?;
        if !self.same_review(&pull) {
            return Ok(None);
        }
        let open = pull_is_open(&pull)?;
        let head = text(&pull, "/head/sha")?;
        if !sha(head) {
            return Err(invalid());
        }
        let reference = self.remote.reference(&self.prior.source)?;
        if reference.as_deref().is_some_and(|value| value != head) || (open && reference.is_none())
        {
            return Ok(None);
        }
        Ok(Some(Snapshot {
            head: head.into(),
            open,
        }))
    }

    fn check_open_review(&self) -> Result<Option<&'static str>, Failure> {
        let Some(snapshot) = self.snapshot()? else {
            return Ok(Some("review_changed"));
        };
        if !snapshot.open {
            return Ok(Some("closed_review"));
        }
        if snapshot.head != self.prior.head {
            return Ok(Some("review_changed"));
        }
        Ok(None)
    }

    fn start(&self, state: &mut SyncState) -> Result<Value, Failure> {
        if let Some(reason) = self.check_open_review()? {
            return Ok(deferred(reason));
        }
        let base = self.base()?;
        let source: Value = self
            .remote
            .required(&format!("/git/commits/{}", self.prior.head), &[])?;
        if review_base(&self.prior, &source)? == base {
            return Ok(json!({"outcome":"current"}));
        }
        let Some(plan) = MergePlan::build(self.remote, &self.prior, &base)? else {
            return Ok(deferred("conflicting_base"));
        };
        self.reserve_and_advance(state, &plan, &base)
    }

    fn reserve_and_advance(
        &self,
        state: &mut SyncState,
        plan: &MergePlan,
        base: &str,
    ) -> Result<Value, Failure> {
        let intent = plan.write(self.remote, &self.prior, base)?;
        if self.base()? != base {
            return Ok(deferred("base_advanced"));
        }
        if let Some(reason) = self.check_open_review()? {
            return Ok(deferred(reason));
        }
        state.reserve(self.remote, intent)?;
        self.resume(state, "synchronized")
    }

    fn resume(&self, state: &mut SyncState, outcome: &str) -> Result<Value, Failure> {
        let intent = state.intent().ok_or_else(invalid)?.clone();
        let Some(snapshot) = self.snapshot()? else {
            return self.resume_lagging(state, &intent, outcome);
        };
        if !snapshot.open && snapshot.head == self.prior.head {
            state.finish(self.remote, false)?;
            return Ok(deferred("closed_review"));
        }
        if snapshot.head != self.prior.head && snapshot.head != intent.head {
            return Ok(deferred("review_changed"));
        }
        self.resume_verified(state, &intent, &snapshot, outcome)
    }

    fn resume_lagging(
        &self,
        state: &mut SyncState,
        intent: &SyncIntent,
        outcome: &str,
    ) -> Result<Value, Failure> {
        if self.remote.reference(&self.prior.source)?.as_deref() != Some(&intent.head) {
            return Ok(deferred("review_changed"));
        }
        self.verify_reserved(intent)?;
        self.complete(state, intent, outcome)
    }

    fn verify_reserved(&self, intent: &SyncIntent) -> Result<(), Failure> {
        let plan = MergePlan::build(self.remote, &self.prior, &intent.base)?.ok_or_else(invalid)?;
        plan.verify(self.remote, &self.prior, intent)
    }

    fn resume_verified(
        &self,
        state: &mut SyncState,
        intent: &SyncIntent,
        snapshot: &Snapshot,
        outcome: &str,
    ) -> Result<Value, Failure> {
        self.verify_reserved(intent)?;
        if snapshot.head != intent.head {
            if !ancestor(self.remote, &intent.base, &self.base()?)? {
                return Ok(deferred("conflicting_base"));
            }
            self.advance(state, intent)?;
        }
        self.complete(state, intent, outcome)
    }

    fn complete(
        &self,
        state: &mut SyncState,
        intent: &SyncIntent,
        outcome: &str,
    ) -> Result<Value, Failure> {
        self.wait_for_readback(intent)?;
        state.finish(self.remote, true)?;
        Ok(json!({"outcome":outcome,"pull_request":self.prior.id,"head":intent.head}))
    }

    fn wait_for_readback(&self, intent: &SyncIntent) -> Result<(), Failure> {
        for attempt in 0..READBACK_ATTEMPTS {
            if self.readback_ready(intent)? {
                return Ok(());
            }
            if attempt + 1 < READBACK_ATTEMPTS {
                thread::sleep(Duration::from_secs(1));
            }
        }
        Err(Failure::new(
            5,
            "GitHub synchronization requires receipt readback",
        ))
    }

    fn known_head(&self, head: &str, intent: &SyncIntent) -> bool {
        head == self.prior.head || head == intent.head
    }

    fn readback_ready(&self, intent: &SyncIntent) -> Result<bool, Failure> {
        let pull: Value = self
            .remote
            .required(&format!("/pulls/{}", self.prior.id), &[])?;
        let head = text(&pull, "/head/sha")?;
        // Retry only propagation of the two known heads. A foreign ref or
        // changed PR identity is never treated as eventual consistency.
        if !self.same_review(&pull) || !self.known_head(head, intent) {
            return Err(invalid());
        }
        let closed = !pull_is_open(&pull)?;
        let reference = self.remote.reference(&self.prior.source)?;
        if reference
            .as_deref()
            .is_some_and(|head| !self.known_head(head, intent))
        {
            return Err(invalid());
        }
        Ok(head == intent.head
            && (reference.as_deref() == Some(&intent.head) || (closed && reference.is_none())))
    }

    fn advance(&self, state: &SyncState, intent: &SyncIntent) -> Result<(), Failure> {
        state.check(self.remote)?;
        let snapshot = self.snapshot()?.ok_or_else(invalid)?;
        if !snapshot.open || snapshot.head != self.prior.head {
            return Err(invalid());
        }
        let result = self.remote.patch(
            &format!("/git/refs/heads/{}", self.prior.source),
            &json!({"sha":intent.head,"force":false}),
        );
        // An ambiguous response is resolved exclusively by the bounded readback.
        drop(result);
        Ok(())
    }
}
