//! Anonymous, operator-directed GitHub reads, isolated from package metadata.
use super::{
    BTreeMap, BTreeSet, Evidence, Release, Snapshot, changelog_path, release_url, valid_repo,
    valid_sha, valid_tag,
};
use serde::Deserialize;
use std::time::{Duration, Instant};
use thiserror::Error;

pub(super) const MAX_SOURCES: usize = 64;
type Response = ureq::http::Response<ureq::Body>;

/// Configuration failures are reported without reflecting the supplied strings.
#[derive(Debug, Error)]
pub enum CollectError {
    /// Invalid or unbounded source selection.
    #[error("supply 1–64 approved GitHub owner/repository names or supported changelog paths")]
    Source,
    /// Invalid prior collection.
    #[error("invalid release evidence cache")]
    Cache,
}

/// Collect a single release page per approved repository and commit-pinned changelogs.
/// Cache hits always win. Offline mode records missing sources without making requests.
pub fn collect(
    repositories: &[String],
    changelogs: &[String],
    cache: Option<&[u8]>,
    offline: bool,
    roots: Option<ureq::tls::RootCerts>,
) -> Result<Snapshot, CollectError> {
    let mut config = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false);
    if let Some(roots) = roots {
        config = config.tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build());
    }
    let agent = config.build().new_agent();
    let deadline = Instant::now() + Duration::from_secs(120);
    gather(repositories, changelogs, cache, offline, |path, accept| {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        agent
            .get(format!("https://api.github.com/repos/{path}"))
            .config()
            .timeout_global(Some(remaining.min(Duration::from_secs(10))))
            .build()
            .header(
                "User-Agent",
                "upkeep (https://github.com/lhajoosten/upkeep-bot)",
            )
            .header("Accept", accept)
            .call()
            .ok()
    })
}

fn approved(repos: &[String], logs: &[String]) -> Result<BTreeSet<String>, CollectError> {
    if !(1..=MAX_SOURCES).contains(&(repos.len() + logs.len()))
        || !repos.iter().all(|repo| valid_repo(repo))
        || !logs.iter().all(|path| changelog_path(path).is_some())
    {
        return Err(CollectError::Source);
    }
    Ok(repos.iter().chain(logs).cloned().collect())
}

fn read_cache(
    cache: Option<&[u8]>,
    offline: bool,
    sources: &BTreeSet<String>,
) -> Result<BTreeMap<String, Evidence>, CollectError> {
    let Some(bytes) = cache else {
        return Ok(BTreeMap::new());
    };
    if bytes.len() > crate::MAX_METADATA_BYTES {
        return Err(CollectError::Cache);
    }
    if offline && super::legacy(bytes) {
        return import_recording(bytes, sources);
    }
    Snapshot::parse(bytes)
        .map(|s| s.sources)
        .map_err(|_| CollectError::Cache)
}

// Legacy arrays contain no record of empty pages. Only import observed, approved origins.
// Missing origins remain explicitly unavailable. Never derive new requests from this input.
fn import_recording(
    bytes: &[u8],
    sources: &BTreeSet<String>,
) -> Result<BTreeMap<String, Evidence>, CollectError> {
    let rows: Vec<Release> = serde_json::from_slice(bytes).map_err(|_| CollectError::Cache)?;
    let mut pages = BTreeMap::<String, Vec<Release>>::new();
    for row in rows {
        let Some((repo, _)) = row
            .html_url
            .strip_prefix("https://github.com/")
            .and_then(|path| path.split_once("/releases/tag/"))
        else {
            continue;
        };
        if valid_repo(repo) && sources.contains(repo) {
            pages.entry(repo.into()).or_default().push(row);
        }
    }
    pages
        .into_iter()
        .map(|(repo, rows)| {
            let page = releases(&repo, rows).ok_or(CollectError::Cache)?;
            Ok((repo, page))
        })
        .collect()
}

fn gather(
    repos: &[String],
    logs: &[String],
    cache: Option<&[u8]>,
    offline: bool,
    mut send: impl FnMut(&str, &str) -> Option<Response>,
) -> Result<Snapshot, CollectError> {
    let sources = approved(repos, logs)?;
    let mut cached = read_cache(cache, offline, &sources)?;
    let mut output = Snapshot {
        schema_version: 1,
        sources: BTreeMap::new(),
        unavailable: Vec::new(),
        rate_limited: false,
    };
    let mut get = |path: &str, accept: &str| {
        if offline || output.rate_limited {
            return None;
        }
        let response = send(path, accept)?;
        output.rate_limited = throttled(&response);
        body(response)
    };
    for source in sources {
        let hit = cached.remove(&source).or_else(|| fetch(&source, &mut get));
        if let Some(evidence) = hit {
            output.sources.insert(source, evidence);
        } else {
            output.unavailable.push(source);
        }
    }
    Ok(output)
}

