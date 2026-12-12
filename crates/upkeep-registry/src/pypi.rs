//! Decode the PyPI project JSON response without following distribution URLs.

use crate::MAX_METADATA_BYTES;
use pep508_rs::{PackageName, pep440_rs::Version};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// A Python version with at least one available distribution.
#[derive(Debug, Clone)]
pub struct PythonRelease {
    /// Original version key, for reporting.
    pub published_version: String,
    /// PEP 440 version for comparisons.
    pub version: Version,
    /// Upload timestamps of all non-yanked files, including unknown times.
    pub uploads: Vec<Option<String>>,
    /// True if every distribution has been yanked.
    pub yanked: bool,
    /// Whether the registry lists any files for this version.
    pub has_files: bool,
    /// Explicit release notes or changelog link supplied in project metadata.
    pub release_notes: Option<std::sync::Arc<str>>,
    /// Registry-supplied project source link.
    pub source: Option<std::sync::Arc<str>>,
}

/// Errors exclude response contents and URLs.
#[derive(Debug, PartialEq, Eq, Error)]
pub enum MetadataError {
    /// Response exceeded the shared byte limit.
    #[error("PyPI metadata exceeds the 8 MiB limit")]
    TooLarge,
    /// Invalid response shape or package name.
    #[error("invalid PyPI package metadata")]
    InvalidMetadata,
    /// Canonical package identities differ.
    #[error("PyPI metadata package name does not match the requested package")]
    PackageMismatch,
    /// An available version cannot be ordered.
    #[error("PyPI metadata contains an invalid version")]
    InvalidVersion,
}

#[derive(Deserialize)]
struct Project {
    info: Info,
    releases: BTreeMap<String, Vec<Distribution>>,
}

