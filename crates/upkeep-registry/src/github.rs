//! Offline joins against trusted GitHub release evidence.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod collect;
mod links;
pub use collect::{CollectError, collect};
pub use links::Candidate;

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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lines: Vec<u32>,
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
        valid_source && self.valid_lines() && self.entries.iter().all(|s| valid_tag(s))
    }

    fn valid_lines(&self) -> bool {
        self.lines.is_empty()
            || (self.commit.is_some()
                && self.lines.len() == self.entries.len()
                && self.lines.iter().all(|line| (1..=MAX_LINE).contains(line))
                && self.lines.windows(2).all(|pair| pair[0] < pair[1]))
    }
}

/// Published stable releases and exact changelog headings, indexed by source.
#[derive(Debug, Default)]
pub struct Releases {
    tags: BTreeSet<String>,
    changes: BTreeMap<String, Evidence>,
    alternatives: bool,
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

    /// Also retain links for optional disambiguation when no unique default exists.
    pub fn enable_alternatives(&mut self) {
        self.alternatives = true;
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

const MAX_LINE: u32 = 2 * 1024 * 1024;
const CHANGELOGS: [&str; 4] = ["CHANGELOG.md", "HISTORY.md", "History.md", "changelog.md"];

pub(crate) fn anchored_link(link: &str) -> bool {
    let Some((base, line)) = link.split_once("#L") else {
        return false;
    };
    let Some(path) = base.strip_prefix("https://github.com/") else {
        return false;
    };
    let [owner, name, "blob", commit, file] = path.splitn(5, '/').collect::<Vec<_>>()[..] else {
        return false;
    };
    valid_sha(commit)
        && changelog_path(&format!("{owner}/{name}/{file}")).is_some()
        && line
            .parse::<u32>()
            .is_ok_and(|n| n <= MAX_LINE && n > 0 && n.to_string() == line)
}

fn changelog_path(path: &str) -> Option<(&str, &str)> {
    let (owner, rest) = path.split_once('/')?;
    let (name, file) = rest.split_once('/')?;
    let repo = &path[..owner.len() + 1 + name.len()];
    (path.len() <= 512
        && valid_repo(repo)
        && file.split('/').all(valid_part)
        && CHANGELOGS.contains(&file.rsplit('/').next()?))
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_pinned_changelog_can_carry_a_numeric_line() {
        let commit = "f".repeat(40);
        let url = format!("https://github.com/acme/blob/blob/{commit}/src/History.md#L88");
        assert_eq!(crate::review_link(&url), Some(url.clone()));
        assert!(crate::source_link(Some(&url)).is_none());
        for invalid in [
            url.replace(&commit, "HEAD"),
            url.replace("History", "README"),
            url.replace("/src/", "/../"),
            url.replace("github.com", "user@github.com"),
            url.replace("github.com", "github.com.bad"),
            url.replace("#L", "?q#L"),
            url.replace("88", "0"),
            url.replace("88", "+1"),
            url.replace("88", "08"),
            url.replace("88", "88#L9"),
        ] {
            assert_eq!(crate::review_link(&invalid), None);
        }
    }

    #[test]
    fn positions_require_an_ordered_line_per_heading() {
        let mut file = Evidence {
            commit: Some("f".repeat(40)),
            entries: vec!["1.2.3".into(), "1.2.2".into()],
            lines: vec![4, 7],
            rejected: 0,
        };
        assert!(file.valid_lines());
        for lines in [
            vec![0, 7],
            vec![8, 7],
            vec![4, 4],
            vec![7],
            vec![4, MAX_LINE + 1],
        ] {
            file.lines = lines;
            assert!(!file.valid_lines());
        }
    }
}
