//! An operator-selected replacement of a single, already active draft.
//! No PR creation, title/description write or change to the active-PR ledger.
use super::{ActivePull, Failure, Remote};
use crate::azure::{Changes, Delivery, Retained, digest_bytes, pr_context};
use serde_json::{Value, json};

struct Refresh<'a> {
    remote: &'a Remote,
    identity: ActivePull<'a>,
    expected: &'a str,
    staging: String,
    new: &'a Delivery,
}

impl Remote {
    pub(in crate::azure) fn refresh(
        &self,
        bot: &str,
        id: u64,
        expected: &str,
        old: &Retained,
        new: &Delivery,
    ) -> Result<Value, Failure> {
        if expected.len() != 40 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Failure::new(5, "invalid expected Azure source head"));
        }
        self.assert_bot(bot)?;
        let identity = ActivePull {
            id,
            source: &new.source,
            base: &new.base,
            bot,
        };
        let key = format!(
            "{}:{id}:{expected}:{}:{}",
            new.source, new.report.base_revision, new.report.patch_sha256
        );
        let staging = format!("refs/heads/upkeep/staging/{}", digest_bytes(key.as_bytes()));
        Refresh {
            remote: self,
            identity,
            expected,
            staging,
            new,
        }
        .run(old)
    }
}

impl Refresh<'_> {
    fn run(&self, old: &Retained) -> Result<Value, Failure> {
        let current = self
            .remote
            .head(self.identity.source)?
            .ok_or_else(|| Failure::new(5, "missing Azure draft source"))?;
        if current != self.expected {
            // A response or process may have been lost after the CAS. Only
            // accept the immutable staged commit for this specific transition.
            if self.remote.head(&self.staging)?.as_deref() != Some(&current) {
                return Err(Failure::new(5, "Azure draft differs from expected head"));
            }
            return self.finish(&current, "unchanged");
        }
        self.verify(&old.report, &old.changes, self.expected)?;
        self.remote.verify_files(&self.new.report, None)?;
        let replacement = self.stage()?;
        self.check_ready(self.expected)?;
        let request = json!([{"name":self.identity.source, "oldObjectId":self.expected,
                             "newObjectId":replacement}]);
        let result = self.remote.post("refs", &request);
        if self.remote.head(self.identity.source)?.as_deref() != Some(&replacement) {
            return Err(result.err().unwrap_or_else(|| {
                Failure::new(
                    5,
                    "Azure draft replacement unconfirmed; inspect refs before retrying",
                )
            }));
        }
        self.finish(&replacement, "refreshed")
    }

    fn verify(
        &self,
        report: &pr_context::Prepared,
        changes: &Changes,
        head: &str,
    ) -> Result<Value, Failure> {
        let ActivePull {
            id,
            bot,
            source,
            base,
        } = self.identity;
        let receipt = self
            .remote
            .verify_active(id, bot, base, source, report, changes)?;
        if receipt["source_head"] != head {
            return Err(Failure::new(5, "Azure draft moved during verification"));
        }
        self.check_ready(head)?;
        Ok(receipt)
    }

    // Azure does not offer a single conditional operation covering both PR
    // metadata and refs. Never overwrite reviewer text or silently reuse it.
    fn check_ready(&self, head: &str) -> Result<(), Failure> {
        let ActivePull {
            id, source, base, ..
        } = self.identity;
        let pr: Value = self.remote.get(&format!("pullrequests/{id}"), &[])?;
        if !self.identity.matches(&pr)
            || pr["isDraft"] != true
            || pr["lastMergeSourceCommit"]["commitId"] != head
            || pr["title"] != self.new.draft["title"]
            || pr["description"] != self.new.draft["description"]
            || pr["mergeStatus"] != "succeeded"
            || pr["lastMergeTargetCommit"]["commitId"] != self.new.report.base_revision
        {
            return Err(Failure::new(
                5,
                "Azure refresh requires the active draft and exact replacement preview text without conflicts",
            ));
        }
        self.check_refs(source, base, head)
    }

    fn check_refs(&self, source: &str, base: &str, head: &str) -> Result<(), Failure> {
        if self.remote.head(source)?.as_deref() != Some(head)
            || self.remote.head(base)?.as_deref() != Some(&self.new.report.base_revision)
        {
            return Err(Failure::new(5, "stale Azure refresh refs"));
        }
        Ok(())
    }

    // A replacement must have the prepared base as its sole parent, including
    // when an old group member disappears. Stage and verify the whole tree
    // before conditionally moving the draft ref, never edit the old tip in place.
    fn stage(&self) -> Result<String, Failure> {
        let report = &self.new.report;
        let revision = &report.base_revision;
        let marker = format!(
            "Upkeep dependency update\n\nBase: {revision}\nPatch-SHA256: {}",
            report.patch_sha256
        );
        let mut head = self
            .remote
            .reserve(&self.staging, revision, self.identity.bot)?;
        if head == *revision {
            head = self.remote.push_update(
                &self.staging,
                self.identity.base,
                revision,
                &marker,
                &self.new.changes,
            )?;
        }
        let staged = ActivePull {
            source: &self.staging,
            ..self.identity
        };
        self.remote
            .verify_active_commit(&staged, &head, &marker, report, &self.new.changes)?;
        Ok(head)
    }

    fn finish(&self, head: &str, outcome: &str) -> Result<Value, Failure> {
        let mut receipt = self.verify(&self.new.report, &self.new.changes, head)?;
        let ActivePull {
            id, source, base, ..
        } = self.identity;
        self.remote
            .verify_push(source, head, self.identity.bot, Some(self.expected))?;
        receipt["iteration_statuses"] =
            json!(self.remote.iteration_statuses(id, source, base, head)?);
        self.check_ready(head)?;
        receipt["mode"] = "refresh".into();
        receipt["result"] = outcome.into();
        receipt["previous_head"] = self.expected.into();
        receipt["staging_ref"] = self.staging.as_str().into();
        Ok(receipt)
    }
}
