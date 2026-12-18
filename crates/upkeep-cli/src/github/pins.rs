//! Explicit authorization for a single preview, separate from dependency delivery.
use super::{Failure, Target, publish, validate_target};
use crate::{branch_handoff, pr_context, review::Candidate};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authorization {
    target: Target,
    evidence_sha256: String,
    result_sha256: String,
}

pub(crate) struct PinRequest<'a> {
    pub(crate) repository: &'a str,
    pub(crate) base: &'a str,
    pub(crate) file: &'a str,
    pub(crate) original: &'a str,
    pub(crate) changed: &'a str,
    pub(crate) evidence: &'a str,
    pub(crate) result: &'a str,
    pub(crate) tool: &'a str,
    pub(crate) current: &'a str,
    pub(crate) proposed: &'a str,
    pub(crate) title: String,
    pub(crate) body: String,
}

impl PinRequest<'_> {
    fn authorize(&self, path: &Path) -> Result<Target, Failure> {
        let approval: Authorization =
            serde_json::from_slice(&pr_context::read(path, 64 * 1024)?)
                .map_err(|_| Failure::new(5, "invalid GitHub pin authorization"))?;
        let target = validate_target(approval.target)?;
        if !self
            .repository
            .eq_ignore_ascii_case(&format!("{}/{}", target.owner, target.repository))
            || approval.evidence_sha256 != self.evidence
            || approval.result_sha256 != self.result
            || !super::sha(self.base)
        {
            return Err(Failure::new(
                5,
                "GitHub pin authorization differs from preview",
            ));
        }
        Ok(target)
    }

    pub(crate) fn publish(
        &self,
        path: &Path,
        port: Option<u16>,
        options: &branch_handoff::Args,
        state_mode: (bool, bool),
    ) -> Result<Value, Failure> {
        let target = self.authorize(path)?;
        if let Some(reason) = target.rollout.deferral(None, ["workflow"].into_iter()) {
            return Ok(json!({"outcome": "deferred", "reason": reason}));
        }
        let mut candidate = Candidate::workflow(
            (&target, target.app_id, port.is_some()),
            self.tool,
            self.current,
            self.proposed,
            options.prior_publication.as_deref(),
        )?;
        let changes = BTreeMap::from([(self.file.into(), self.changed.to_owned())]);
        publish::create(
            options,
            &target,
            port,
            &mut candidate,
            publish::Publication {
                base: self.base,
                changes: &changes,
                title: &self.title,
                body: &self.body,
                pin_input: Some((self.file, self.original)),
                persist_state: state_mode.0,
                reconcile_only: state_mode.1,
                refresh_review: None,
            },
        )
    }
}
