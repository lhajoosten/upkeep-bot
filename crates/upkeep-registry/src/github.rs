//! Offline joins against trusted GitHub release evidence.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod collect;
pub use collect::{CollectError, collect};

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
}

/// A reusable, bounded cache of evidence from the approved public sources.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    schema_version: u8,
    sources: BTreeMap<String, Evidence>,
    unavailable: Vec<String>,
    rate_limited: bool,
}

fn legacy(bytes: &[u8]) -> bool {
    bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[')
}

impl Snapshot {
    /// Partial evidence can still be replayed and used to resume collection.
    pub fn complete(&self) -> bool {
        self.unavailable.is_empty()
    }

    fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        use serde::de::Error;
        let snapshot: Self = serde_json::from_slice(bytes)?;
        if snapshot.schema_version != 1
            || snapshot.unavailable.len() > collect::MAX_SOURCES
            || snapshot.sources.len() > collect::MAX_SOURCES
            || !snapshot
                .sources
                .iter()
                .all(|(path, evidence)| evidence.valid(path))
        {
            return Err(serde_json::Error::custom("invalid GitHub evidence"));
        }
        Ok(snapshot)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    // Only changelogs carry a commit. Tags are linked to GitHub's published release.
    commit: Option<String>,
    entries: Vec<String>,
    rejected: usize,
}

impl Evidence {
    fn valid(&self, path: &str) -> bool {
        let valid_source = match &self.commit {
            None => valid_repo(path) && self.entries.len() <= 100,
            Some(sha) => {
                changelog_path(path).is_some() && valid_sha(sha) && self.entries.len() <= 512
            }
        };
        valid_source && self.entries.iter().all(|s| valid_tag(s))
    }
}

/// Published stable releases and exact changelog headings, indexed by source.
#[derive(Debug, Default)]
pub struct Releases {
    tags: BTreeSet<String>,
    changes: BTreeMap<String, Evidence>,
}

impl Releases {
    /// Decode a runner-provided legacy array or collected snapshot. The caller bounds its size.
    pub fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        if legacy(bytes) {
            let releases: Vec<Release> = serde_json::from_slice(bytes)?;
            let tags = releases
                .into_iter()
                .filter(|r| !r.draft && !r.prerelease)
                .filter(|r| {
                    r.html_url
                        .rsplit_once("/releases/tag/")
                        .is_some_and(|(_, tag)| tag == r.tag_name)
                })
                .map(|r| r.html_url)
                .collect();
            return Ok(Self {
                tags,
                ..Self::default()
            });
        }
        let mut index = Self::default();
        for (path, evidence) in Snapshot::parse(bytes)?.sources {
            if evidence.commit.is_some() {
                index.changes.insert(path, evidence);
            } else {
                index
                    .tags
                    .extend(evidence.entries.iter().map(|tag| release_url(&path, tag)));
            }
        }
        Ok(index)
    }

    /// Require exactly one matching tag. A workspace member must be named explicitly.
    pub(crate) fn lookup(
        &self,
        repository: &str,
        package: &str,
        version: &str,
        directory: Option<&serde_json::Value>,
    ) -> Option<String> {
        if self.tags.is_empty() && self.changes.is_empty() {
            return None;
        }
        let repo = repository
            .strip_prefix("https://github.com/")?
            .trim_end_matches('/');
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        if !valid_repo(repo) || !valid_package(package) || !stable(version) {
            return None;
        }
        let mut tags = vec![format!("{package}@{version}")];
        if directory.is_none() {
            tags.extend([version.to_owned(), format!("v{version}")]);
        }
        let mut matches = tags
            .iter()
            .map(|tag| release_url(repo, tag))
            .filter(|url| self.tags.contains(url));
        if let Some(url) = matches.next() {
            return matches.next().is_none().then_some(url);
        }
        self.changelog(repo, directory, &tags)
    }

    fn changelog(
        &self,
        repo: &str,
        directory: Option<&serde_json::Value>,
        tags: &[String],
    ) -> Option<String> {
        let file = match directory {
            Some(dir) => format!("{}/CHANGELOG.md", dir.as_str()?),
            None => "CHANGELOG.md".into(),
        };
        let evidence = self.changes.get(&format!("{repo}/{file}"))?;
        let commit = evidence.commit.as_ref()?;
        // Never follow an embedded Markdown link. Pin the exact file we inspected.
        (evidence
            .entries
            .iter()
            .filter(|tag| tags.contains(tag))
            .count()
            == 1)
            .then(|| format!("https://github.com/{repo}/blob/{commit}/{file}"))
    }
}

fn release_url(repo: &str, tag: &str) -> String {
    format!("https://github.com/{repo}/releases/tag/{tag}")
}

fn valid_part(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn valid_package(name: &str) -> bool {
    match name.strip_prefix('@').and_then(|s| s.split_once('/')) {
        Some((scope, package)) => valid_part(scope) && valid_part(package),
        None => valid_part(name),
    }
}

fn valid_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_repo(repo: &str) -> bool {
    repo.len() <= 140
        && repo
            .split_once('/')
            .is_some_and(|(owner, name)| valid_part(owner) && valid_part(name))
}

fn changelog_path(path: &str) -> Option<(&str, &str)> {
    let (owner, rest) = path.split_once('/')?;
    let (name, file) = rest.split_once('/')?;
    let repo = &path[..owner.len() + 1 + name.len()];
    (path.len() <= 512
        && valid_repo(repo)
        && file.split('/').all(valid_part)
        && file.rsplit('/').next() == Some("CHANGELOG.md"))
    .then_some((repo, file))
}

fn stable(s: &str) -> bool {
    s.len() <= 128
        && semver::Version::parse(s).is_ok_and(|v| v.pre.is_empty() && v.build.is_empty())
}

fn valid_tag(tag: &str) -> bool {
    match tag.rsplit_once('@') {
        Some((package, version)) => {
            package.len() <= 214 && valid_package(package) && stable(version)
        }
        None => stable(tag.strip_prefix('v').unwrap_or(tag)),
    }
}
