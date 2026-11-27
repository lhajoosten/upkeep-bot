//! Evaluate release age at a caller-supplied instant for reproducible decisions.

use jiff::Timestamp;

/// Result of comparing publication evidence against a minimum age.
#[derive(Debug, Eq, PartialEq, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseAge {
    /// All available distributions meet the minimum.
    Eligible,
    /// At least one distribution is newer than the cutoff.
    TooRecent,
    /// A timestamp is missing or cannot be interpreted.
    Unknown,
}

/// Require every available upload to meet the age threshold, in 24-hour days.
/// A newly uploaded file can change what a package manager installs.
pub fn assess<'a>(
    uploads: impl IntoIterator<Item = Option<&'a str>>,
    as_of: Timestamp,
    minimum_days: u32,
) -> ReleaseAge {
    let cutoff = as_of.as_nanosecond() - i128::from(minimum_days) * 86_400_000_000_000;
    let mut seen = false;
    let mut unknown = false;
    for upload in uploads {
        seen = true;
        match upload.and_then(|raw| raw.parse::<Timestamp>().ok()) {
            Some(time) if time.as_nanosecond() > cutoff => return ReleaseAge::TooRecent,
            Some(_) => {}
            None => unknown = true,
        }
    }
    if seen && !unknown {
        ReleaseAge::Eligible
    } else {
        ReleaseAge::Unknown
    }
}
