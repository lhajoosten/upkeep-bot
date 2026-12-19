//! Compose discovery, registry evidence and constraint selection.
mod links;
use super::{Failure, Format, advisories, config_snapshot};
use clap::Args as ClapArgs;
use jiff::Timestamp;
use node_semver::{Range, Version as NpmVersion};
use pep508_rs::pep440_rs::{Version as PythonVersion, VersionSpecifiers};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    path::PathBuf,
};
use upkeep_config::{Action, Config, PackageException, Policy};
use upkeep_core::{
    Dependency, Ecosystem, Inventory, ResolvedPackage,
    planning::{UpdateKind, npm_update, python_update},
};
use upkeep_registry::{
    age::{ReleaseAge, assess},
    npm, pypi,
};

#[derive(ClapArgs)]
pub(super) struct Args {
    #[command(flatten)]
    options: Options,
    /// Render for interactive review or machine consumption.
    #[arg(long, value_enum, default_value = "human")]
    format: Format,
}

#[derive(ClapArgs)]
pub(super) struct Options {
    /// Repository root to scan.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Runner-owned JSON feed policy outside the repository.
    #[arg(long)]
    feed_policy: Option<PathBuf>,
    /// Trusted GitHub release evidence snapshot for offline public npm release links.
    #[arg(long)]
    github_releases: Option<PathBuf>,
    #[command(flatten)]
    links: links::LinkOptions,
    /// Read a JSON catalog from stdin, keyed by ecosystem then package.
    #[arg(long)]
    stdin: bool,
    /// Plan only updates to versions explicitly reported fixed by a Trivy filesystem scan.
    #[arg(long)]
    trivy_report: Option<PathBuf>,
    /// Include only these manifest groups (repeatable).
    #[arg(long)]
    group: Vec<String>,
    /// Permit prerelease candidates subject to ecosystem range semantics.
    #[arg(long)]
    prereleases: bool,
    /// Minimum age of each available distribution in elapsed days.
    #[arg(long, default_value_t = 0)]
    minimum_days: u32,
    /// Evaluate releases at this instant.
    #[arg(long)]
    as_of: Option<Timestamp>,
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct MatchedRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    advisory: Option<String>,
    id: String,
    reason: String,
    expires: Option<String>,
    active: bool,
}

impl MatchedRule {
    pub(super) fn new(r: &PackageException, now: Timestamp) -> Self {
        Self {
            id: r.id.clone(),
            reason: r.reason.clone(),
            expires: r.expires.map(|t| t.to_string()),
            active: r.expires.is_none_or(|end| now < end),
            advisory: r.advisory().map(str::to_owned),
        }
    }
}
struct SelectionPolicy<'a> {
    actions: Policy,
    rules: Vec<&'a PackageException>,
}

impl SelectionPolicy<'_> {
    fn matches(
        &self,
        now: Timestamp,
        ids: Option<&advisories::AdvisoryIds>,
        restricts: impl Fn(&PackageException) -> bool,
    ) -> Vec<MatchedRule> {
        self.rules
            .iter()
            .filter(|r| {
                restricts(r)
                    || r.advisory()
                        .is_some_and(|id| ids.is_some_and(|ids| ids.contains_key(id)))
            })
            .map(|r| MatchedRule::new(r, now))
            .collect()
    }
}

#[derive(Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Decision {
    UpdateCandidate {
        #[serde(skip_serializing_if = "Vec::is_empty")]
        exceptions: Vec<MatchedRule>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        reported_fix_for: Vec<String>,
        #[serde(skip)]
        severity_counts: [usize; 5],
        footprint: Footprint,
        target: String,
        category: UpdateKind,
        release_notes: Option<String>,
        policy: Action,
        baseline: String,
    },
    RetainPin,
    NotInstalled,
    MissingBaseline {
        candidate: Option<String>,
    },
    NoEligibleRelease,
    Incomplete {
        reason: String,
    },
}

#[derive(Serialize, Copy, Clone, Debug)]
#[serde(rename_all = "snake_case")]
enum Footprint {
    ManifestAndLockfile,
    LockfileOnly,
}

#[derive(Serialize)]
struct Resolution<'a> {
    #[serde(serialize_with = "upkeep_core::portable_path::path")]
    lockfile: &'a std::path::Path,
    location: &'a str,
    version: &'a str,
}