#[derive(Deserialize)]
struct Info {
    name: PackageName,
    project_urls: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
struct Distribution {
    yanked: bool,
    upload_time_iso_8601: Option<String>,
}

/// Decode available releases in ascending PEP 440 order.
pub fn parse_releases(package: &str, body: &[u8]) -> Result<Vec<PythonRelease>, MetadataError> {
    decode(package, body, false)
}

/// Decode the inspection inventory including unavailable versions.
pub fn inspect_releases(package: &str, body: &[u8]) -> Result<Vec<PythonRelease>, MetadataError> {
    decode(package, body, true)
}

fn decode(
    package: &str,
    body: &[u8],
    include_unavailable: bool,
) -> Result<Vec<PythonRelease>, MetadataError> {
    if body.len() > MAX_METADATA_BYTES {
        return Err(MetadataError::TooLarge);
    }
    let project: Project =
        serde_json::from_slice(body).map_err(|_| MetadataError::InvalidMetadata)?;
    if project.info.name
        != package
            .parse()
            .map_err(|_| MetadataError::InvalidMetadata)?
    {
        return Err(MetadataError::PackageMismatch);
    }
    let link = |labels: &[&str]| -> Option<std::sync::Arc<str>> {
        project
            .info
            .project_urls
            .iter()
            .flatten()
            .filter(|(key, _)| labels.iter().any(|s| key.eq_ignore_ascii_case(s)))
            .find_map(|(_, url)| crate::source_link(Some(url)))
            .map(Into::into)
    };
    let source = link(&["source", "source code", "repository"]);
    let release_notes = link(&["changelog", "change log", "changes", "release notes"]);
    let mut releases = Vec::new();
    for (published_version, files) in project.releases {
        let has_files = !files.is_empty();
        let yanked = has_files && files.iter().all(|f| f.yanked);
        if !include_unavailable && (!has_files || yanked) {
            continue;
        }
        let uploads: Vec<_> = files
            .into_iter()
            .filter(|file| yanked || !file.yanked)
            .map(|file| file.upload_time_iso_8601)
            .collect();
        let version = published_version
            .parse()
            .map_err(|_| MetadataError::InvalidVersion)?;
        releases.push(PythonRelease {
            published_version,
            version,
            uploads,
            yanked,
            has_files,
            source: source.clone(),
            release_notes: release_notes.clone(),
        });
    }
    // Stable sort retains lexical key order for equivalent public versions.
    releases.sort_by(|left, right| left.version.cmp(&right.version));
    Ok(releases)
}

#[derive(Deserialize)]
struct SimpleProject {
    meta: Option<SimpleMeta>,
    name: PackageName,
    files: Vec<SimpleFile>,
    versions: Option<Vec<String>>,
}
#[derive(Deserialize)]
struct SimpleMeta {
    #[serde(rename = "api-version")]
    api_version: Option<String>,
}
#[derive(Deserialize)]
struct SimpleFile {
    filename: String,
    url: String,
    hashes: BTreeMap<String, String>,
    size: Option<u64>,
    #[serde(default)]
    yanked: Option<serde_json::Value>,
    #[serde(rename = "upload-time")]
    upload_time: Option<String>,
}

/// Decode a PEP 691 Simple API JSON project response. Unknown or malformed
/// distribution filenames fail the lookup rather than silently hiding releases.
pub fn parse_simple_releases(
    package: &str,
    body: &[u8],
    include_unavailable: bool,
) -> Result<Vec<PythonRelease>, MetadataError> {
    if body.len() > MAX_METADATA_BYTES {
        return Err(MetadataError::TooLarge);
    }
    let project: SimpleProject =
        serde_json::from_slice(body).map_err(|_| MetadataError::InvalidMetadata)?;
    let requested: PackageName = package
        .parse()
        .map_err(|_| MetadataError::InvalidMetadata)?;
    if requested != project.name {
        return Err(MetadataError::PackageMismatch);
    }
    let requires_700 = requires_file_sizes(project.meta, project.versions.is_some())?;
    let declared = declared_versions(project.versions)?;
    let mut releases = index_files(project.files, &requested, requires_700, declared.as_ref())?;
    if include_unavailable {
        for (version, spelling) in declared.into_iter().flatten() {
            releases
                .entry(version)
                .or_insert_with(|| (spelling, Vec::new()));
        }
    }
    Ok(releases
        .into_iter()
        .filter_map(|(version, (published_version, files))| {
            let has_files = !files.is_empty();
            let yanked = has_files && files.iter().all(|(y, _)| *y);
            if (!has_files || yanked) && !include_unavailable {
                return None;
            }
            let uploads = files
                .into_iter()
                .filter(|(y, _)| yanked || !y)
                .map(|(_, time)| time)
                .collect();
            Some(PythonRelease {
                published_version,
                version,
                uploads,
                yanked,
                has_files,
                source: None,
                release_notes: None,
            })
        })
        .collect())
}

fn requires_file_sizes(
    meta: Option<SimpleMeta>,
    has_versions: bool,
) -> Result<bool, MetadataError> {
    let api_version = meta
        .as_ref()
        .and_then(|m| m.api_version.as_deref())
        .unwrap_or("1.0");
    let (major, minor) = api_version
        .split_once('.')
        .ok_or(MetadataError::InvalidMetadata)?;
    if major != "1" || minor.is_empty() || !minor.bytes().all(|c| c.is_ascii_digit()) {
        return Err(MetadataError::InvalidMetadata);
    }
    let requires_700 = minor.bytes().any(|c| c != b'0');
    if requires_700 && !has_versions {
        return Err(MetadataError::InvalidMetadata);
    }
    Ok(requires_700)
}

fn declared_versions(
    versions: Option<Vec<String>>,
) -> Result<Option<BTreeMap<Version, String>>, MetadataError> {
    versions
        .map(|versions| {
            let mut literals = BTreeSet::new();
            let mut parsed = BTreeMap::new();
            for spelling in versions {
                if !literals.insert(spelling.clone()) {
                    return Err(MetadataError::InvalidMetadata);
                }
                if let Ok(version) = spelling.parse::<Version>() {
                    parsed
                        .entry(version)
                        .and_modify(|existing: &mut String| {
                            if spelling < *existing {
                                existing.clone_from(&spelling);
                            }
                        })
                        .or_insert(spelling);
                }
            }
            Ok(parsed)
        })
        .transpose()
}

type FilesByVersion = BTreeMap<Version, (String, Vec<(bool, Option<String>)>)>;

impl SimpleFile {
    fn validate_metadata(&self, requires_700: bool) -> Result<(), MetadataError> {
        if (requires_700 && self.size.is_none())
            || self.url.is_empty()
            || self
                .hashes
                .iter()
                .any(|(k, v)| k.is_empty() || v.is_empty())
        {
            return Err(MetadataError::InvalidMetadata);
        }
        Ok(())
    }
}

fn index_files(
    mut files: Vec<SimpleFile>,
    requested: &PackageName,
    requires_700: bool,
    declared: Option<&BTreeMap<Version, String>>,
) -> Result<FilesByVersion, MetadataError> {
    files.sort_by(|a, b| a.filename.cmp(&b.filename));

    let mut releases = FilesByVersion::new();
    for file in files {
        file.validate_metadata(requires_700)?;
        let (distribution, spelling) = simple_filename(&file.filename)?;
        let identity: PackageName = distribution
            .parse()
            .map_err(|_| MetadataError::InvalidMetadata)?;
        if &identity != requested {
            return Err(MetadataError::PackageMismatch);
        }
        let version: Version = spelling
            .parse()
            .map_err(|_| MetadataError::InvalidVersion)?;
        if declared.is_some_and(|versions| !versions.contains_key(&version)) {
            return Err(MetadataError::InvalidMetadata);
        }
        let yanked = match file.yanked {
            None | Some(serde_json::Value::Bool(false)) => false,
            Some(serde_json::Value::Bool(true)) => true,
            Some(serde_json::Value::String(reason)) => !reason.is_empty(),
            _ => return Err(MetadataError::InvalidMetadata),
        };
        releases
            .entry(version)
            .or_insert_with(|| (spelling.to_owned(), Vec::new()))
            .1
            .push((
                yanked,
                file.upload_time.filter(|time| simple_upload_time(time)),
            ));
    }
    Ok(releases)
}

fn simple_upload_time(time: &str) -> bool {
    let Some(utc) = time.strip_suffix('Z') else {
        return false;
    };
    let (whole, fraction) = utc
        .split_once('.')
        .map_or((utc, None), |(whole, fraction)| (whole, Some(fraction)));
    let format = b"0000-00-00T00:00:00";
    whole.len() == format.len()
        && whole
            .bytes()
            .zip(format)
            .all(|(byte, expected)| match expected {
                b'0' => byte.is_ascii_digit(),
                _ => byte == *expected,
            })
        && fraction.is_none_or(|digits| {
            (1..=6).contains(&digits.len()) && digits.bytes().all(|digit| digit.is_ascii_digit())
        })
        && time.parse::<jiff::Timestamp>().is_ok()
}

fn valid_wheel_tag(tag: &str) -> bool {
    tag.split('.').all(|part| {
        !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    })
}

fn simple_filename(filename: &str) -> Result<(&str, &str), MetadataError> {
    let invalid = || MetadataError::InvalidMetadata;
    if let Some(stem) = filename.strip_suffix(".whl") {
        wheel_identity(stem)
    } else {
        let stem = filename
            .strip_suffix(".tar.gz")
            .or_else(|| filename.strip_suffix(".zip"))
            .ok_or_else(invalid)?;
        let (name, version) = stem.rsplit_once('-').ok_or_else(invalid)?;
        if name.is_empty() || version.is_empty() {
            return Err(invalid());
        }
        Ok((name, version))
    }
}

fn wheel_identity(stem: &str) -> Result<(&str, &str), MetadataError> {
    let invalid = || MetadataError::InvalidMetadata;
    let parts: Vec<_> = stem.split('-').collect();
    if !(parts.len() == 5 || parts.len() == 6) || parts.iter().any(|p| p.is_empty()) {
        return Err(invalid());
    }
    if !parts[parts.len() - 3..].iter().all(|p| valid_wheel_tag(p))
        || (parts.len() == 6
            && (!parts[2].starts_with(|c: char| c.is_ascii_digit())
                || !parts[2]
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')))
    {
        return Err(invalid());
    }
    if !parts[0]
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')
    {
        return Err(invalid());
    }
    Ok((parts[0], parts[1]))
}
