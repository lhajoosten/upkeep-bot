//! Validated, repository-owned version exceptions for update planning.
use super::ConfigError;
use jiff::Timestamp;
use pep508_rs::pep440_rs::{Version, VersionSpecifiers};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawRule {
    ecosystem: String,
    package: String,
    manifest: Option<String>,
    reason: String,
    expires: Option<String>,
    block: Option<String>,
    pin: Option<String>,
    defer: Option<String>,
}

#[derive(Debug)]
enum Constraint {
    Defer(String),
    PythonRange(VersionSpecifiers),
    PythonPin(Version),
    NpmRange(NpmRange),
    NpmPin(String),
}

// js-semver 1.0.2 differs from npm for a hyphen's left endpoint when a
// wildcard component is followed by a numeric component (e.g. 1.x.3 - 2).
// Reject that narrow syntax until the upstream parser supports it.
#[derive(Debug)]
struct NpmRange(js_semver::Range);

// npm removes build identifiers after collapsing ECMAScript whitespace. Keep the
// resulting spaces: they affect its subsequent comparator and tilde trimming.
fn npm_without_build(input: &str) -> String {
    let normalized = input
        .split(|ch: char| (ch.is_whitespace() && ch != '\u{0085}') || ch == '\u{feff}')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let bytes = normalized.as_bytes();
    let mut out = String::with_capacity(normalized.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+'
            && bytes
                .get(i + 1)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            i += 1;
            while i < bytes.len() {
                if bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'-'
                    || (bytes[i] == b'.'
                        && bytes
                            .get(i + 1)
                            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-'))
                {
                    i += 1;
                } else {
                    break;
                }
            }
        } else {
            let Some(ch) = normalized[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

// Reproduce npm's comparator-then-tilde whitespace trimming for operator-only
// tokens. All remaining version syntax is validated by js-semver.
fn normalize_tildes(input: &str) -> Option<String> {
    let cleaned = npm_without_build(input);
    let tokens: Vec<_> = cleaned.split(' ').collect();
    let mut result = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        if token.is_empty() {
            i += 1;
            continue;
        }
        if let Some(rest) = token.strip_prefix('~') {
            let after_gt = rest.strip_prefix('>').unwrap_or(rest);
            let after_eq = after_gt.trim_start_matches('=');
            if after_eq.starts_with('>') {
                return None;
            }
            if after_eq.is_empty() {
                let mut j = i + 1;
                while j < tokens.len() && tokens[j].is_empty() {
                    j += 1;
                }
                if j < tokens.len() {
                    let next = tokens[j];
                    let is_version = next.starts_with(|c: char| {
                        c.is_ascii_digit() || matches!(c, 'v' | '=' | 'x' | 'X' | '*')
                    });
                    let has_equals = after_gt.starts_with('=');
                    let max_gap = if has_equals || !is_version { 1 } else { 2 };
                    if j - i > max_gap || (has_equals && (!is_version || after_gt.len() > 1)) {
                        return None;
                    }
                    let merged = if has_equals {
                        format!("{token}{next}")
                    } else {
                        format!("~{next}")
                    };
                    let prefix = merged
                        .strip_prefix('~')?
                        .strip_prefix('>')
                        .unwrap_or(&merged[1..]);
                    if prefix.trim_start_matches('=').starts_with('>') {
                        return None;
                    }
                    result.push(merged);
                    i = j + 1;
                    continue;
                }
            }
        }
        result.push(token.to_owned());
        i += 1;
    }
    Some(result.join(" "))
}

impl NpmRange {
    fn parse(input: &str) -> Option<Self> {
        if input.len() > 256 {
            return None;
        }
        // Apply npm's metadata and whitespace steps only to branches with tildes.
        let normalized = if input.contains('~') {
            normalize_tildes(input)?
        } else {
            input.to_owned()
        };
        for branch in normalized.split("||") {
            let tokens: Vec<_> = branch
                .split(|ch: char| (ch.is_whitespace() && ch != '\u{0085}') || ch == '\u{feff}')
                .filter(|token| !token.is_empty())
                .collect();
            for pair in tokens.windows(2) {
                if pair[1] != "-" {
                    continue;
                }
                let left = pair[0].trim_start_matches(['v', '=']);
                let base = left.split(['-', '+']).next()?;
                let mut wildcard = false;
                for part in base.split('.') {
                    if matches!(part, "x" | "X" | "*") {
                        wildcard = true;
                    } else if wildcard
                        && !part.is_empty()
                        && part.bytes().all(|b| b.is_ascii_digit())
                    {
                        return None;
                    }
                }
            }
        }
        js_semver::Range::parse(&normalized).ok().map(Self)
    }

    fn matches(&self, published: &str) -> bool {
        // If the publication cannot be interpreted by this parser, do not propose it.
        js_semver::Version::parse(published).map_or(true, |version| self.0.satisfies(&version))
    }
}

/// A named exception for an exact package and optionally an exact project manifest.
#[derive(Debug)]
pub struct PackageException {
    /// Stable rule identifier in repository configuration.
    pub id: String,
    /// Maintainer-provided rationale to show alongside the decision.
    pub reason: String,
    /// Exclusive expiry instant, if the rule is time-bound.
    pub expires: Option<Timestamp>,
    ecosystem: String,
    package: String,
    manifest: Option<String>,
    constraint: Constraint,
}

impl PackageException {
    /// Advisory ID when this rule defers a specific finding.
    pub fn advisory(&self) -> Option<&str> {
        match &self.constraint {
            Constraint::Defer(id) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn applies(&self, ecosystem: &str, package: &str, manifest: &str) -> bool {
        self.ecosystem == ecosystem
            && self.package == package
            && self.manifest.as_deref().is_none_or(|m| m == manifest)
    }

    /// Whether the exception restricts the Python candidate, before considering expiry.
    pub fn restricts_python(&self, version: &Version) -> bool {
        match &self.constraint {
            Constraint::PythonRange(range) => range.contains(version),
            Constraint::PythonPin(pin) => pin != version,
            _ => false,
        }
    }

    /// Whether the exception restricts the npm publication, before considering expiry.
    pub fn restricts_npm(&self, _version: &node_semver::Version, published: &str) -> bool {
        match &self.constraint {
            Constraint::NpmRange(range) => range.matches(published),
            Constraint::NpmPin(pin) => pin != published,
            _ => false,
        }
    }
}

fn npm_name(s: &str) -> bool {
    let part = |s: &str| {
        !s.is_empty()
            && !s.starts_with(['.', '_'])
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b.is_ascii_digit() || b"-~_.".contains(&b))
    };
    s.len() <= 214
        && match s.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, name)| part(scope) && part(name)),
            None => part(s),
        }
}

pub(crate) fn validate(
    raw: BTreeMap<String, RawRule>,
) -> Result<Vec<PackageException>, ConfigError> {
    let invalid = || ConfigError::Exception;
    raw.into_iter()
        .map(|(id, r)| {
            if id.is_empty()
                || id.len() > 80
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                || r.reason.trim().is_empty()
                || r.reason.len() > 512
                || r.reason.chars().any(char::is_control)
            {
                return Err(invalid());
            }
            let filename = match r.ecosystem.as_str() {
                "python" => "pyproject.toml",
                "npm" => "package.json",
                _ => return Err(invalid()),
            };
            if let Some(m) = &r.manifest
                && (m.len() > 512
                    || m.contains(['\\', ':'])
                    || m.chars().any(char::is_control)
                    || m.rsplit('/').next() != Some(filename)
                    || m.split('/').any(|s| matches!(s, "" | "." | "..")))
            {
                return Err(invalid());
            }
            let package = match r.ecosystem.as_str() {
                "python" => r
                    .package
                    .parse::<pep508_rs::PackageName>()
                    .map_err(|_| invalid())?
                    .to_string(),
                "npm" if npm_name(&r.package) => r.package,
                _ => return Err(invalid()),
            };
            let constraint = match (r.ecosystem.as_str(), r.block, r.pin, r.defer) {
                ("python", Some(s), None, None) if !s.trim().is_empty() => {
                    Constraint::PythonRange(s.parse().map_err(|_| invalid())?)
                }
                ("python", None, Some(s), None) => {
                    Constraint::PythonPin(s.parse().map_err(|_| invalid())?)
                }
                ("npm", Some(s), None, None) if !s.trim().is_empty() => {
                    Constraint::NpmRange(NpmRange::parse(&s).ok_or_else(invalid)?)
                }
                ("npm", None, Some(s), None) => {
                    node_semver::Version::parse(&s).map_err(|_| invalid())?;
                    Constraint::NpmPin(s)
                }
                (_, None, None, Some(id))
                    if !id.is_empty()
                        && id.len() <= 128
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) =>
                {
                    Constraint::Defer(id)
                }
                _ => return Err(invalid()),
            };
            let expires = r
                .expires
                .map(|s| s.parse::<Timestamp>())
                .transpose()
                .map_err(|_| invalid())?;
            Ok(PackageException {
                id,
                reason: r.reason,
                expires,
                ecosystem: r.ecosystem,
                package,
                manifest: r.manifest,
                constraint,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::Config;
    #[test]
    fn validates_constraints_and_preserves_python_semantics()
    -> Result<(), Box<dyn std::error::Error>> {
        let base = "version: 1\nexceptions:\n  compat:\n    ecosystem: python\n    package: Some.Pkg\n    reason: Migration pending\n";
        let conf = Config::parse(&format!("{base}    pin: '1!2.0.post1'"))?;
        let rules = conf.package_exceptions("python", "some-pkg", "pyproject.toml");
        assert_eq!(rules.len(), 1);
        assert!(!rules[0].restricts_python(&"1!2.0.0.post1".parse()?));
        assert!(rules[0].restricts_python(&"1!2.1".parse()?));
        let conf = Config::parse(&format!("{base}    block: '>=1!2.0,<1!3'"))?;
        assert!(
            conf.package_exceptions("python", "some-pkg", "pyproject.toml")[0]
                .restricts_python(&"1!2.9".parse()?)
        );
        for bad in [
            "defer: 'BAD ID'",
            "defer: TEST-1\n    block: '<2'",
            "pin: '*'",
            "block: '^2'",
            "block: ''",
            "reason: ''",
            "pin: '2'\n    block: '<3'",
            "pin: '2'\n    expires: tomorrow",
            "pin: '2'\n    manifest: ../pyproject.toml",
        ] {
            assert!(Config::parse(&format!("{base}    {bad}")).is_err());
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod npm_range_tests {
    use super::NpmRange;
    #[test]
    fn npm_ranges_match_comparators_unions_hyphens_and_prereleases() {
        for (range, version, expected) in [
            (">=2 <2", "3.0.0", false),
            ("1.2 - 2.3 || ^4.0.0", "2.3.9", true),
            ("1.2 - 2.3 || ^4.0.0", "3.0.0", false),
            (">=1.2.3-beta.1 <2", "1.2.3-beta.2", true),
            (">=1.2.3-beta.1 <2", "1.3.0-beta.1", false),
            ("^1.2.3", "1.9.0", true),
            ("~1.2.3", "1.3.0", false),
        ] {
            let r = NpmRange::parse(range).unwrap();
            assert_eq!(r.matches(version), expected, "{range} / {version}");
        }
        for range in [
            ">=1.0.2 <2.0.zz",
            "1.2.3 nonsense",
            "1.02.3",
            "1.2.3 -",
            ">=",
            "1.2.3.4",
        ] {
            assert!(NpmRange::parse(range).is_none(), "{range}");
        }
    }
    #[test]
    fn agrees_with_npm_semver_matrix() {
        // Expected results were generated by npm's semver implementation.
        let versions = [
            "0.0.0",
            "0.0.3",
            "0.0.4",
            "0.2.5",
            "1.0.0-alpha",
            "1.0.0-beta",
            "1.0.0",
            "1.2.0",
            "1.2.3-beta.2",
            "1.2.3",
            "1.3.0-beta.1",
            "1.9.0",
            "2.0.0-alpha",
            "2.0.0",
            "2.3.9",
            "3.0.0",
        ];
        for (range, expected) in [
            ("*", "1111001101010111"),
            ("1.2.x", "0000000101000000"),
            (">1", "0000000000000111"),
            (">=1", "0000001101010111"),
            ("<2", "1111001101010000"),
            ("<=1.2", "1111001101000000"),
            ("^0.0.3", "0100000000000000"),
            ("^0.2", "0001000000000000"),
            ("~1", "0000001101010000"),
            ("1.2 - 2.3", "0000000101010110"),
            (">=1.2.3-beta.1 <2", "0000000011010000"),
            (">=1.0.0 <1.0.0", "0000000000000000"),
            ("<0.0.0-0", "0000000000000000"),
            ("1.2.3+07", "0000000001000000"),
            (">=1.0.0-beta <1.0.0 || >=2.0.0", "0000010000000111"),
        ] {
            let range_parsed = NpmRange::parse(range).unwrap();
            for (version, expected) in versions.iter().zip(expected.bytes()) {
                assert_eq!(
                    range_parsed.matches(version),
                    expected == b'1',
                    "{range} / {version}"
                );
            }
        }
        assert!(NpmRange::parse("1.x.3").is_none());
    }
    #[test]
    fn agrees_with_npm_comparator_matrix() {
        let vs = [
            "0.0.0",
            "0.0.1",
            "0.1.0",
            "1.0.0-alpha",
            "1.0.0",
            "1.2.0-alpha",
            "1.2.0",
            "1.2.3-alpha",
            "1.2.3-beta",
            "1.2.3",
            "1.2.4",
            "1.3.0",
            "2.0.0",
        ];
        let mut failed = false;
        for (r, e) in [
            ("*", "1110101001111"),
            ("0", "1110000000000"),
            ("0.0", "1100000000000"),
            ("0.0.0", "1000000000000"),
            ("1", "0000101001110"),
            ("1.2", "0000001001100"),
            ("1.2.3", "0000000001000"),
            ("1.x", "0000101001110"),
            ("1.2.x", "0000001001100"),
            ("1.2.3-alpha", "0000000100000"),
            ("1.2.3+07", "0000000001000"),
            (">*", "0000000000000"),
            (">0", "0000101001111"),
            (">0.0", "0010101001111"),
            (">0.0.0", "0110101001111"),
            (">1", "0000000000001"),
            (">1.2", "0000000000011"),
            (">1.2.3", "0000000000111"),
            (">1.x", "0000000000001"),
            (">1.2.x", "0000000000011"),
            (">1.2.3-alpha", "0000000011111"),
            (">1.2.3+07", "0000000000111"),
            (">=*", "1110101001111"),
            (">=0", "1110101001111"),
            (">=0.0", "1110101001111"),
            (">=0.0.0", "1110101001111"),
            (">=1", "0000101001111"),
            (">=1.2", "0000001001111"),
            (">=1.2.3", "0000000001111"),
            (">=1.x", "0000101001111"),
            (">=1.2.x", "0000001001111"),
            (">=1.2.3-alpha", "0000000111111"),
            (">=1.2.3+07", "0000000001111"),
            ("<*", "0000000000000"),
            ("<0", "0000000000000"),
            ("<0.0", "0000000000000"),
            ("<0.0.0", "0000000000000"),
            ("<1", "1110000000000"),
            ("<1.2", "1110100000000"),
            ("<1.2.3", "1110101000000"),
            ("<1.x", "1110000000000"),
            ("<1.2.x", "1110100000000"),
            ("<1.2.3-alpha", "1110101000000"),
            ("<1.2.3+07", "1110101000000"),
            ("<=*", "1110101001111"),
            ("<=0", "1110000000000"),
            ("<=0.0", "1100000000000"),
            ("<=0.0.0", "1000000000000"),
            ("<=1", "1110101001110"),
            ("<=1.2", "1110101001100"),
            ("<=1.2.3", "1110101001000"),
            ("<=1.x", "1110101001110"),
            ("<=1.2.x", "1110101001100"),
            ("<=1.2.3-alpha", "1110101100000"),
            ("<=1.2.3+07", "1110101001000"),
            ("=*", "1110101001111"),
            ("=0", "1110000000000"),
            ("=0.0", "1100000000000"),
            ("=0.0.0", "1000000000000"),
            ("=1", "0000101001110"),
            ("=1.2", "0000001001100"),
            ("=1.2.3", "0000000001000"),
            ("=1.x", "0000101001110"),
            ("=1.2.x", "0000001001100"),
            ("=1.2.3-alpha", "0000000100000"),
            ("=1.2.3+07", "0000000001000"),
            ("^*", "1110101001111"),
            ("^0", "1110000000000"),
            ("^0.0", "1100000000000"),
            ("^0.0.0", "1000000000000"),
            ("^1", "0000101001110"),
            ("^1.2", "0000001001110"),
            ("^1.2.3", "0000000001110"),
            ("^1.x", "0000101001110"),
            ("^1.2.x", "0000001001110"),
            ("^1.2.3-alpha", "0000000111110"),
            ("^1.2.3+07", "0000000001110"),
            ("~*", "1110101001111"),
            ("~0", "1110000000000"),
            ("~0.0", "1100000000000"),
            ("~0.0.0", "1100000000000"),
            ("~1", "0000101001110"),
            ("~1.2", "0000001001100"),
            ("~1.2.3", "0000000001100"),
            ("~1.x", "0000101001110"),
            ("~1.2.x", "0000001001100"),
            ("~1.2.3-alpha", "0000000111100"),
            ("~1.2.3+07", "0000000001100"),
        ] {
            let Some(rng) = NpmRange::parse(r) else {
                eprintln!("INVALID {r}");
                failed = true;
                continue;
            };
            for (v, x) in vs.iter().zip(e.bytes()) {
                let actual = rng.matches(v);
                if actual != (x == b'1') {
                    eprintln!("{r} {v} expected {}", x as char);
                    failed = true;
                }
            }
        }
        assert!(!failed);
    }
}
