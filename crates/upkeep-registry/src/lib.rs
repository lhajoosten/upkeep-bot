//! Registry metadata decoding for dependency inspection.

pub mod age;
pub mod github;
pub mod npm;
pub mod npm_provenance;
pub mod pypi;

/// Default maximum decoded metadata body for registry responses and auxiliary evidence.
pub const MAX_METADATA_BYTES: usize = 8 * 1024 * 1024;

/// Maximum full public npm packument, preserving publication timestamps.
pub const MAX_NPM_METADATA_BYTES: usize = 64 * 1024 * 1024;

pub mod fetch;

pub mod cargo;

/// Accept only absolute credential-free HTTPS repository links supplied by a registry.
/// The returned URL is display evidence and is never fetched.
pub(crate) fn source_link(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let raw = raw.strip_prefix("git+").unwrap_or(raw);
    let url = url::Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then(|| url.to_string())
}

/// Revalidate a registry-supplied release-notes URL before displaying it for review.
pub fn review_link(raw: &str) -> Option<String> {
    if raw.len() > 4096 || !raw.starts_with("https://") || raw.chars().any(char::is_whitespace) {
        return None;
    }
    if github::anchored_link(raw) {
        return Some(raw.to_owned());
    }
    source_link(Some(raw))
}
