//! Only Rust constructs links. Serialization exposes closed categories to the
//! optional ranker, never a URL, repository, package, version or path.
use super::{CHANGELOGS, Evidence, Releases, release_url, stable, valid_package, valid_repo};
use serde::Serialize;

/// A validated alternative for a single npm release.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    #[serde(skip)]
    url: String,
    kind: &'static str,
    package_qualified: bool,
    version_prefix: bool,
    anchored: bool,
}

impl Candidate {
    fn new(url: String, kind: &'static str, tag: &str) -> Self {
        Self {
            anchored: url.contains("#L"),
            url,
            kind,
            package_qualified: tag.contains('@'),
            version_prefix: tag.starts_with('v') && !tag.contains('@'),
        }
    }

    /// The URL is available only to the local planner.
    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Releases {
    /// Prefer a unique stable tag, then a unique heading in CHANGELOG.md.
    pub(crate) fn lookup(
        &self,
        repository: &str,
        package: &str,
        version: &str,
        directory: Option<&serde_json::Value>,
        alternatives: &mut Vec<Candidate>,
    ) -> Option<String> {
        let repo = self.match_repository(repository, package, version)?;
        let mut tags = vec![format!("{package}@{version}")];
        if directory.is_none() {
            tags.extend([version.to_owned(), format!("v{version}")]);
        }
        let mut matches = self.release_matches(repo, &tags);
        if let [only] = matches.as_slice() {
            return Some(only.url.clone());
        }
        let folder = match directory {
            Some(dir) => format!("{}/", dir.as_str()?),
            None => String::new(),
        };
        let file = |name| self.file_match(repo, &format!("{folder}{name}"), &tags);
        if matches.is_empty()
            && let Some(primary) = file("CHANGELOG.md")
        {
            return Some(primary.url);
        }
        matches.extend(CHANGELOGS.into_iter().filter_map(file));
        if let [only] = matches.as_slice() {
            return Some(only.url.clone());
        }
        if self.alternatives {
            *alternatives = matches;
        }
        None
    }

    fn match_repository<'a>(
        &self,
        repository: &'a str,
        package: &str,
        version: &str,
    ) -> Option<&'a str> {
        if self.tags.is_empty() && self.changes.is_empty() {
            return None;
        }
        // Treat the legacy git transport spelling as an identity only.
        // Never dial it, expose it as a source link or normalize arbitrary URLs.
        let repo = if let Some(path) = repository.strip_prefix("git://github.com/") {
            path.strip_suffix(".git")?
        } else {
            let path = repository
                .strip_prefix("git+")
                .unwrap_or(repository)
                .strip_prefix("https://github.com/")?
                .trim_end_matches('/');
            path.strip_suffix(".git").unwrap_or(path)
        };
        (valid_repo(repo) && valid_package(package) && stable(version)).then_some(repo)
    }

    fn release_matches(&self, repo: &str, tags: &[String]) -> Vec<Candidate> {
        tags.iter()
            .filter_map(|tag| {
                let url = release_url(repo, tag);
                self.tags
                    .contains(&url)
                    .then(|| Candidate::new(url, "release", tag))
            })
            .collect()
    }

    fn file_match(&self, repo: &str, file: &str, tags: &[String]) -> Option<Candidate> {
        let evidence = self.changes.get(&format!("{repo}/{file}"))?;
        let (tag, anchor) = evidence.unique_heading(tags)?;
        let commit = evidence.commit.as_ref()?;
        let kind = if file.ends_with("HISTORY.md") || file.ends_with("History.md") {
            "history"
        } else {
            "changelog"
        };
        let url = format!("https://github.com/{repo}/blob/{commit}/{file}{anchor}");
        Some(Candidate::new(url, kind, tag))
    }
}

impl Evidence {
    fn unique_heading(&self, tags: &[String]) -> Option<(&str, String)> {
        let mut matches = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, tag)| tags.contains(tag));
        let (i, tag) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let anchor = self
            .lines
            .get(i)
            .map(|line| format!("#L{line}"))
            .unwrap_or_default();
        Some((tag, anchor))
    }
}
