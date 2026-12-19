//! Shared identity and prior-review policy for create-only publishers.
//! Only runner-protected publication output is authoritative. Provider adapters
//! independently recheck the review and refs before evaluating this policy.
use crate::{Failure, digest_bytes, pr_context};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct Candidate {
    pub source: String,
    pub prior: Option<Review>,
    scope: String,
    targets: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Review {
    pub id: u64,
    pub source: String,
    pub head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synchronized_base: Option<String>,
    scope: String,
    targets: String,
    text: String,
}

#[derive(Deserialize)]
struct Publication {
    observation: Observation,
}

#[derive(Deserialize)]
struct Observation {
    review: Review,
}

fn digest(value: impl Serialize) -> Result<String, Failure> {
    serde_json::to_vec(&value)
        .map(|bytes| digest_bytes(&bytes))
        .map_err(|_| Failure::new(5, "invalid review identity"))
}

fn identity(report: &pr_context::Prepared) -> Result<Value, Failure> {
    match (&report.update_group, &report.updates[..]) {
        (Some(name), _) => Ok(json!(["group", name])),
        (None, [m]) => Ok(json!([
            "package",
            m.declaration.ecosystem,
            m.declaration.manifest,
            m.declaration.group,
            m.declaration.name
        ])),
        _ => Err(Failure::new(5, "invalid update identity")),
    }
}

fn targets(report: &pr_context::Prepared) -> Result<String, Failure> {
    // Baselines, patch bytes and declaration order can change on rebase.
    // The operator's close decision concerns the proposed member versions.
    let mut members = report
        .updates
        .iter()
        .map(|m| {
            let d = &m.declaration;
            (d.ecosystem, &d.manifest, &d.group, &d.name, &m.target)
        })
        .collect::<Vec<_>>();
    members.sort_unstable();
    digest(members)
}

fn valid_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|c| c.is_ascii_hexdigit())
}

impl Review {
    fn read(path: &Path, scope: &str) -> Result<Self, Failure> {
        let previous: Publication =
            serde_json::from_slice(&pr_context::read(path, 8 * 1024 * 1024)?)
                .map_err(|_| Failure::new(5, "invalid previous publication"))?;
        let review = previous.observation.review;
        review.validate(scope)?;
        Ok(review)
    }

    pub(super) fn validate(&self, scope: &str) -> Result<(), Failure> {
        if self.id == 0
            || self.scope != scope
            || !valid_hex(&self.head, 40)
            || self
                .synchronized_base
                .as_ref()
                .is_some_and(|base| !valid_hex(base, 40) || base == &self.head)
            || !valid_hex(&self.targets, 64)
            || !valid_hex(&self.text, 64)
            || !self
                .source
                .strip_prefix("upkeep/")
                .is_some_and(|id| valid_hex(id, 32))
        {
            return Err(Failure::new(
                5,
                "previous publication differs from update scope",
            ));
        }
        Ok(())
    }

    pub fn check_text(&self, title: &Value, body: &Value) -> Result<(), Failure> {
        if digest((title, body))? != self.text {
            return Err(Failure::new(
                5,
                "prior review text changed; inspect manual edits",
            ));
        }
        Ok(())
    }
}

impl Candidate {
    pub(super) fn scope(&self) -> &str {
        &self.scope
    }

    pub(super) fn publication_fingerprint(
        &self,
        title: &str,
        body: &str,
    ) -> Result<String, Failure> {
        digest((&self.source, title, body))
    }

    pub fn workflow(
        target: impl Serialize,
        repository_url: &str,
        current: &str,
        proposed: &str,
        prior: Option<&Path>,
    ) -> Result<Self, Failure> {
        // Competing upgrades from the same pin contend on a create-only ref.
        // Moving the base or changing the release cannot bypass dismissal.
        let tool = repository_url.to_ascii_lowercase();
        let key = digest(("workflow", &tool, current.to_ascii_lowercase()))?;
        let scope = digest(("github-workflow", target, tool))?;
        Ok(Self {
            source: format!("upkeep/{}", &key[..32]),
            prior: prior.map(|path| Review::read(path, &scope)).transpose()?,
            scope,
            targets: digest(proposed.to_ascii_lowercase())?,
        })
    }

    pub fn new(
        target: &impl Serialize,
        report: &pr_context::Prepared,
        provider: impl Serialize,
        prior: Option<&Path>,
    ) -> Result<Self, Failure> {
        let identity = identity(report)?;
        // Preserve the v0.7 ref derivation exactly, also for staged receipts.
        let key = digest((
            target,
            &identity,
            &report.base_revision,
            &report.patch_sha256,
        ))?;
        let scope = digest((provider, target, identity))?;
        Ok(Self {
            source: format!("upkeep/{}", &key[..32]),
            prior: prior.map(|path| Review::read(path, &scope)).transpose()?,
            scope,
            targets: targets(report)?,
        })
    }

    pub fn published(
        &self,
        (kind, outcome): (&str, &str),
        id: u64,
        head: &str,
        (title, body): (&str, &str),
    ) -> Result<Value, Failure> {
        Ok(
            json!({"outcome":outcome,(kind):id,"review":{"id":id, "source":self.source,
            "head":head,"scope":self.scope,"targets":self.targets,"text":digest((title,body))?}}),
        )
    }

    pub(super) fn same_targets(&self, prior: &Review) -> bool {
        self.targets == prior.targets
    }

    pub fn decision(
        &self,
        prior: &Review,
        (active, ref_head): (bool, Option<&str>),
        kind: &str,
        (title, body): (&str, &str),
    ) -> Result<Option<Value>, Failure> {
        if ref_head.is_some_and(|head| head != prior.head) || (active && ref_head.is_none()) {
            return Err(Failure::new(5, "prior review source moved or disappeared"));
        }
        if active && prior.source == self.source {
            if prior.targets != self.targets || digest((title, body))? != prior.text {
                return Err(Failure::new(5, "candidate differs from prior draft"));
            }
            return Ok(Some(
                json!({"outcome":"existing",(kind):prior.id,"review":prior}),
            ));
        }
        let reason = if active {
            "changed_candidate"
        } else if prior.targets == self.targets || prior.source == self.source {
            "closed_review"
        } else {
            return Ok(None);
        };
        Ok(Some(
            json!({"outcome":"deferred","reason":reason,(kind):prior.id,"review":prior}),
        ))
    }
}
