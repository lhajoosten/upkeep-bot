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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    fingerprint: String,
    head: String,
}

pub(super) enum Handoff {
    Direct,
    Stage(File, String),
    Resume(PathBuf, String),
}

fn sent(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".sent");
    name.into()
}

impl Args {
    pub(super) fn check(&self, publish: bool) -> Result<(), Failure> {
        if !publish && (self.stage_branch.is_some() || self.resume_branch.is_some()) {
            return Err(Failure::new(5, "branch handoff requires publication"));
        }
        Ok(())
    }

    pub(super) fn prepare(&self, inputs: impl serde::Serialize) -> Result<Handoff, Failure> {
        let fingerprint = digest_bytes(
            &serde_json::to_vec(&inputs)
                .map_err(|_| Failure::new(5, "invalid branch handoff inputs"))?,
        );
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
            return Ok(Handoff::Stage(file, fingerprint));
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
        let Self::Stage(file, fingerprint) = self else {
            return Ok(None);
        };
        let receipt = json!({"fingerprint":fingerprint,"head":head});
        let mut writer = file;
        writer
            .write_all(receipt.to_string().as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| Failure::new(5, "branch created but receipt persistence failed"))?;
        Ok(Some(json!({"outcome":"staged","source_head":head})))
    }

    // Never let an eventually consistent empty review list grant a second POST.
    // Once claimed, even an uncertain response needs operator investigation.
    pub(super) fn claim(&self) -> Result<(), Failure> {
        if let Self::Resume(path, _) = self {
            File::create_new(path)
                .and_then(|file| file.sync_all())
                .map_err(|_| {
                    Failure::new(5, "cannot claim branch receipt; check prior submission")
                })?;
        }
        Ok(())
    }
}