#[derive(Serialize)]
struct Entry<'a> {
    declaration: &'a Dependency,
    feed: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    npm_evidence: Option<NpmEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    python_evidence: Option<super::feeds::PythonEvidence>,
    resolution: Option<Resolution<'a>>,
    matched_groups: Vec<&'a str>,
    #[serde(flatten)]
    decision: Decision,
}

#[derive(Serialize)]
struct NpmEvidence {
    endpoint_sha256: String,
    publication_sha256: String,
}

type Catalog = BTreeMap<String, BTreeMap<String, serde_json::Value>>;

fn catalog() -> Result<Catalog, Failure> {
    const LIMIT: usize = 32 * 1024 * 1024;
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::new(4, "cannot read registry catalog"))?;
    if bytes.len() > LIMIT {
        return Err(Failure::new(4, "registry catalog exceeds 32 MiB"));
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure::new(4, "invalid registry catalog"))
}

enum Releases {
    Python(
        Vec<pypi::PythonRelease>,
        Option<super::feeds::PythonEvidence>,
    ),
    Npm(Vec<npm::NpmRelease>, Option<(String, Vec<u8>)>),
}

fn manager_name(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::Python => "python",
        Ecosystem::Npm => "npm",
        Ecosystem::Cargo => "cargo",
    }
}

fn catalog_body(
    catalog: &Catalog,
    feed: &str,
    ecosystem: Ecosystem,
    name: &str,
) -> Result<Vec<u8>, Failure> {
    let key = match ecosystem {
        Ecosystem::Python => "pypi",
        Ecosystem::Cargo => "crates-io",
        Ecosystem::Npm => "npm",
    };
    let catalog_key = if feed == "public" {
        key.to_owned()
    } else {
        format!("{feed}:{key}")
    };
    let value = catalog
        .get(&catalog_key)
        .and_then(|group| group.get(name))
        .ok_or_else(|| Failure::new(4, format!("registry catalog lacks {key} package {name}")))?;
    serde_json::to_vec(value).map_err(|_| Failure::new(4, "invalid registry catalog entry"))
}

type RegistryInput = (Vec<u8>, Option<String>);
fn registry_input(
    ecosystem: Ecosystem,
    name: &str,
    catalog: Option<&Catalog>,
    feed: &str,
    policy: &super::feeds::Feeds,
) -> Result<RegistryInput, Failure> {
    if ecosystem == Ecosystem::Cargo {
        return Err(Failure::new(
            4,
            "use the dedicated Cargo inventory and preparation commands",
        ));
    }
    let body = if let Some(catalog) = catalog {
        catalog_body(catalog, feed, ecosystem, name)?
    } else {
        policy.fetch(feed, manager_name(ecosystem), name)?
    };
    let evidence = if ecosystem == Ecosystem::Npm && catalog.is_none() {
        Some(super::digest(&policy.npm_endpoint(feed)?))
    } else {
        None
    };
    Ok((body, evidence))
}

fn releases(
    ecosystem: Ecosystem,
    name: &str,
    catalog: Option<&Catalog>,
    (feed, policy): (&str, &super::feeds::Feeds),
    github: &upkeep_registry::github::Releases,
) -> Result<Releases, Failure> {
    let (body, evidence) = registry_input(ecosystem, name, catalog, feed, policy)?;
    match ecosystem {
        Ecosystem::Python => (if policy.python_simple(feed)? {
            pypi::parse_simple_releases(name, &body, false)
        } else {
            pypi::parse_releases(name, &body)
        })
        .map(|mut releases| {
            if feed != "public" {
                for release in &mut releases {
                    release.release_notes = None;
                    release.source = None;
                }
            }
            let evidence = if catalog.is_none() {
                policy.python_route(feed).ok().map(|(_, route_sha256)| {
                    super::feeds::PythonEvidence {
                        route_sha256,
                        metadata_sha256: super::digest_bytes(&body),
                    }
                })
            } else {
                None
            };
            Releases::Python(releases, evidence)
        })
        .map_err(|e| Failure::new(4, e.to_string())),
        Ecosystem::Npm => (if feed == "public" {
            npm::parse_with_releases(name, &body, github)
        } else {
            npm::parse_releases(name, &body)
        })
        .map(|mut releases| {
            if feed != "public" {
                for release in &mut releases {
                    release.release_notes = None;
                    release.source = None;
                }
            }
            Releases::Npm(releases, evidence.map(|endpoint| (endpoint, body)))
        })
        .map_err(|e| Failure::new(4, e.to_string())),
        Ecosystem::Cargo => Err(Failure::new(4, "use dedicated Cargo release inspection")),
    }
}

