//! Operator-approved release evidence collection. Never read project metadata here.
use super::Failure;
use std::path::PathBuf;
use upkeep_registry::{MAX_METADATA_BYTES, github};

#[derive(clap::Args)]
pub(super) struct Args {
    /// Approved GitHub OWNER/REPO, repeatable.
    #[arg(long)]
    repository: Vec<String>,
    /// Approved GitHub path to CHANGELOG.md, HISTORY.md, History.md or changelog.md, repeatable.
    #[arg(long)]
    changelog: Vec<String>,
    /// Reuse matching sources from a prior collection outside the target checkout.
    #[arg(long)]
    cache: Option<PathBuf>,
    /// Absolute path to a trusted runner PEM bundle for this collection only.
    #[arg(long, conflicts_with = "offline")]
    ca_bundle: Option<PathBuf>,
    /// Report missing sources without making network requests.
    #[arg(long, requires = "cache")]
    offline: bool,
}

pub(super) fn run(args: Args) -> Result<(), Failure> {
    let cache = args
        .cache
        .as_deref()
        .map(|path| super::pr_context::read(path, MAX_METADATA_BYTES))
        .transpose()?;
    let roots = args
        .ca_bundle
        .as_deref()
        .map(super::tls::trusted_roots)
        .transpose()
        .map_err(|error| Failure::new(4, error))?;
    let snapshot = github::collect(
        &args.repository,
        &args.changelog,
        cache.as_deref(),
        args.offline,
        roots,
    )
    .map_err(|error| Failure::new(4, error.to_string()))?;
    let json = serde_json::to_string(&snapshot)
        .map_err(|_| Failure::new(4, "cannot encode release evidence"))?;
    if json.len() + 1 > MAX_METADATA_BYTES {
        return Err(Failure::new(
            4,
            "release evidence exceeds 8 MiB, request fewer sources",
        ));
    }
    super::output_line(&json)?;
    if !snapshot.complete() {
        return Err(Failure::new(
            4,
            "partial release evidence, inspect unavailable and rate_limited before resuming",
        ));
    }
    Ok(())
}
