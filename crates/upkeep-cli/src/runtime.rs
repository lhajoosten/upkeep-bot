//! Replay an operator-selected Dockerfile edit without building repository content.
mod scan;
use super::{
    Failure, delivery_files, digest_bytes, plan,
    pr_context::{self, FileEvidence, Prepared, read},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub(super) struct Args {
    /// Checkout containing the committed root Dockerfile.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Operator-owned approval, build receipts and offline image scans outside the checkout.
    #[arg(long)]
    runtime_evidence: PathBuf,
    /// Reviewed Git patch containing the single approved edit.
    #[arg(long)]
    patch: PathBuf,
}

fn invalid(message: &str) -> Failure {
    Failure::new(5, message)
}

#[derive(Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    platform: String,
    scanner_version: String,
    scanner_sha256: String,
    database_sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    schema_version: u32,
    base_revision: String,
    patch_sha256: String,
    from: String,
    to: String,
    snapshot: Snapshot,
    before_image: String,
    after_image: String,
    targets: BTreeSet<String>,
    allow_residual: BTreeSet<String>,
    allow_introduced: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    base_revision: String,
    patch_sha256: Option<String>,
    dockerfile_sha256: String,
    image: String,
    snapshot: Snapshot,
    scan_sha256: String,
    smoke_passed: bool,
}

#[derive(Serialize)]
struct Report {
    approval: Approval,
    before: Receipt,
    after: Receipt,
    cleared: BTreeSet<String>,
    introduced: BTreeSet<String>,
    residual: BTreeSet<String>,
}

fn load<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Result<T, Failure> {
    serde_json::from_slice(&read(&dir.join(name), 256 * 1024)?)
        .map_err(|_| invalid("invalid runtime approval or build receipt"))
}

fn sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn directory(path: &Path, repo: &Path) -> Result<PathBuf, Failure> {
    path.canonicalize()
        .ok()
        .filter(|p| p.is_dir() && !p.starts_with(repo))
        .ok_or_else(|| invalid("runtime evidence must be outside the checkout"))
}

impl Approval {
    fn validate(&self, repo: &Path, patch: &Path) -> Result<(), Failure> {
        if self.schema_version != 1
            || plan::revision(repo).as_ref() != Some(&self.base_revision)
            || digest_bytes(&read(patch, 4 * 1024 * 1024)?) != self.patch_sha256
            || self.targets.is_empty()
        {
            return Err(invalid(
                "expected explicit runtime targets and the approved revision and patch",
            ));
        }
        let image = |s: &str| s.strip_prefix("sha256:").is_some_and(sha);
        if self.snapshot.platform != "linux/amd64"
            || !sha(&self.snapshot.scanner_sha256)
            || !sha(&self.snapshot.database_sha256)
            || !image(&self.before_image)
            || !image(&self.after_image)
            || self.before_image == self.after_image
        {
            return Err(invalid(
                "invalid runtime platform, database or image digest",
            ));
        }
        Ok(())
    }

    fn verify_edit(&self, repo: &Path, before: &Receipt, after: &Receipt) -> Result<(), Failure> {
        let source = read(&repo.join("Dockerfile"), 1024 * 1024)?;
        let text = std::str::from_utf8(&source).map_err(|_| invalid("invalid Dockerfile text"))?;
        let candidate = upkeep_edit::update_dockerfile(text, &self.from, &self.to)
            .map_err(|_| invalid("cannot reproduce approved Dockerfile edit"))?;
        if digest_bytes(&source) != before.dockerfile_sha256
            || digest_bytes(candidate.as_bytes()) != after.dockerfile_sha256
            || candidate.len() > 1024 * 1024
        {
            return Err(invalid(
                "runtime evidence does not match the selected Dockerfile edit",
            ));
        }
        Ok(())
    }
}