fn reported_fixes(
    advisories: Option<&advisories::AdvisoryIds>,
    exceptions: &[MatchedRule],
) -> (Vec<String>, [usize; 5]) {
    let mut severity_counts = [0; 5];
    let mut reported_fix_for = Vec::new();
    for (id, severity) in advisories.into_iter().flatten() {
        if !exceptions
            .iter()
            .any(|r| r.active && r.advisory.as_ref() == Some(id))
        {
            reported_fix_for.push(id.clone());
            severity_counts[*severity as usize] += 1;
        }
    }
    (reported_fix_for, severity_counts)
}

fn candidate_action(
    policy: Policy,
    category: UpdateKind,
    exceptions: &[MatchedRule],
    all_deferred: bool,
) -> Action {
    if all_deferred || exceptions.iter().any(|r| r.active && r.advisory.is_none()) {
        return Action::Skip;
    }
    match category {
        UpdateKind::Major => policy.major,
        UpdateKind::Minor => policy.minor,
        UpdateKind::Patch => policy.patch,
        _ => policy.other,
    }
}

fn decisions<'a, V: Ord + std::fmt::Display + 'a>(
    (pin, baseline_spelling, footprint): (Option<&V>, Option<&str>, Footprint),
    candidates: impl Iterator<
        Item = (
            &'a V,
            &'a str,
            Option<&'a str>,
            Option<&'a advisories::AdvisoryIds>,
        ),
    >,
    policy: Policy,
    classify: impl Fn(&V, &V) -> Option<UpdateKind>,
    exceptions: impl Fn(&V, &str, Option<&advisories::AdvisoryIds>) -> Vec<MatchedRule>,
) -> Vec<Decision> {
    let mut seen = Vec::new();
    let mut results = Vec::new();
    let mut eligible = false;
    for (version, name, notes, advisories) in candidates {
        eligible = true;
        let Some(pin) = pin else {
            return vec![Decision::MissingBaseline {
                candidate: Some(name.to_owned()),
            }];
        };
        let Some(category) = classify(pin, version) else {
            continue;
        };
        let exceptions = exceptions(version, name, advisories);
        let (reported_fix_for, severity_counts) = reported_fixes(advisories, &exceptions);
        let all_deferred = advisories.is_some() && reported_fix_for.is_empty();
        let key = (
            category,
            exceptions
                .iter()
                .filter(|r| r.active)
                .map(|r| r.id.clone())
                .collect::<Vec<_>>(),
        );
        if advisories.is_none() && seen.contains(&key) {
            continue;
        }
        if advisories.is_none() {
            seen.push(key);
        }
        let action = candidate_action(policy, category, &exceptions, all_deferred);
        results.push(Decision::UpdateCandidate {
            exceptions,
            severity_counts,
            footprint,
            reported_fix_for,
            target: name.to_owned(),
            release_notes: notes.map(str::to_owned),
            baseline: baseline_spelling.map_or_else(|| pin.to_string(), str::to_owned),
            category,
            policy: action,
        });
    }
    if pin.is_none() {
        return vec![Decision::MissingBaseline { candidate: None }];
    }
    if results.is_empty() {
        results.push(if eligible {
            Decision::RetainPin
        } else {
            Decision::NoEligibleRelease
        });
    }
    results
}