fn throttled(response: &Response) -> bool {
    matches!(response.status().as_u16(), 403 | 429)
        || response.headers().contains_key("Retry-After")
        || response
            .headers()
            .get("X-RateLimit-Remaining")
            .is_some_and(|h| h == "0")
}

fn body(mut response: Response) -> Option<Vec<u8>> {
    if response.status().as_u16() != 200 {
        return None;
    }
    response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_vec()
        .ok()
}

#[derive(Deserialize)]
struct Commit {
    sha: String,
}

fn fetch(source: &str, get: &mut impl FnMut(&str, &str) -> Option<Vec<u8>>) -> Option<Evidence> {
    const JSON: &str = "application/vnd.github+json";
    if valid_repo(source) {
        let bytes = get(&format!("{source}/releases?per_page=100"), JSON)?;
        return releases(source, serde_json::from_slice(&bytes).ok()?);
    }
    let (repo, file) = changelog_path(source)?;
    let commits = get(&format!("{repo}/commits?path={file}&per_page=1"), JSON)?;
    let [commit]: [Commit; 1] = serde_json::from_slice(&commits).ok()?;
    if !valid_sha(&commit.sha) {
        return None;
    }
    let path = format!("{repo}/contents/{file}?ref={}", commit.sha);
    let bytes = get(&path, "application/vnd.github.raw+json")?;
    changelog(repo, commit.sha, std::str::from_utf8(&bytes).ok()?)
}

fn releases(repo: &str, releases: Vec<Release>) -> Option<Evidence> {
    if releases.len() > 100 {
        return None;
    }
    let mut evidence = Evidence {
        commit: None,
        entries: Vec::new(),
        lines: Vec::new(),
        rejected: 0,
    };
    for release in releases {
        if release.prerelease || release.draft {
            continue;
        }
        if valid_tag(&release.tag_name) && release.html_url == release_url(repo, &release.tag_name)
        {
            evidence.entries.push(release.tag_name);
        } else {
            evidence.rejected += 1;
        }
    }
    Some(evidence)
}

fn changelog(repo: &str, commit: String, text: &str) -> Option<Evidence> {
    let mut evidence = Evidence {
        commit: Some(commit),
        entries: Vec::new(),
        lines: Vec::new(),
        rejected: 0,
    };
    let mut fence = None;
    let mut comment = false;
    let mut lines = text.lines().enumerate().peekable();
    while let Some((index, line)) = lines.next() {
        if hidden(line, &mut fence, &mut comment) {
            continue;
        }
        let Some(title) = heading_text(line, lines.peek().map(|(_, next)| *next)) else {
            continue;
        };
        if let Some(tag) = heading(repo, title.trim()) {
            evidence.entries.push(tag.into());
            evidence.lines.push(u32::try_from(index + 1).ok()?);
            if evidence.entries.len() > 512 {
                return None;
            }
        } else if title.bytes().any(|b| b.is_ascii_digit()) {
            evidence.rejected += 1;
        }
    }
    Some(evidence)
}

fn heading_text<'a>(line: &'a str, next: Option<&str>) -> Option<&'a str> {
    if let Some(("#" | "##" | "###", title)) = line.split_once(' ') {
        return Some(title);
    }
    // Many HISTORY.md files use Setext dates, e.g. 1.2.3 / 2024-01-02.
    let rule = next?.trim_end();
    let marker = rule.as_bytes().first()?;
    (line.trim_start() == line
        && rule.len() >= 3
        && matches!(marker, b'=' | b'-')
        && rule.bytes().all(|b| b == *marker))
    .then_some(line)
}

// Exclude illustrative examples and hidden headings.
fn hidden(line: &str, fence: &mut Option<(char, usize)>, comment: &mut bool) -> bool {
    let trimmed = line.trim();
    if let Some((marker, count)) = *fence {
        if trimmed.len() >= count && trimmed.chars().all(|c| c == marker) {
            *fence = None;
        }
        return true;
    }
    if *comment || line.contains("<!--") {
        *comment = !line.contains("-->");
        return true;
    }
    if let Some(marker @ ('`' | '~')) = trimmed.chars().next() {
        let count = trimmed.chars().take_while(|c| *c == marker).count();
        if count >= 3 {
            *fence = Some((marker, count));
            return true;
        }
    }
    false
}

