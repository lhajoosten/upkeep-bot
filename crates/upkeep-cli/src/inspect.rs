//! Registry inspection command.
use super::Failure;
use clap::ValueEnum;
use jiff::Timestamp;
use serde::Serialize;
use std::{
    io::{self, Read, Write},
    path::PathBuf,
};
use upkeep_registry::{
    MAX_METADATA_BYTES, MAX_NPM_METADATA_BYTES,
    age::{ReleaseAge, assess},
    npm, pypi,
};

#[derive(Clone, Copy, ValueEnum)]
enum Registry {
    Npm,
    Pypi,
    #[value(name = "crates-io")]
    Cargo,
}

#[derive(clap::Args)]
pub(super) struct Args {
    #[arg(value_enum)]
    registry: Registry,
    /// Repository root used for routing configuration.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Runner-owned JSON feed policy outside the repository.
    #[arg(long)]
    feed_policy: Option<PathBuf>,
    /// Requested registry package name.
    package: String,
    /// Read the registry response body from standard input.
    #[arg(long)]
    stdin: bool,
    /// Replay the registry GET against a recording server on 127.0.0.1.
    #[arg(long, conflicts_with = "stdin")]
    replay_port: Option<u16>,
    /// Evaluate publication times at this instant (defaults to now).
    #[arg(long)]
    as_of: Option<Timestamp>,
    /// Required elapsed days since publication of every available distribution.
    #[arg(long, default_value_t = 0)]
    minimum_days: u32,
    /// Select stable public npm/Cargo updates at least seven days old, by baseline.
    #[arg(long)]
    workspace_baseline: Vec<String>,
}

#[derive(Serialize)]
struct Row {
    feed: String,
    version: String,
    publication_times: Vec<Option<String>>,
    age: ReleaseAge,
    availability: &'static str,
    source: Option<std::sync::Arc<str>>,
}

fn baselines(args: &mut Args) -> Result<Vec<semver::Version>, Failure> {
    if args.workspace_baseline.is_empty() {
        return Ok(vec![]);
    }
    if matches!(args.registry, Registry::Pypi) || args.workspace_baseline.len() > 32 {
        return Err(Failure::new(
            4,
            "workspace selection accepts up to 32 npm or Cargo baselines",
        ));
    }
    args.minimum_days = args.minimum_days.max(7);
    args.workspace_baseline
        .iter()
        .map(|s| {
            semver::Version::parse(s)
                .ok()
                .filter(|v| v.pre.is_empty() && v.build.is_empty())
                .ok_or_else(|| Failure::new(4, "invalid workspace baseline"))
        })
        .collect()
}

fn targets(
    rows: &[Row],
    bases: Vec<semver::Version>,
) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut versions: Vec<_> = rows
        .iter()
        .filter(|r| {
            r.age == ReleaseAge::Eligible && r.availability == "available" && r.feed == "public"
        })
        .filter_map(|r| semver::Version::parse(&r.version).ok())
        .collect();
    versions.sort_unstable_by(|a, b| b.cmp(a));
    versions.dedup();
    bases
        .into_iter()
        .map(|base| {
            let selected = versions
                .iter()
                .filter(|v| upkeep_core::planning::compatible_workspace_update(&base, v))
                .map(ToString::to_string)
                .collect();
            (base.to_string(), selected)
        })
        .collect()
}

pub(super) fn run(mut args: Args, config_path: Option<PathBuf>) -> Result<(), Failure> {
    let bases = baselines(&mut args)?;
    let (ecosystem, name) = package_identity(&args)?;
    let config = if ecosystem == "cargo" {
        None
    } else {
        let optional = config_path.is_none();
        Some(
            super::config_snapshot(
                &config_path.unwrap_or_else(|| args.path.join("upkeep.yaml")),
                optional,
            )?
            .0,
        )
    };
    let feed = match &config {
        None => "public",
        Some(config) => config
            .feed(ecosystem, &name)
            .map_err(|e| Failure::new(4, e.to_string()))?,
    };
    let policy = if ecosystem == "cargo" {
        super::feeds::Feeds::default()
    } else {
        super::feeds::Feeds::load(args.feed_policy.as_deref(), &args.path)?
    };
    let body = read_metadata(&args, &policy, feed, ecosystem, &name)?;
    let rows = release_rows(&args, &body, &policy, feed)?;
    write_rows(&rows, bases)
}

fn write_rows(rows: &[Row], bases: Vec<semver::Version>) -> Result<(), Failure> {
    let mut stdout = io::stdout().lock();
    if bases.is_empty() {
        serde_json::to_writer_pretty(&mut stdout, rows)
    } else {
        serde_json::to_writer_pretty(&mut stdout, &targets(rows, bases))
    }
    .map_err(|_| Failure::new(1, "cannot write inspection report"))?;
    writeln!(stdout).map_err(|_| Failure::new(1, "cannot write inspection report"))
}