fn select(
    dep: &Dependency,
    releases: &Releases,
    resolved: Option<&str>,
    fixes: Option<&advisories::Fixes>,
    (args, now, selection): (&Options, Timestamp, &SelectionPolicy),
) -> Result<Vec<Decision>, Failure> {
    let policy = selection.actions;
    let constraint = dep.constraint.as_deref().unwrap_or("");
    let invalid = || Failure::new(4, "cannot interpret discovered version constraint");
    let mut unknown_age = false;
    let mut eligible_age = |age| {
        if age == ReleaseAge::Unknown {
            unknown_age = true;
        }
        age == ReleaseAge::Eligible
    };
    let mut results = match releases {
        Releases::Npm(all, _) => {
            let pin = NpmVersion::parse(constraint.trim_start_matches('=')).ok();
            let range = Range::parse(if constraint.is_empty() {
                "*"
            } else {
                constraint
            })
            .map_err(|_| invalid())?;
            let best = all
                .iter()
                .rev()
                .filter_map(|r| {
                    let ids = match fixes {
                        Some(fixes) => Some(fixes.get(
                            &advisories::version(Ecosystem::Npm, &r.published_version).ok()?,
                        )?),
                        None => None,
                    };
                    Some((r, ids))
                })
                .filter(|(r, _)| {
                    (args.prereleases || policy.prereleases || !r.version.is_prerelease())
                        && (pin.is_some() || r.version.satisfies(&range))
                        && eligible_age(assess([r.published_at.as_deref()], now, args.minimum_days))
                });
            let installed = resolved
                .map(str::parse)
                .transpose()
                .map_err(|_| invalid())?;
            decisions(
                (
                    installed.as_ref().or(pin.as_ref()),
                    resolved.or_else(|| pin.as_ref().map(|_| constraint.trim_start_matches('='))),
                    if pin.is_none() {
                        Footprint::LockfileOnly
                    } else {
                        Footprint::ManifestAndLockfile
                    },
                ),
                best.map(|(r, ids)| {
                    (
                        &r.version,
                        r.published_version.as_str(),
                        r.release_notes.as_deref(),
                        ids,
                    )
                }),
                policy,
                npm_update,
                |version, published, ids| {
                    selection.matches(now, ids, |rule| rule.restricts_npm(version, published))
                },
            )
        }
        Releases::Python(all, _) => {
            let pin = constraint
                .strip_prefix("==")
                .and_then(|s| s.parse::<PythonVersion>().ok());
            let range: VersionSpecifiers = constraint.parse().map_err(|_| invalid())?;
            let best = all
                .iter()
                .rev()
                .filter_map(|r| {
                    let ids = match fixes {
                        Some(fixes) => {
                            Some(fixes.get(&advisories::Version::Python(r.version.clone()))?)
                        }
                        None => None,
                    };
                    Some((r, ids))
                })
                .filter(|(r, _)| {
                    (args.prereleases || policy.prereleases || !r.version.any_prerelease())
                        && (pin.is_some() || range.contains(&r.version))
                        && eligible_age(assess(
                            r.uploads.iter().map(Option::as_deref),
                            now,
                            args.minimum_days,
                        ))
                });
            let installed = resolved
                .map(str::parse)
                .transpose()
                .map_err(|_| invalid())?;
            decisions(
                (
                    installed.as_ref().or(pin.as_ref()),
                    None,
                    if pin.is_none() {
                        Footprint::LockfileOnly
                    } else {
                        Footprint::ManifestAndLockfile
                    },
                ),
                best.map(|(r, ids)| {
                    (
                        &r.version,
                        r.published_version.as_str(),
                        r.release_notes.as_deref(),
                        ids,
                    )
                }),
                policy,
                python_update,
                |version, _, ids| {
                    selection.matches(now, ids, |rule| rule.restricts_python(version))
                },
            )
        }
    };
    if unknown_age {
        results.push(Decision::Incomplete {
            reason: "release age cannot be verified from publication metadata".into(),
        });
    }
    Ok(results)
}

/// Bind previews in Git checkouts to the current commit without invoking hooks or helpers.
pub(super) fn revision(root: &std::path::Path) -> Option<String> {
    let gitdir = root.canonicalize().ok()?.join(".git");
    if !gitdir.exists() {
        return None;
    }
    let output = std::process::Command::new("git")
        .arg("--no-optional-locks")
        .arg("--git-dir")
        .arg(gitdir)
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let id = std::str::from_utf8(&output.stdout).ok()?.trim();
    (matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| id.to_owned())
}

pub(super) fn run(args: Args, config_path: Option<PathBuf>) -> Result<(), Failure> {
    finish(execute(args.options, config_path, args.format, None)?)
}

pub(super) fn finish(complete: bool) -> Result<(), Failure> {
    if complete {
        Ok(())
    } else {
        Err(Failure::new(4, "update plan is incomplete; see report"))
    }
}

struct Plan<'a> {
    entries: Vec<Entry<'a>>,
    registry_packages: usize,
    npm_routes_sha256: Option<String>,
}

struct Planner<'a> {
    args: &'a Options,
    config: &'a Config,
    inventory: &'a Inventory,
    now: Timestamp,
    catalog: Option<Catalog>,
    github: upkeep_registry::github::Releases,
    feed_policy: super::feeds::Feeds,
    limit: Option<u16>,
    registry_packages: usize,
}