impl Report {
    fn verify(path: &Path, input: &Path, patch: &Path) -> Result<Self, Failure> {
        let repo = path
            .canonicalize()
            .map_err(|_| invalid("invalid runtime checkout"))?;
        let dir = directory(input, &repo)?;
        let approval: Approval = load(&dir, "approval.json")?;
        approval.validate(&repo, patch)?;
        let before = load(&dir, "before.receipt.json")?;
        let after = load(&dir, "after.receipt.json")?;
        approval.verify_edit(&repo, &before, &after)?;
        let old = scan::findings(&dir, &approval, &before, false)?;
        let new = scan::findings(&dir, &approval, &after, true)?;
        let report = Self {
            approval,
            before,
            after,
            cleared: old.difference(&new).cloned().collect(),
            introduced: new.difference(&old).cloned().collect(),
            residual: new.intersection(&old).cloned().collect(),
        };
        report.check_policy()?;
        Ok(report)
    }

    fn check_policy(&self) -> Result<(), Failure> {
        if !self.approval.targets.is_subset(&self.cleared) {
            return Err(invalid(
                "targeted runtime findings persist or were absent from the baseline",
            ));
        }
        if self.introduced != self.approval.allow_introduced
            || self.residual != self.approval.allow_residual
        {
            return Err(invalid(
                "residual or introduced runtime findings differ from operator approval",
            ));
        }
        Ok(())
    }

    fn bytes(&self) -> Result<Vec<u8>, Failure> {
        let mut bytes =
            serde_json::to_vec_pretty(self).map_err(|_| invalid("cannot encode runtime report"))?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    // Only the Azure adapter can consume this transient delivery object. It
    // always applies the patch to committed bytes, never trusting embedded edits.
    fn delivery(&self) -> Prepared {
        let file = FileEvidence {
            before: self.before.dockerfile_sha256.clone(),
            after: self.after.dockerfile_sha256.clone(),
            content: None,
        };
        Prepared {
            runtime: true,
            security: None,
            files: BTreeMap::from([(PathBuf::from("Dockerfile"), file)]),
            schema_version: 1,
            base_revision: self.approval.base_revision.clone(),
            patch_sha256: self.approval.patch_sha256.clone(),
            resolver_image: self.after.image.clone(),
            update_group: None,
            updates: Vec::new(),
        }
    }

    fn description(&self, digest: &str) -> String {
        let a = &self.approval;
        let mut text = format!(
            "## Dockerfile runtime verification\n\n`{}` → `{}`\n\nBoth operator smoke checks passed on `{}`. Trivy `{}` scanned OS packages. The operator approved the exact residual and introduced findings.\n\n",
            a.from, a.to, a.snapshot.platform, a.snapshot.scanner_version
        );
        for (label, items) in [
            ("Targeted and cleared", &a.targets),
            ("Cleared", &self.cleared),
            ("Introduced", &self.introduced),
            ("Residual", &self.residual),
        ] {
            let examples = items
                .iter()
                .take(2)
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = if examples.is_empty() {
                String::new()
            } else {
                format!(" — {examples}")
            };
            text.push_str(&format!("- {label} ({}){suffix}\n", items.len()));
        }
        text.push_str(&format!("\nUp to two examples per category. See the retained runtime report for all findings.\n\n- Before `{}`\n- After `{}`\n- Scanner SHA-256 `{}`\n- Database SHA-256 `{}`\n- Patch SHA-256 `{}`\n- Report SHA-256 `{digest}`",
            self.before.image, self.after.image, a.snapshot.scanner_sha256, a.snapshot.database_sha256, a.patch_sha256));
        text
    }
}

pub(super) fn run(args: Args) -> Result<(), Failure> {
    let report = Report::verify(&args.path, &args.runtime_evidence, &args.patch)?;
    delivery_files::apply(&args.path, &report.delivery(), &args.patch)?;
    io::stdout()
        .lock()
        .write_all(&report.bytes()?)
        .map_err(|_| invalid("cannot write runtime report"))
}

pub(super) fn render(
    repo: &Path,
    dir: &Path,
    args: &pr_context::Args,
) -> Result<(Prepared, String, String), Failure> {
    if args.template.is_some() || args.review_note.is_some() {
        return Err(invalid(
            "runtime drafts require the verified runtime description",
        ));
    }
    let report = Report::verify(repo, dir, &args.patch)?;
    let bytes = report.bytes()?;
    if bytes != read(&args.report, 2 * 1024 * 1024)? {
        return Err(invalid("runtime report differs from replayed evidence"));
    }
    Ok((
        report.delivery(),
        "fix(deps): remediate Dockerfile runtime findings".into(),
        report.description(&digest_bytes(&bytes)),
    ))
}