fn read_stdin_metadata(registry: Registry, feed: &str) -> Result<Vec<u8>, Failure> {
    let limit = if matches!(registry, Registry::Npm) && feed == "public" {
        MAX_NPM_METADATA_BYTES
    } else {
        MAX_METADATA_BYTES
    };
    let mut body = Vec::new();
    io::stdin()
        .lock()
        .take(limit as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| Failure::new(4, "cannot read registry response"))?;
    if body.len() > limit {
        return Err(Failure::new(
            4,
            "registry response exceeds its bounded metadata limit",
        ));
    }
    Ok(body)
}

fn read_metadata(
    args: &Args,
    policy: &super::feeds::Feeds,
    feed: &str,
    ecosystem: &str,
    name: &str,
) -> Result<Vec<u8>, Failure> {
    if args.stdin {
        return read_stdin_metadata(args.registry, feed);
    }
    if args.replay_port.is_none() && ecosystem != "cargo" {
        return policy.fetch(feed, ecosystem, name);
    }
    if args.replay_port.is_some() && feed != "public" {
        return Err(Failure::new(
            4,
            "private feed replay requires an explicit feed policy",
        ));
    }
    use upkeep_registry::fetch::Registry as Endpoint;
    match args.registry {
        Registry::Npm => Endpoint::Npm,
        Registry::Pypi => Endpoint::Pypi,
        Registry::Cargo => Endpoint::Cargo,
    }
    .fetch(&args.package, args.replay_port)
    .map_err(|error| Failure::new(4, error.to_string()))
}
fn release_rows(
    args: &Args,
    body: &[u8],
    policy: &super::feeds::Feeds,
    feed: &str,
) -> Result<Vec<Row>, Failure> {
    let now = args.as_of.unwrap_or_else(Timestamp::now);
    let row = |version, publication_times: Vec<Option<String>>, availability, source| {
        let publication_times: Vec<Option<String>> = publication_times
            .into_iter()
            .map(|raw| {
                raw.and_then(|s| {
                    let timestamp = s.parse::<Timestamp>().ok()?;
                    Some(if feed == "public" {
                        s
                    } else {
                        timestamp.to_string()
                    })
                })
            })
            .collect();
        Row {
            age: assess(
                publication_times.iter().map(Option::as_deref),
                now,
                args.minimum_days,
            ),
            feed: feed.to_owned(),
            version,
            publication_times,
            availability,
            source: if feed == "public" { source } else { None },
        }
    };
    let rows: Vec<Row> = match args.registry {
        Registry::Cargo => upkeep_registry::cargo::parse_releases(&args.package, body)
            .map_err(|e| Failure::new(4, e.to_string()))?
            .into_iter()
            .map(|r| {
                row(
                    r.version.to_string(),
                    vec![r.published_at],
                    if r.yanked { "yanked" } else { "available" },
                    r.source,
                )
            })
            .collect(),
        Registry::Npm => npm::parse_releases(&args.package, body)
            .map_err(|e| Failure::new(4, e.to_string()))?
            .into_iter()
            .map(|r| {
                row(
                    r.published_version,
                    vec![r.published_at],
                    "available",
                    r.source.map(Into::into),
                )
            })
            .collect(),
        Registry::Pypi => (if policy.python_simple(feed)? {
            pypi::parse_simple_releases(&args.package, body, true)
        } else {
            pypi::inspect_releases(&args.package, body)
        })
        .map_err(|e| Failure::new(4, e.to_string()))?
        .into_iter()
        .map(|r| {
            row(
                r.published_version,
                r.uploads,
                if r.yanked {
                    "yanked"
                } else if !r.has_files {
                    "no_files"
                } else {
                    "available"
                },
                r.source,
            )
        })
        .collect(),
    };
    Ok(rows)
}

fn package_identity(args: &Args) -> Result<(&'static str, String), Failure> {
    let ecosystem = match args.registry {
        Registry::Npm => "npm",
        Registry::Pypi => "python",
        Registry::Cargo => "cargo",
    };
    let name = if ecosystem == "python" {
        args.package
            .parse::<pep508_rs::PackageName>()
            .map_err(|_| Failure::new(4, "invalid registry package name"))?
            .to_string()
    } else {
        args.package.clone()
    };
    Ok((ecosystem, name))
}

#[test]
fn private_and_yanked_versions_are_not_workspace_targets() {
    let row = |feed: &str, availability| Row {
        feed: feed.into(),
        version: "1.2.4".into(),
        availability,
        age: ReleaseAge::Eligible,
        source: None,
        publication_times: vec![],
    };
    let rows = [row("restricted", "available"), row("public", "yanked")];
    assert!(targets(&rows, vec![semver::Version::new(1, 2, 3)])["1.2.3"].is_empty());
}