fn locked_declarations(inventory: &Inventory) -> BTreeMap<&Dependency, Vec<&ResolvedPackage>> {
    let mut locked = BTreeMap::<_, Vec<_>>::new();
    for record in &inventory.resolved {
        for declaration in &record.declarations {
            locked.entry(declaration).or_default().push(record);
        }
    }
    locked
}

fn grouped_declarations<'a>(
    inventory: &'a Inventory,
    args: &Options,
) -> BTreeMap<(Ecosystem, &'a str), Vec<&'a Dependency>> {
    let mut grouped = BTreeMap::new();
    for dep in &inventory.discovery.dependencies {
        if args.group.is_empty() || args.group.contains(&dep.group) {
            grouped
                .entry((dep.ecosystem, dep.name.as_str()))
                .or_insert_with(Vec::new)
                .push(dep);
        }
    }
    grouped
}

// Preserve inventory diagnostics before considering a feed lookup. A missing
// lockfile still permits a plan from an exact pin.
fn inventory_decision(
    inventory: &Inventory,
    declaration: &Dependency,
    records: &[&ResolvedPackage],
    feed: Option<&str>,
) -> Option<Decision> {
    let owner_error = inventory.diagnostics.iter().find(|d| {
        d.owner == declaration.manifest
            && d.diagnostic.code != upkeep_core::DiagnosticCode::MissingLockfile
    });
    match (records, owner_error) {
        (_, Some(error)) => Some(Decision::Incomplete {
            reason: error.diagnostic.message.clone(),
        }),
        ([_, _, ..], _) => Some(Decision::Incomplete {
            reason: "multiple locked installations match the declaration".into(),
        }),
        ([], None)
            if !inventory
                .diagnostics
                .iter()
                .any(|d| d.owner == declaration.manifest) =>
        {
            Some(Decision::NotInstalled)
        }
        _ if feed.is_none() => Some(Decision::Incomplete {
            reason: "ambiguous feed routing rules".into(),
        }),
        _ => None,
    }
}

fn npm_evidence(
    name: &str,
    releases: Option<&Result<Releases, Failure>>,
    decision: &Decision,
) -> Option<NpmEvidence> {
    let Releases::Npm(_, Some((endpoint, body))) = releases?.as_ref().ok()? else {
        return None;
    };
    let Decision::UpdateCandidate { target, .. } = decision else {
        return None;
    };
    Some(NpmEvidence {
        endpoint_sha256: endpoint.clone(),
        publication_sha256: super::feeds::npm_publication_identity(name, target, body).ok()?,
    })
}

// A recorded catalog can demonstrate a compatible range, but only a
// registry-backed plan can authorize seeding a tarball and its integrity.
fn restrict_leaf(decision: &mut Decision, evidence: Option<&NpmEvidence>, grouped: bool) {
    if let Decision::UpdateCandidate { policy, .. } = decision
        && *policy == Action::Propose
        && (evidence.is_none() || grouped)
    {
        *policy = Action::Report;
    }
}

impl<'a> Planner<'a> {
    fn npm_routes_sha256(&self) -> Option<String> {
        if self.catalog.is_none()
            && (self.config.has_private_feeds("npm")
                || self
                    .inventory
                    .discovery
                    .dependencies
                    .iter()
                    .any(advisories::leaf::selected))
        {
            super::feeds::npm_routes_identity(self.config, &self.feed_policy).ok()
        } else {
            None
        }
    }

    fn lookup(
        &mut self,
        ecosystem: Ecosystem,
        name: &str,
        feed: &str,
    ) -> Result<Releases, Failure> {
        if self
            .limit
            .is_some_and(|limit| self.registry_packages >= usize::from(limit))
        {
            return Err(Failure::new(4, "monitoring registry package limit reached"));
        }
        self.registry_packages += 1;
        releases(
            ecosystem,
            name,
            self.catalog.as_ref(),
            (feed, &self.feed_policy),
            &self.github,
        )
    }

    fn append_declaration(
        &mut self,
        declaration: &'a Dependency,
        records: &[&'a ResolvedPackage],
        fixes: Option<&advisories::Fixes>,
        (releases_for_package, entries): (
            &mut Option<Result<Releases, Failure>>,
            &mut Vec<Entry<'a>>,
        ),
    ) -> Result<(), Failure> {
        let config = self.config;
        let ecosystem = declaration.ecosystem;
        let name = declaration.name.as_str();
        let manager = manager_name(ecosystem);
        let feed = config.feed(manager, name).ok();
        let manifest = declaration
            .manifest
            .iter()
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let policy = SelectionPolicy {
            actions: config.policy(manager, name),
            rules: config.package_exceptions(manager, name, &manifest),
        };
        let record = records.first().copied();
        let decisions = if let Some(decision) =
            inventory_decision(self.inventory, declaration, records, feed)
        {
            vec![decision]
        } else {
            match releases_for_package
                .get_or_insert_with(|| self.lookup(ecosystem, name, feed.unwrap_or("public")))
            {
                Ok(all) => select(
                    declaration,
                    all,
                    record.map(|r| r.version.as_str()),
                    fixes,
                    (self.args, self.now, &policy),
                )?,
                Err(error) => vec![Decision::Incomplete {
                    reason: error.message.clone(),
                }],
            }
        };
        entries.extend(decisions.into_iter().map(|mut decision| {
            let leaf = advisories::leaf::selected(declaration);
            let npm_evidence = if config.has_private_feeds("npm") || leaf {
                npm_evidence(name, releases_for_package.as_ref(), &decision)
            } else {
                None
            };
            let matched_groups = if matches!(
                decision,
                Decision::UpdateCandidate {
                    policy: Action::Propose,
                    ..
                }
            ) {
                config.update_groups(manager, name, &manifest)
            } else {
                Vec::new()
            };
            if leaf {
                restrict_leaf(
                    &mut decision,
                    npm_evidence.as_ref(),
                    !matched_groups.is_empty(),
                );
            }
            Entry {
                declaration,
                feed,
                python_evidence: match releases_for_package.as_ref() {
                    Some(Ok(Releases::Python(_, evidence))) => evidence.clone(),
                    _ => None,
                },
                npm_evidence,
                matched_groups,
                decision,
                resolution: record.filter(|_| records.len() == 1).map(|r| Resolution {
                    lockfile: &r.lockfile,
                    location: &r.location,
                    version: &r.version,
                }),
            }
        }));
        Ok(())
    }
}

fn github_releases(
    path: Option<&std::path::Path>,
) -> Result<upkeep_registry::github::Releases, Failure> {
    let Some(path) = path else {
        return Ok(Default::default());
    };
    let bytes = super::pr_context::read(path, upkeep_registry::MAX_METADATA_BYTES)
        .map_err(|_| Failure::new(4, "cannot read GitHub releases snapshot (8 MiB maximum)"))?;
    upkeep_registry::github::Releases::parse(&bytes)
        .map_err(|_| Failure::new(4, "invalid GitHub releases snapshot"))
}

fn build_plan<'a>(
    (args, config): (&'a Options, &'a Config),
    inventory: &'a Inventory,
    now: Timestamp,
    assessment: Option<&advisories::Assessment>,
    limit: Option<u16>,
) -> Result<Plan<'a>, Failure> {
    let targets = assessment.map(advisories::Assessment::fixes).transpose()?;
    let locked = locked_declarations(inventory);
    let catalog = args.stdin.then(catalog).transpose()?;
    let feed_policy = super::feeds::Feeds::load(args.feed_policy.as_deref(), &args.path)?;
    let mut planner = Planner {
        args,
        config,
        inventory,
        now,
        catalog,
        github: github_releases(args.github_releases.as_deref())?,
        feed_policy,
        limit,
        registry_packages: 0,
    };
    let mut batch = links::Batch::new(&args.links, &mut planner.github);
    let mut entries = Vec::new();
    for deps in grouped_declarations(inventory, args).into_values() {
        // Count each package once, even when the shared lookup failed.
        let start = entries.len();
        let mut releases_for_package = None;
        for declaration in deps {
            let records = locked.get(declaration).map_or(&[][..], Vec::as_slice);

            let fixes = records.iter().find_map(|r| {
                targets
                    .as_ref()?
                    .get(&r.lockfile)?
                    .get(&r.location)
                    .filter(|versions| !versions.is_empty())
            });
            if assessment.is_some_and(|scan| !scan.complete)
                || (targets.is_some() && fixes.is_none())
            {
                continue;
            }

            planner.append_declaration(
                declaration,
                records,
                fixes,
                (&mut releases_for_package, &mut entries),
            )?;
        }
        batch.record(&entries[start..], releases_for_package.as_ref());
    }
    batch.fill(&mut entries, super::foundry::rank);
    entries.sort_by_key(|entry| {
        let rank = match &entry.decision {
            Decision::UpdateCandidate {
                policy,
                severity_counts,
                ..
            } if assessment.is_some() => (*policy == Action::Propose, *severity_counts),
            _ => (false, [0; 5]),
        };
        (std::cmp::Reverse(rank), entry.declaration)
    });

    Ok(Plan {
        entries,
        registry_packages: planner.registry_packages,
        npm_routes_sha256: planner.npm_routes_sha256(),
    })
}