// Links in headings are evidence only. Require a canonical target in the
// approved repository and never follow or forward the supplied URL.
fn linked_heading<'a>(repo: &str, title: &'a str) -> Option<&'a str> {
    let (label, rest) = title.strip_prefix('[')?.split_once("](")?;
    let version = label.strip_prefix('v').unwrap_or(label);
    if !super::stable(version) {
        return None;
    }
    let path = rest
        .strip_suffix(')')?
        .strip_prefix(&format!("https://github.com/{repo}/"))?;
    if path == format!("releases/tag/v{version}") {
        return Some(label);
    }
    let (from, to) = path.strip_prefix("compare/v")?.split_once("...v")?;
    (super::stable(from) && to == version).then_some(label)
}

fn dated_title(title: &str) -> Option<&str> {
    let (token, date) =
        if let Some(parts) = title.split_once(" - ").or_else(|| title.split_once(" / ")) {
            parts
        } else if let Some((token, suffix)) = title.split_once(" (") {
            (token, suffix.strip_suffix(')')?)
        } else {
            return Some(title);
        };
    let valid = (date.len() == 10 && date.parse::<jiff::civil::Date>().is_ok())
        || jiff::civil::Date::strptime("%B %d, %Y", date).is_ok();
    valid.then_some(token)
}

