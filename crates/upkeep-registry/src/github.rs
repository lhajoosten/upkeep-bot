//! Offline joins against a trusted snapshot of the GitHub Releases API.
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
}

/// Published, stable release URLs whose final path matches the reported tag.
#[derive(Debug, Default)]
pub struct Releases(BTreeSet<String>);

impl Releases {
    /// Decode a runner-provided array. The caller bounds its size before reading.
    pub fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let releases: Vec<Release> = serde_json::from_slice(bytes)?;
        Ok(Self(
            releases
                .into_iter()
                .filter(|r| !r.draft && !r.prerelease)
                .filter(|r| {
                    r.html_url
                        .rsplit_once("/releases/tag/")
                        .is_some_and(|(_, tag)| tag == r.tag_name)
                })
                .map(|r| r.html_url)
                .collect(),
        ))
    }

    /// Require exactly one matching tag. A workspace member must be named explicitly.
    pub(crate) fn lookup(
        &self,
        repository: &str,
        package: &str,
        version: &str,
        member: bool,
    ) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let path = repository
            .strip_prefix("https://github.com/")?
            .trim_end_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let (owner, repo) = path.split_once('/')?;
        if !valid_part(owner)
            || !valid_part(repo)
            || !valid_package(package)
            || !valid_part(version)
        {
            return None;
        }
        let mut tags = vec![format!("{package}@{version}")];
        if !member {
            tags.extend([version.to_owned(), format!("v{version}")]);
        }
        let mut matches = tags
            .into_iter()
            .map(|tag| format!("https://github.com/{path}/releases/tag/{tag}"))
            .filter(|url| self.0.contains(url));
        let url = matches.next()?;
        matches.next().is_none().then_some(url)
    }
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