fn is_complete(
    inventory: &Inventory,
    assessment: Option<&advisories::Assessment>,
    entries: &[Entry<'_>],
    monitoring: bool,
) -> bool {
    assessment.is_none_or(|a| a.complete)
        && inventory.discovery.diagnostics.is_empty()
        && inventory
            .diagnostics
            .iter()
            .all(|d| d.diagnostic.code == upkeep_core::DiagnosticCode::MissingLockfile)
        && entries.iter().all(|e| e.matched_groups.len() <= 1)
        && !entries.iter().any(|e| {
            matches!(
                e.decision,
                Decision::Incomplete { .. } | Decision::MissingBaseline { .. }
            )
        })
        && (!monitoring || inventory.complete())
}

#[derive(Serialize)]
struct Report<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    advisory_assessment: Option<&'a advisories::Assessment>,
    schema_version: u32,
    config_fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    npm_routes_sha256: Option<String>,
    base_revision: Option<String>,
    #[serde(serialize_with = "upkeep_core::portable_path::map")]
    input_sha256: &'a BTreeMap<PathBuf, String>,
    #[serde(
        skip_serializing_if = "<[PathBuf]>::is_empty",
        serialize_with = "upkeep_core::portable_path::paths"
    )]
    exclude_paths: &'a [PathBuf],
    complete: bool,
    entries: &'a [Entry<'a>],
    diagnostics: &'a [upkeep_core::Diagnostic],
    inventory_diagnostics: &'a [upkeep_core::InventoryDiagnostic],
}