fn heading<'a>(repo: &str, title: &'a str) -> Option<&'a str> {
    let token = dated_title(title.strip_prefix("Version ").unwrap_or(title))?;
    if token.contains("](") {
        return linked_heading(repo, token);
    }
    let tag = token
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(token);
    valid_tag(tag).then_some(tag)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::github::Releases;

    fn ok(bytes: impl Into<Vec<u8>>) -> Response {
        Response::new(ureq::Body::builder().data(bytes))
    }

    #[test]
    fn only_approved_paths_are_contacted_and_cache_hits_do_not_retry() {
        let repos = ["org/a".into(), "org/b".into(), "org/a".into()];
        let first = gather(&repos, &[], None, false, |path, _| {
            assert_eq!(path, "org/a/releases?per_page=100");
            let mut page = ok(r#"[
                {"tag_name":"v1.0.1","html_url":"https://github.com/org/a/releases/tag/v1.0.1","draft":false,"prerelease":false},
                {"tag_name":"v1.0.2","html_url":"https://github.com/org/b/releases/tag/v1.0.2","draft":false,"prerelease":false},
                {"tag_name":"v1.0.3","html_url":"https://secret@github.com/org/a/releases/tag/v1.0.3","draft":false,"prerelease":false}
            ]"#);
            page.headers_mut().insert("X-RateLimit-Remaining","0".parse().unwrap());
            Some(page)
        }).unwrap();
        assert_eq!(first.unavailable, ["org/b"]);
        assert!(first.rate_limited);
        assert_eq!(first.sources["org/a"].rejected, 2);
        let cache = serde_json::to_vec(&first).unwrap();
        assert!(!String::from_utf8_lossy(&cache).contains("secret"));
        let second = gather(&repos, &[], Some(&cache), false, |path, _| {
            assert_eq!(path, "org/b/releases?per_page=100");
            Some(ok("[]"))
        })
        .unwrap();
        assert!(second.complete());
        assert_eq!(second.sources["org/a"].entries, ["v1.0.1"]);
    }

    #[test]
    fn throttle_stops_immediately_without_retry_or_redirect() {
        let repos = ["org/a".into(), "org/b".into()];
        for status in [403, 429, 503] {
            let snapshot = gather(&repos, &[], None, false, |path, _| {
                assert_eq!(path, "org/a/releases?per_page=100");
                let mut page = ok("[]");
                *page.status_mut() = ureq::http::StatusCode::from_u16(status).unwrap();
                if status == 503 {
                    page.headers_mut()
                        .insert("Retry-After", "45".parse().unwrap());
                }
                Some(page)
            })
            .unwrap();
            assert!(snapshot.rate_limited);
            assert_eq!(snapshot.unavailable, repos);
        }
        let mut redirect = ok("[]");
        *redirect.status_mut() = ureq::http::StatusCode::FOUND;
        assert!(body(redirect).is_none());
        assert!(body(ok(vec![b'x'; 2 * 1024 * 1024 + 1])).is_none());
    }

    #[test]
    fn changelog_is_pinned_to_the_observed_commit_and_exact_version() {
        let path = "org/a/CHANGELOG.md";
        let sha = "a".repeat(40);
        let mut calls = Vec::new();
        let snapshot = gather(&[], &[path.into()], None, false, |url, accept| {
            calls.push(url.to_owned());
            if accept == "application/vnd.github+json" {
                return Some(ok(format!(r#"[{{"sha":"{sha}"}}]"#)));
            }
            assert_eq!(accept,"application/vnd.github.raw+json");
            Some(ok("# Changelog\n## [1.0.1] - 2025-01-03\n## 1.0.10\n## v1.0.2 - not-a-date\n## [1.0.3](https://bad)\n\n~~~md\n## 1.0.1\n~~~\n<!--\n## 1.0.1\n-->\n## 1.0.4 migration\n## 1.0.5\n## 1.0.5\n"))
        }).unwrap();
        assert_eq!(
            calls,
            [
                "org/a/commits?path=CHANGELOG.md&per_page=1".to_string(),
                format!("org/a/contents/CHANGELOG.md?ref={sha}")
            ]
        );
        assert_eq!(snapshot.sources[path].rejected, 3);
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        let index = Releases::parse(&bytes).unwrap();
        let lookup = |version| {
            index.lookup(
                "https://github.com/org/a",
                "a",
                version,
                None,
                &mut Vec::new(),
            )
        };
        assert_eq!(
            lookup("1.0.1"),
            Some(format!(
                "https://github.com/org/a/blob/{sha}/CHANGELOG.md#L2"
            ))
        );
        for version in ["1.0.0", "1.0.2", "1.0.3", "1.0.4", "1.0.5"] {
            assert_eq!(lookup(version), None);
        }
    }

    #[test]
    fn release_please_headings_require_an_exact_in_repo_compare_target() {
        let header =
            "[7.7.3](https://github.com/npm/node-semver/compare/v7.7.2...v7.7.3) (2025-10-06)";
        assert_eq!(heading("npm/node-semver", header), Some("7.7.3"));
        for invalid in [
            header.replace("npm/", "other/"),
            header.replace("...v7.7.3", "...v7.7.4"),
            header.replace("github.com", "user@github.com"),
            header.replace("2025-10-06", "2025-13-06"),
        ] {
            assert_eq!(heading("npm/node-semver", &invalid), None);
        }
    }

    #[test]
    fn exact_headings_in_public_changelogs_keep_their_source_lines() {
        let text = "# History\n\n1.2.3 / 2024-01-02\n===============\n~~~md\n1.2.3\n---\n~~~\n## Version 1.2.4 - 2025-01-03\n### v5.0.3 (2025-06-11)\n### 8.0.1 (November 4, 2018)\n## 8.0.1 (November 31, 2018)";
        let found = changelog("org/repo", "a".repeat(40), text).unwrap();
        assert_eq!(found.entries, ["1.2.3", "1.2.4", "v5.0.3", "8.0.1"]);
        assert_eq!(found.lines, [3, 9, 10, 11]);
        assert_eq!(found.rejected, 1);
    }

    #[test]
    fn linked_versions_require_the_approved_release_or_compare_target() {
        let release = "[4.3.1](https://github.com/TehShrike/deepmerge/releases/tag/v4.3.1)";
        let compare =
            "[v1.2.8](https://github.com/minimistjs/minimist/compare/v1.2.7...v1.2.8) - 2023-02-09";
        assert_eq!(heading("TehShrike/deepmerge", release), Some("4.3.1"));
        assert_eq!(heading("minimistjs/minimist", compare), Some("v1.2.8"));
        for invalid in [
            release.replace("v4.3.1", "v4.3.2"),
            release.replace("v4.3.1", "v4.3.1?x"),
            release.replace("TehShrike", "elsewhere"),
        ] {
            assert_eq!(heading("TehShrike/deepmerge", &invalid), None);
        }
    }

    #[test]
    fn invalid_source_selection_precedes_every_request() {
        for invalid in [
            "../repo",
            "a/..",
            "user:secret@host/repo",
            "org/name?query",
            "org/repo#tag",
        ] {
            assert!(
                gather(
                    &["org/a".into(), invalid.into()],
                    &[],
                    None,
                    false,
                    |_, _| panic!()
                )
                .is_err()
            );
        }
        let many = vec![String::from("org/repo"); 65];
        assert!(gather(&many, &[], None, false, |_, _| panic!()).is_err());
        assert!(
            gather(
                &[],
                &["org/repo/../CHANGELOG.md".into()],
                None,
                false,
                |_, _| panic!()
            )
            .is_err()
        );
        let offline = gather(&["org/a".into()], &[], None, true, |_, _| panic!()).unwrap();
        assert!(!offline.complete());
    }
}
