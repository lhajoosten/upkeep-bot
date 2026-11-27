//! Registry inspection command.
use super::Failure;
use clap::ValueEnum;
use jiff::Timestamp;
use serde::Serialize;
use std::io::{self, Read, Write};
use upkeep_registry::{
    MAX_METADATA_BYTES,
    age::{ReleaseAge, assess},
    npm, pypi,
};

#[derive(Clone, Copy, ValueEnum)]
enum Registry {
    Npm,
    Pypi,
}

#[derive(clap::Args)]
pub(super) struct Args {
    #[arg(value_enum)]
    registry: Registry,
    /// Requested registry package name.
    package: String,
    /// Read the registry response body from standard input.
    #[arg(long)]
    stdin: bool,
    /// Evaluate publication times at this instant (defaults to now).
    #[arg(long)]
    as_of: Option<Timestamp>,
    /// Required elapsed days since publication of every available distribution.
    #[arg(long, default_value_t = 0)]
    minimum_days: u32,
}

#[derive(Serialize)]
struct Row {
    version: String,
    publication_times: Vec<Option<String>>,
    age: ReleaseAge,
}

pub(super) fn run(args: Args) -> Result<(), Failure> {
    let body = if args.stdin {
        let mut body = Vec::new();
        io::stdin()
            .lock()
            .take(MAX_METADATA_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|_| Failure::new(4, "cannot read registry response"))?;
        body
    } else {
        match args.registry {
            Registry::Npm => upkeep_registry::fetch::npm(&args.package),
            Registry::Pypi => upkeep_registry::fetch::pypi(&args.package),
        }
        .map_err(|error| Failure::new(4, error.to_string()))?
    };
    let now = args.as_of.unwrap_or_else(Timestamp::now);
    let row = |version, publication_times: Vec<Option<String>>| Row {
        age: assess(
            publication_times.iter().map(Option::as_deref),
            now,
            args.minimum_days,
        ),
        version,
        publication_times,
    };
    let rows: Vec<Row> = match args.registry {
        Registry::Npm => npm::parse_releases(&args.package, &body)
            .map_err(|e| Failure::new(4, e.to_string()))?
            .into_iter()
            .map(|r| row(r.published_version, vec![r.published_at]))
            .collect(),
        Registry::Pypi => pypi::parse_releases(&args.package, &body)
            .map_err(|e| Failure::new(4, e.to_string()))?
            .into_iter()
            .map(|r| row(r.published_version, r.uploads))
            .collect(),
    };
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &rows)
        .map_err(|_| Failure::new(1, "cannot write inspection report"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write inspection report"))
}