pub(super) fn execute(
    args: Options,
    config_path: Option<PathBuf>,
    format: Format,
    monitor: Option<(&str, u16)>,
) -> Result<bool, Failure> {
    let optional = config_path.is_none();
    let (config, config_fingerprint) = config_snapshot(
        &config_path.unwrap_or_else(|| args.path.join("upkeep.yaml")),
        optional,
    )?;
    let base_revision = revision(&args.path);
    let mut inventory = upkeep_managers::inventory_with_exclusions(
        &args.path,
        upkeep_managers::ScanOptions {
            python: config.python_enabled(),
            npm: config.npm_enabled(),
        },
        config.exclude_paths(),
    )
    .map_err(|e| Failure::new(4, e.to_string()))?;
    let now = args.as_of.unwrap_or_else(Timestamp::now);
    let mut assessment = args
        .trivy_report
        .as_deref()
        .map(|path| advisories::assess(path, &inventory))
        .transpose()?;
    if let Some(scan) = &mut assessment {
        scan.apply_deferrals(&config, now);
        advisories::leaf::include(&args.path, &mut inventory, scan)?;
    }

    let Plan {
        entries,
        registry_packages,
        npm_routes_sha256,
    } = build_plan(
        (&args, &config),
        &inventory,
        now,
        assessment.as_ref(),
        monitor.map(|(_, limit)| limit),
    )?;
    let complete = is_complete(&inventory, assessment.as_ref(), &entries, monitor.is_some());
    let report = Report {
        advisory_assessment: assessment.as_ref(),
        schema_version: 1,
        config_fingerprint,
        npm_routes_sha256,
        base_revision,
        input_sha256: &inventory.input_sha256,
        exclude_paths: config.exclude_paths(),
        complete,
        entries: &entries,
        diagnostics: &inventory.discovery.diagnostics,
        inventory_diagnostics: &inventory.diagnostics,
    };

    let mut out = io::stdout().lock();
    match format {
        Format::Json => write_json(
            &mut out,
            &report,
            &inventory,
            monitor,
            (now, registry_packages),
        ),
        Format::Human => write_human(&mut out, &report),
    }
    .map_err(|_| Failure::new(1, "cannot write plan"))?;
    Ok(complete)
}

