//! Offline TanStack Source dependency delivery and publication capability gate.
mod remote;
mod target_file;

use crate::{Failure, azure, delivery_files, output_line, pr_context, review};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;

#[derive(clap::Args)]
#[group(id = "SourceDelivery")]
pub(super) struct Args {
    /// Operator-owned Source target descriptor outside the checkout.
    #[arg(long)]
    target: PathBuf,
    /// Inspect Source using a single-repository, read-only app installation.
    #[arg(long)]
    inspect: bool,
    /// Inspect an approved disposable installation with the exact five pilot grants.
    #[arg(long, requires = "inspect")]
    disposable_pilot: bool,
    /// Checkout containing the prepared base revision.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    #[command(flatten)]
    evidence: pr_context::Args,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Target {
    owner: String,
    repository: String,
    repository_id: String,
    installation_id: String,
    branch: String,
    #[serde(skip_serializing)]
    base_revision: String,
    #[serde(default, skip_serializing)]
    rollout: upkeep_config::Rollout,
}

fn invalid() -> Failure {
    Failure::new(5, "invalid external TanStack Source delivery target")
}

fn component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with(['.', '-'])
        && !value.ends_with('.')
        && !value.contains("..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn revision(value: &str) -> bool {
    value.len() == 40
        && value.bytes().all(|b| b.is_ascii_hexdigit())
        && value.bytes().any(|b| b != b'0')
}

impl Target {
    fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repository)
    }

    fn read(args: &Args) -> Result<Self, Failure> {
        let root = delivery_files::git(&args.path, &["rev-parse", "--show-toplevel"])?;
        let root = String::from_utf8(root).map_err(|_| invalid())?;
        let root = PathBuf::from(root.trim_end_matches(['\r', '\n']))
            .canonicalize()
            .map_err(|_| invalid())?;
        if args.path.canonicalize().map_err(|_| invalid())? != root {
            return Err(invalid());
        }
        let bytes = target_file::read(&args.target, &root)?;
        let target: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        target.validate()?;
        Ok(target)
    }

    fn validate(&self) -> Result<(), Failure> {
        if !component(&self.owner)
            || !component(&self.repository)
            || !component(&self.repository_id)
            || !component(&self.installation_id)
            || !azure::branch_name(&self.branch)
            || self.branch.starts_with("upkeep/")
            || !revision(&self.base_revision)
            || self.rollout.max_active_prs().is_some()
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn deferral(&self, report: &pr_context::Prepared) -> Option<&'static str> {
        self.rollout.deferral(
            report.update_group.as_deref(),
            report
                .updates
                .iter()
                .map(|m| match m.declaration.ecosystem {
                    upkeep_core::Ecosystem::Python => "python",
                    upkeep_core::Ecosystem::Npm => "npm",
                    upkeep_core::Ecosystem::Cargo => "cargo",
                }),
        )
    }
}

fn verified_changes(
    args: &Args,
    target: &Target,
    report: &pr_context::Prepared,
) -> Result<std::collections::BTreeMap<PathBuf, String>, Failure> {
    let head = delivery_files::git(&args.path, &["rev-parse", "--verify", "HEAD"])?;
    if report.base_revision != target.base_revision
        || !std::str::from_utf8(&head).is_ok_and(|head| head.trim_end() == target.base_revision)
    {
        return Err(Failure::new(
            5,
            "Source preparation differs from expected base",
        ));
    }
    let embedded = delivery_files::embedded(report)?;
    let changes = delivery_files::apply(&args.path, report, &args.evidence.patch)?;
    if changes.is_empty() || embedded.is_some_and(|files| files != changes) {
        return Err(Failure::new(5, "Source patch differs from preparation"));
    }
    Ok(changes)
}

pub(super) fn run(args: Args, publish: bool) -> Result<(), Failure> {
    if publish && args.inspect {
        return Err(Failure::new(
            5,
            "Source inspection is available only through source-preview",
        ));
    }
    let target = Target::read(&args)?;
    let (report, title, body) = pr_context::render(&args.evidence, None)?;
    let changes = verified_changes(&args, &target, &report)?;
    let candidate = review::Candidate::new(&target, &report, "source-v1", None)?;
    let reason = target.deferral(&report);
    // A local target cannot attest remote installation scope or draft semantics.
    // Never acquire credentials or stage a branch before both are established.
    if publish && reason.is_none() {
        return Err(Failure::new(
            5,
            "Source publication unsupported: app Git push and atomic exact-base, exact-head draft creation and retry safety are unverified",
        ));
    }
    let observation = if args.inspect {
        Some(remote::inspect(
            &target,
            if args.disposable_pilot {
                remote::GrantProfile::DisposablePilot
            } else {
                remote::GrantProfile::ReadOnly
            },
            &remote::Proposal {
                branch: &candidate.source,
                title: &title,
                body: &body,
            },
        )?)
    } else {
        None
    };
    let output = json!({
        "provider": "source",
        "mode": if publish { "publish" } else { "dry_run" },
        "publication": "deferred",
        "reason": reason.unwrap_or("source_publication_unverified"),
        "target": target,
        "expected_base": report.base_revision,
        "patch_sha256": report.patch_sha256,
        "update_group": report.update_group,
        "scope": candidate.scope(),
        "proposal_sha256": candidate.publication_fingerprint(&title, &body)?,
        "files": changes.keys().collect::<Vec<_>>(),
        "pull_request": {
            "head": candidate.source,
            "base": target.branch,
            "title": title,
            "body": body,
            "draft": true
        },
        "observation": observation
    });
    output_line(&output.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn target() -> Target {
        Target {
            owner: "lhajoosten".into(),
            repository: "consumer".into(),
            repository_id: "repo_123".into(),
            installation_id: "install_456".into(),
            branch: "main".into(),
            base_revision: "a".repeat(40),
            rollout: upkeep_config::Rollout::default(),
        }
    }

    #[test]
    fn rejects_ambiguous_targets_and_reserved_refs() {
        assert!(target().validate().is_ok());
        for value in ["", "..", "a/b", "https://secret@host", "a\nb", "-option"] {
            let mut input = target();
            input.repository = value.into();
            assert!(input.validate().is_err());
            let mut input = target();
            input.installation_id = value.into();
            assert!(input.validate().is_err());
        }
        let mut input = target();
        input.branch = "upkeep/state".into();
        assert!(input.validate().is_err());
    }

    #[test]
    fn requires_a_full_nonzero_base_object_id() {
        for base in [
            "main".into(),
            "a".repeat(39),
            "0".repeat(40),
            "g".repeat(40),
        ] {
            let mut input = target();
            input.base_revision = base;
            assert!(input.validate().is_err());
        }
    }

    #[test]
    fn scope_target_is_stable_across_bases_but_bound_to_installation() {
        let mut input = target();
        let original = json!(input);
        input.base_revision = "b".repeat(40);
        assert_eq!(original, json!(input));
        input.installation_id = "other".into();
        assert_ne!(original, json!(input));
    }
}
