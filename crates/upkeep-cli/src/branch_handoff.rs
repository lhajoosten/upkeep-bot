//! Optional two-step handoff for create-only publishers. The private runner
//! directory is the trust boundary. A digest binds inputs, it is not a signature.
use crate::{Failure, digest_bytes, pr_context};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
#[group(id = "BranchHandoff")]
pub(super) struct Args {
    /// Publish only a new source branch and save its receipt to a fresh protected file.
    #[arg(long, conflicts_with = "resume_branch")]
    stage_branch: Option<PathBuf>,
    /// Submit the draft from a protected branch receipt without writing any Git refs.
    #[arg(long)]
    resume_branch: Option<PathBuf>,
    /// Protected JSON output of the last successful publication for this logical update.
    #[arg(long)]
    pub prior_publication: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    fingerprint: String,
    head: String,
}

pub(super) enum Handoff {
    Direct,
    Stage(File, PathBuf, String),
    Resume(PathBuf, String),
}

fn sent(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".sent");
    name.into()
}

// A file sync alone does not make its newly created directory entry durable.
// Never report a staged receipt or submit a draft until both syncs succeed.
fn persist(file: &File, path: &Path) -> std::io::Result<()> {
    file.sync_all()?;
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    File::open(directory)?.sync_all()
}

fn fingerprint(
    prior: Option<&crate::review::Review>,
    inputs: impl serde::Serialize,
) -> Result<String, Failure> {
    let serialized = match prior {
        Some(review) => serde_json::to_vec(&(review, &inputs)),
        None => serde_json::to_vec(&inputs),
    };
    Ok(digest_bytes(&serialized.map_err(|_| {
        Failure::new(5, "invalid branch handoff inputs")
    })?))
}

impl Args {
    pub(super) fn require_external(&self, root: &Path) -> Result<(), Failure> {
        let directory = if let Some(path) = &self.stage_branch {
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
        } else if let Some(path) = &self.resume_branch {
            path
        } else {
            return Ok(());
        };
        let invalid = || {
            Failure::new(
                5,
                "pin receipts require a protected path outside the checkout",
            )
        };
        if directory
            .canonicalize()
            .map_err(|_| invalid())?
            .starts_with(root.canonicalize().map_err(|_| invalid())?)
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn check(&self, publish: bool) -> Result<(), Failure> {
        let requested = self.stage_branch.is_some() || self.resume_branch.is_some();
        if requested && !cfg!(unix) {
            return Err(Failure::new(
                5,
                "branch handoff requires Unix directory synchronization",
            ));
        }
        if (requested || self.prior_publication.is_some()) && !publish {
            return Err(Failure::new(5, "branch handoff requires publication"));
        }
        Ok(())
    }

    pub(super) fn prepare(
        &self,
        prior: Option<&crate::review::Review>,
        inputs: impl serde::Serialize,
    ) -> Result<Handoff, Failure> {
        let fingerprint = fingerprint(prior, inputs)?;
        if let Some(path) = &self.resume_branch {
            let receipt: Receipt = serde_json::from_slice(&pr_context::read(path, 1024)?)
                .map_err(|_| Failure::new(5, "invalid branch receipt"))?;
            if receipt.fingerprint != fingerprint
                || receipt.head.len() != 40
                || !receipt.head.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(Failure::new(5, "branch receipt differs from candidate"));
            }
            return Ok(Handoff::Resume(sent(path), receipt.head));
        }
        if let Some(path) = &self.stage_branch {
            if sent(path).try_exists().unwrap_or(true) {
                return Err(Failure::new(5, "branch receipt already claimed"));
            }
            let file = File::create_new(path)
                .map_err(|_| Failure::new(5, "branch receipt requires a fresh protected file"))?;
            return Ok(Handoff::Stage(file, path.clone(), fingerprint));
        }
        Ok(Handoff::Direct)
    }
}

impl Handoff {
    pub(super) fn head(&self) -> Option<&str> {
        match self {
            Self::Resume(_, head) => Some(head),
            _ => None,
        }
    }

    pub(super) fn record(&self, head: &str) -> Result<Option<Value>, Failure> {
        let Self::Stage(file, path, fingerprint) = self else {
            return Ok(None);
        };
        let receipt = json!({"fingerprint":fingerprint,"head":head});
        let mut writer = file;
        writer
            .write_all(receipt.to_string().as_bytes())
            .and_then(|_| persist(file, path))
            .map_err(|_| Failure::new(5, "branch created but receipt persistence failed"))?;
        Ok(Some(json!({"outcome":"staged","source_head":head})))
    }

    // Never let an eventually consistent empty review list grant a second POST.
    // Once claimed, even an uncertain response needs operator investigation.
    pub(super) fn claim(&self) -> Result<(), Failure> {
        if let Self::Resume(path, _) = self {
            File::create_new(path)
                .and_then(|file| persist(&file, path))
                .map_err(|_| {
                    Failure::new(5, "cannot claim branch receipt; check prior submission")
                })?;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn lost_receipt_directory_cannot_report_success() -> std::io::Result<()> {
        let root = tempfile::tempdir()?;
        let directory = root.path().join("protected");
        std::fs::create_dir(&directory)?;
        let path = directory.join("receipt");
        let file = File::create_new(&path)?;
        let staged = Handoff::Stage(file, path, "candidate".into());
        // The open file remains writable despite losing the original path.
        std::fs::rename(directory, root.path().join("moved"))?;
        assert!(staged.record(&"a".repeat(40)).is_err());
        Ok(())
    }

    #[test]
    fn competing_resumes_can_claim_only_once() -> std::io::Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("receipt.sent");
        let handoff = Handoff::Resume(path.clone(), "a".repeat(40));
        let wins = std::thread::scope(|scope| {
            let other = scope.spawn(|| handoff.claim().is_ok());
            let here = handoff.claim().is_ok();
            (here, other.join())
        });
        assert!(matches!(wins, (true, Ok(false)) | (false, Ok(true))));
        assert!(path.is_file());
        assert!(handoff.claim().is_err());
        Ok(())
    }
}