fn write_json(
    out: &mut impl Write,
    report: &Report<'_>,
    inventory: &Inventory,
    monitor: Option<(&str, u16)>,
    (now, registry_packages): (Timestamp, usize),
) -> io::Result<()> {
    let entries = report.entries;
    if let Some((target, limit)) = monitor {
        let candidates = entries
            .iter()
            .filter(|e| matches!(e.decision, Decision::UpdateCandidate { .. }))
            .count();
        let proposals = entries
            .iter()
            .filter(|e| {
                matches!(
                    e.decision,
                    Decision::UpdateCandidate {
                        policy: Action::Propose,
                        ..
                    }
                )
            })
            .count();
        let status = super::monitor::status(report.complete, candidates);
        serde_json::to_writer_pretty(
            &mut *out,
            &super::monitor::Summary {
                schema_version: 1,
                mode: "report_only",
                target,
                status,
                evaluated_at: now.to_string(),
                registry_packages,
                max_registry_packages: limit,
                manifests: inventory.discovery.manifests.len(),
                lockfiles: inventory.lockfiles.len(),
                excluded_ecosystems: &inventory.excluded_ecosystems,
                candidates,
                proposals,
                plan: report,
            },
        )
    } else {
        serde_json::to_writer_pretty(&mut *out, report)
    }?;
    writeln!(out)
}

fn write_human(out: &mut impl Write, report: &Report<'_>) -> io::Result<()> {
    writeln!(
        out,
        "Update plan ({})",
        if report.complete {
            "complete"
        } else {
            "incomplete"
        }
    )?;
    if let Some(scan) = report.advisory_assessment {
        writeln!(
            out,
            "{} scanner findings (report {}). See JSON for all findings and coverage diagnostics.",
            scan.finding_count(),
            scan.report_sha256
        )?;
    }

    for path in report.exclude_paths {
        writeln!(out, "Excluded by configuration: {path:?}")?;
    }
    for entry in report.entries {
        write_entry(out, entry)?;
    }
    for diagnostic in report
        .diagnostics
        .iter()
        .chain(report.inventory_diagnostics.iter().map(|d| &d.diagnostic))
    {
        writeln!(out, "{:?} — {:?}", diagnostic.manifest, diagnostic.message)?;
    }

    Ok(())
}

fn write_entry(out: &mut impl Write, entry: &Entry<'_>) -> io::Result<()> {
    if !entry.matched_groups.is_empty() {
        let label = if entry.matched_groups.len() == 1 {
            "update group"
        } else {
            "ambiguous update groups"
        };
        writeln!(out, "{label} {:?}", entry.matched_groups)?;
    }
    let feed = entry.feed.unwrap_or("ambiguous");

    let detail = decision_detail(out, &entry.decision)?;
    writeln!(
        out,
        "{:?} [{:?}] {:?} (feed {}) — {}",
        entry.declaration.manifest,
        entry.declaration.group,
        entry.declaration.name,
        feed,
        detail.escape_debug()
    )
}

fn decision_detail(out: &mut impl Write, decision: &Decision) -> io::Result<String> {
    Ok(match decision {
        Decision::UpdateCandidate {
            target,
            footprint,
            baseline,
            category,
            policy,
            reported_fix_for,
            exceptions,
            ..
        } => {
            for rule in exceptions {
                writeln!(
                    out,
                    "Exception {} ({}): {}{}",
                    rule.id,
                    if rule.active { "active" } else { "expired" },
                    rule.reason.escape_debug(),
                    rule.expires
                        .as_ref()
                        .map(|date| format!("; expires {date}"))
                        .unwrap_or_default()
                )?;
            }
            if !reported_fix_for.is_empty() {
                writeln!(out, "Reported fix for {}", reported_fix_for.join(", "))?;
            }
            format!("{baseline} -> {target} ({category:?}, {policy:?}, {footprint:?})")
        }
        Decision::NotInstalled => "no active installation for this declaration".into(),
        Decision::RetainPin => "retain pin".into(),
        Decision::MissingBaseline { candidate } => candidate.as_ref().map_or_else(
            || "missing resolution baseline (no eligible candidate)".into(),
            |v| format!("missing resolution baseline (matching candidate {v})"),
        ),
        Decision::NoEligibleRelease => "no eligible release".into(),
        Decision::Incomplete { reason } => reason.clone(),
    })
}
