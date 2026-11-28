//! One bounded, report-only monitoring run for a scheduler target.
use super::{Failure, Format, plan};
use clap::Args as ClapArgs;
use serde::Serialize;
use std::{
    io::{self, Write},
    path::PathBuf,
};

#[derive(ClapArgs)]
pub(super) struct Args {
    #[command(flatten)]
    options: plan::Options,
    /// Repository identifier supplied by the invoking scheduler.
    #[arg(long, value_parser = target_name)]
    target: String,
    /// Maximum distinct registry packages evaluated during this run.
    #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u16).range(1..=256))]
    max_registry_packages: u16,
}

fn target_name(value: &str) -> Result<String, String> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
    {
        return Err("use a repository ID or owner/name".into());
    }
    Ok(value.to_owned())
}

pub(super) fn run(args: Args, config_path: Option<PathBuf>) -> Result<(), Failure> {
    let target = args.target;
    let outcome = plan::execute(
        args.options,
        config_path,
        Format::Json,
        Some((&target, args.max_registry_packages)),
    );
    match outcome {
        Ok(complete) => plan::finish(complete),
        Err(error) => {
            if error.code != 1 {
                let summary = serde_json::json!({"schema_version":1, "mode":"report_only",
                    "target":target,"status":"failed","exit_code":error.code});
                let mut out = io::stdout().lock();
                serde_json::to_writer(&mut out, &summary)
                    .map_err(|_| Failure::new(1, "cannot write monitoring summary"))?;
                writeln!(out).map_err(|_| Failure::new(1, "cannot write monitoring summary"))?;
            }
            Err(error)
        }
    }
}

#[derive(Serialize)]
pub(super) struct Summary<'a, T: Serialize> {
    pub schema_version: u32,
    pub mode: &'static str,
    pub target: &'a str,
    pub status: &'static str,
    pub evaluated_at: String,
    pub registry_packages: usize,
    pub max_registry_packages: u16,
    pub manifests: usize,
    pub lockfiles: usize,
    pub excluded_ecosystems: &'a [upkeep_core::Ecosystem],
    pub candidates: usize,
    pub proposals: usize,
    pub plan: T,
}

pub(super) fn status(complete: bool, candidates: usize) -> &'static str {
    match (complete, candidates) {
        (false, _) => "partial",
        (true, 0) => "no_updates",
        (true, _) => "updates_available",
    }
}
