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

// Keep the comparator sets separate: node-semver merges disjoint bounds as a union
// and accepts unrecognized tokens. npm requires an AND within each OR branch.
#[derive(Debug)]
struct NpmRange(Vec<NpmBranch>);

#[derive(Debug)]
struct NpmBranch {
    comparators: Vec<Option<node_semver::Range>>,
    prereleases: Vec<node_semver::Version>,
}

// Validate a node-semver partial version without accepting its loose garbage parser.
fn npm_partial(input: &str) -> Option<Option<node_semver::Version>> {
    let input = input.strip_prefix('v').unwrap_or(input);
    let (base, suffix) = input
        .find(['-', '+'])
        .map_or((input, ""), |i| input.split_at(i));
    let pieces: Vec<_> = base.split('.').collect();
    if pieces.is_empty() || pieces.len() > 3 {
        return None;
    }
    let mut wildcard = false;
    let mut nums = Vec::new();
    for piece in pieces {
        if matches!(piece, "x" | "X" | "*") {
            wildcard = true;
            nums.push("0");
        } else if !wildcard
            && !piece.is_empty()
            && piece.bytes().all(|b| b.is_ascii_digit())
            && (piece.len() == 1 || !piece.starts_with('0'))
            && piece
                .parse::<u64>()
                .is_ok_and(|n| n <= 9_007_199_254_740_991)
        {
            nums.push(piece);
        } else {
            return None;
        }
    }
    if !suffix.is_empty() && (wildcard || nums.len() != 3) {
        return None;
    }
    while nums.len() < 3 {
        nums.push("0");
    }
    let normalized = format!("{}.{}.{}{}", nums[0], nums[1], nums[2], suffix);
    let parsed = semver::Version::parse(&normalized).ok()?;
    if parsed.pre.is_empty() {
        Some(None)
    } else {
        Some(Some(node_semver::Version::parse(normalized).ok()?))
    }
}

impl NpmRange {
    fn parse(input: &str) -> Option<Self> {
        if input.len() > 1024 {
            return None;
        }
        let mut branches = Vec::new();
        for branch in input.split("||") {
            let tokens: Vec<_> = branch.split_whitespace().collect();
            let mut comparators = Vec::new();
            let mut prereleases = Vec::new();
            let mut i = 0;
            while i < tokens.len() {
                let mut token = tokens[i].to_owned();
                i += 1;
                if matches!(
                    token.as_str(),
                    ">" | ">=" | "<" | "<=" | "=" | "~" | "~>" | "^"
                ) {
                    token.push_str(tokens.get(i)?);
                    i += 1;
                }
                let prefix = [">=", "<=", "~>", ">", "<", "=", "~", "^"]
                    .into_iter()
                    .find(|p| token.starts_with(p))
                    .unwrap_or("");
                if let Some(v) = npm_partial(&token[prefix.len()..])? {
                    prereleases.push(v);
                }
                if tokens.get(i) == Some(&"-") {
                    if !prefix.is_empty() {
                        return None;
                    }
                    let end = *tokens.get(i + 1)?;
                    if let Some(v) = npm_partial(end)? {
                        prereleases.push(v);
                    }
                    token = format!("{token} - {end}");
                    i += 2;
                }
                // node-semver interprets <=1.2 as <=1.2.0; npm includes all 1.2.x.
                if prefix == "<=" && !token.contains(" - ") {
                    let partial = token[prefix.len()..].trim_start_matches('v');
                    let parts: Vec<_> = partial.split('.').collect();
                    let numeric = parts
                        .iter()
                        .take_while(|p| !matches!(**p, "x" | "X" | "*"))
                        .count();
                    if numeric < 3 && numeric > 0 {
                        let major = parts[0].parse::<u64>().ok()?;
                        let upper = if numeric == 1 {
                            format!("{}.0.0-0", major + 1)
                        } else {
                            format!("{}.{}.0-0", major, parts[1].parse::<u64>().ok()? + 1)
                        };
                        token = format!("<{upper}");
                    }
                }
                if prefix == "~>" {
                    token = format!("~{}", &token[2..]);
                }
                if !token.contains(" - ") {
                    let operand = token
                        .strip_prefix(prefix)
                        .unwrap_or(&token)
                        .trim_start_matches('v');
                    if matches!(operand, "*" | "x" | "X") {
                        token = if matches!(prefix, ">" | "<") {
                            "<0.0.0-0"
                        } else {
                            "*"
                        }
                        .to_owned();
                    } else if prefix == "=" {
                        token = operand.to_owned();
                    }
                }
                comparators.push(node_semver::Range::parse(&token).ok());
            }
            branches.push(NpmBranch {
                comparators,
                prereleases,
            });
        }
        Some(Self(branches))
    }

    fn matches(&self, version: &node_semver::Version) -> bool {
        let Ok(exact) = node_semver::Range::parse(version.to_string()) else {
            return false;
        };
        self.0.iter().any(|branch| {
            (!version.is_prerelease()
                || branch.prereleases.iter().any(|v| {
                    (v.major, v.minor, v.patch) == (version.major, version.minor, version.patch)
                }))
                && branch
                    .comparators
                    .iter()
                    .all(|r| r.as_ref().is_some_and(|r| r.allows_any(&exact)))
        })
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
    pub fn restricts_npm(&self, version: &node_semver::Version, published: &str) -> bool {
        match &self.constraint {
            Constraint::NpmRange(range) => range.matches(version),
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
            assert_eq!(
                r.matches(&node_semver::Version::parse(version).unwrap()),
                expected,
                "{range} / {version}"
            );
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
                    range_parsed.matches(&node_semver::Version::parse(version).unwrap()),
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
                let actual = rng.matches(&node_semver::Version::parse(v).unwrap());
                if actual != (x == b'1') {
                    eprintln!("{r} {v} expected {}", x as char);
                    failed = true;
                }
            }
        }
        assert!(!failed);
    }
}
