//! Shared identity and prior-review policy for create-only publishers.
//! Only runner-protected publication output is authoritative. Provider adapters
//! independently recheck the review and refs before evaluating this policy.
use crate::{Failure, digest_bytes, pr_context};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn branch_name(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 240
        && !branch.starts_with('-')
        && !branch.ends_with('.')
        && !branch.contains("..")
        && !branch.starts_with("upkeep/")
        && !branch.starts_with("refs/")
        && branch
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_/.".contains(&b))
}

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

#[cfg(test)]
mod contracts {
    use super::*;
    #[test]
    fn target_names_never_accept_proposal_or_git_control_paths() {
        for name in ["main", "release/1.2", "a_b-c"] {
            assert!(branch_name(name));
        }
        for name in [
            "",
            "-head",
            "upkeep/owned",
            "refs/heads/main",
            "x/../y",
            "x//y",
            "x.lock",
            "x/.hidden",
            "a b",
            "x.",
            "a:b",
            &"z".repeat(241),
        ] {
            assert!(!branch_name(name), "{name}");
        }
    }

    #[test]
    fn replay_needs_the_same_review_head_targets_and_text() {
        let candidate = Candidate {
            source: format!("upkeep/{}", "a".repeat(32)),
            prior: None,
            scope: "b".repeat(64),
            targets: "c".repeat(64),
        };
        let head = "d".repeat(40);
        for kind in ["pull_request", "merge_request"] {
            let Ok(record) = candidate.published((kind, "created"), 42, &head, ("title", "body"))
            else {
                panic!("valid review")
            };
            let Ok(prior) = serde_json::from_value::<Review>(record["review"].clone()) else {
                panic!("receipt round trip")
            };
            assert!(prior.validate(&candidate.scope).is_ok());
            for (active, observed, title, expected) in [
                (true, Some(head.as_str()), "title", "existing"),
                (true, None, "title", "conflict"),
                (true, Some("manual"), "title", "conflict"),
                (false, None, "title", "deferred"),
                (true, Some(head.as_str()), "edited", "conflict"),
                (false, Some("manual"), "title", "conflict"),
            ] {
                for _ in 0..2 {
                    let result =
                        candidate.decision(&prior, (active, observed), kind, (title, "body"));
                    match result {
                        Err(_) => assert_eq!(expected, "conflict"),
                        Ok(Some(value)) => assert_eq!(value["outcome"], expected),
                        Ok(None) => panic!("no new create on replay"),
                    }
                }
            }
            let mut changed = prior.clone();
            changed.targets = "e".repeat(64);
            assert!(
                candidate
                    .decision(&changed, (true, Some(&head)), kind, ("title", "body"))
                    .is_err()
            );
            assert!(changed.validate(&"f".repeat(64)).is_err());
        }
    }
}
