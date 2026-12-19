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
struct NpmRange(Vec<NpmAlternative>);

#[derive(Debug)]
struct NpmAlternative {
    range: js_semver::Range,
    retained_zero_lower: bool,
}

// npm removes the literal >=0.0.0 before parsing Comparator. An equivalent
// comparator retaining a version prefix survives that step, even though the
// evaluator canonicalizes both spellings to the same version.
fn retained_zero_lower(comparator: &str) -> bool {
    if comparator == ">=0.0.0" {
        return false;
    }
    comparator
        .strip_prefix(">=")
        .and_then(|version| js_semver::Version::parse(version).ok())
        .is_some_and(|version| version == js_semver::Version::new(0, 0, 0))
}

// Build stripping follows node-semver 7.8.6's BUILDSTRIPRE, which runs
// separately on each alternative after the initial whitespace normalization.
fn npm_strip_build(normalized: &str) -> String {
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
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'-'
                    || (bytes[i] == b'.'
                        && bytes
                            .get(i + 1)
                            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-')))
            {
                i += 1;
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

// Patterns and replacements are derived from node-semver 7.8.6 range.js and
// internal/re.js. Input is bounded to 256 bytes, so an unoptimized regex
// implementation can reproduce COMPARATORTRIM's matching boundaries.
#[derive(Debug)]
struct NpmPatterns {
    comparator_trim: regex::Regex,
    comparator: regex::Regex,
    tilde_trim: regex::Regex,
    caret_trim: regex::Regex,
    tilde: regex::Regex,
    caret: regex::Regex,
    xrange: regex::Regex,
    hyphen: regex::Regex,
}

fn npm_patterns() -> Option<&'static NpmPatterns> {
    static PATTERNS: std::sync::OnceLock<Option<NpmPatterns>> = std::sync::OnceLock::new();
    PATTERNS
        .get_or_init(|| {
            use crate::npm_patterns as p;
            Some(NpmPatterns {
                comparator_trim: regex::Regex::new(p::COMPARATORTRIM).ok()?,
                comparator: regex::Regex::new(p::COMPARATOR).ok()?,
                tilde_trim: regex::Regex::new(p::TILDETRIM).ok()?,
                caret_trim: regex::Regex::new(p::CARETTRIM).ok()?,
                tilde: regex::Regex::new(p::TILDE).ok()?,
                caret: regex::Regex::new(p::CARET).ok()?,
                xrange: regex::Regex::new(p::XRANGE).ok()?,
                hyphen: regex::Regex::new(p::HYPHENRANGE).ok()?,
            })
        })
        .as_ref()
}

// The npm x-range and hyphen patterns both capture major, minor and patch
// consecutively. A missing component or a wildcard requires npm expansion.
fn full_numeric_version(captures: &regex::Captures<'_>, major: usize) -> bool {
    (major..major + 3).all(|n| {
        captures
            .get(n)
            .is_some_and(|m| m.as_str().bytes().all(|b| b.is_ascii_digit()))
    })
}

fn ambiguous_left_endpoint(left: &str) -> bool {
    let base = left.split(['-', '+']).next().unwrap_or_default();
    let mut parts = base.split('.');
    // The first search consumes through the wildcard, leaving only later components.
    parts.any(|part| matches!(part, "x" | "X" | "*"))
        && parts.any(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

impl NpmPatterns {
    fn hyphen_range(&self, captures: &regex::Captures<'_>) -> Option<(String, bool)> {
        let left = captures.get(1)?.as_str();
        let lower = format!(">={left}");
        let full_lower = full_numeric_version(captures, 2);
        // Full hyphen endpoints survive npm expansion verbatim except for a
        // prerelease on the right. The final comparator grammar is stricter.
        if full_lower && !self.comparator.is_match(&lower) {
            return None;
        }
        let right = captures.get(7)?.as_str();
        if full_numeric_version(captures, 8)
            && captures.get(11).is_none()
            && !self.comparator.is_match(&format!("<={right}"))
        {
            return None;
        }
        let left = left.trim_start_matches(['v', '=', ' ']);
        if ambiguous_left_endpoint(left) {
            return None;
        }
        let right = right.trim_start_matches(['v', '=', ' ']);
        Some((
            format!("{left} - {right}"),
            full_lower && retained_zero_lower(&lower),
        ))
    }

    fn comparators(&self, branch: &str) -> Option<(String, bool)> {
        let branch = self.comparator_trim.replace_all(branch, "${1}${2}${3}");
        let branch = self.tilde_trim.replace_all(&branch, "${1}~");
        let branch = self.caret_trim.replace_all(&branch, "${1}^");
        let mut comparators = Vec::new();
        let mut keep_zero = false;
        for token in branch.split(' ').filter(|token| !token.is_empty()) {
            // Validate every token before removing the npm version prefix.
            keep_zero |= self.comparator_retains_zero(token)?;
            let operator = ["~>", ">=", "<=", "~", "^", ">", "<", "="]
                .into_iter()
                .find(|operator| token.starts_with(operator))
                .unwrap_or("");
            let version = token[operator.len()..].trim_start_matches(['v', '=']);
            comparators.push(format!("{operator}{version}"));
        }
        Some((comparators.join(" "), keep_zero))
    }

    fn comparator_retains_zero(&self, token: &str) -> Option<bool> {
        if self.tilde.is_match(token) || self.caret.is_match(token) {
            return Some(false);
        }
        let captures = self.xrange.captures(token)?;
        let full = full_numeric_version(&captures, 2);
        if full && !self.comparator.is_match(token) {
            return None;
        }
        Some(full && retained_zero_lower(token))
    }

    fn alternative(&self, branch: &str) -> Option<NpmAlternative> {
        let branch = npm_strip_build(branch.trim_matches(' '));
        let (normalized, retained_zero_lower) = match self.hyphen.captures(&branch) {
            Some(captures) => self.hyphen_range(&captures)?,
            None => self.comparators(&branch)?,
        };
        Some(NpmAlternative {
            range: js_semver::Range::parse(&normalized).ok()?,
            retained_zero_lower,
        })
    }
}

impl NpmRange {
    fn parse(input: &str) -> Option<Self> {
        if input.len() > 256 {
            return None;
        }
        let patterns = npm_patterns()?;
        let normalized = input
            .split(|ch: char| (ch.is_whitespace() && ch != '\u{0085}') || ch == '\u{feff}')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let mut ranges = normalized
            .split("||")
            .map(|branch| patterns.alternative(branch))
            .collect::<Option<Vec<_>>>()?;
        // npm collapses an OR with an unconstrained branch to that branch,
        // including its default exclusion of prerelease versions.
        if let Some(index) = ranges
            .iter()
            .position(|branch| !branch.retained_zero_lower && branch.range.to_string() == "*")
        {
            ranges = vec![ranges.swap_remove(index)];
        }
        Some(Self(ranges))
    }

    fn matches(&self, published: &str) -> bool {
        // If the publication cannot be interpreted by this parser, do not propose it.
        js_semver::Version::parse(published).map_or(true, |version| {
            self.0.iter().any(|branch| {
                let below_zero_release = (version.major, version.minor, version.patch) == (0, 0, 0)
                    && !version.pre_release.is_empty();
                (!branch.retained_zero_lower || !below_zero_release)
                    && branch.range.satisfies(&version)
            })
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

fn valid_identifier(id: &str, max_len: usize) -> bool {
    !id.is_empty()
        && id.len() <= max_len
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn valid_manifest(path: &str, filename: &str) -> bool {
    path.len() <= 512
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.rsplit('/').next() == Some(filename)
        && !path.split('/').any(|s| matches!(s, "" | "." | ".."))
}

impl Constraint {
    fn parse(
        ecosystem: &str,
        block: Option<String>,
        pin: Option<String>,
        defer: Option<String>,
    ) -> Result<Self, ConfigError> {
        match (ecosystem, block, pin, defer) {
            ("python", Some(s), None, None) if !s.trim().is_empty() => s
                .parse()
                .map(Self::PythonRange)
                .map_err(|_| ConfigError::Exception),
            ("python", None, Some(s), None) => s
                .parse()
                .map(Self::PythonPin)
                .map_err(|_| ConfigError::Exception),
            ("npm", Some(s), None, None) if !s.trim().is_empty() => NpmRange::parse(&s)
                .map(Self::NpmRange)
                .ok_or(ConfigError::Exception),
            ("npm", None, Some(s), None) => {
                node_semver::Version::parse(&s).map_err(|_| ConfigError::Exception)?;
                Ok(Self::NpmPin(s))
            }
            (_, None, None, Some(id)) if valid_identifier(&id, 128) => Ok(Self::Defer(id)),
            _ => Err(ConfigError::Exception),
        }
    }
}

impl RawRule {
    fn validate_metadata(&self, id: &str) -> Result<(), ConfigError> {
        if !valid_identifier(id, 80)
            || self.reason.trim().is_empty()
            || self.reason.len() > 512
            || self.reason.chars().any(char::is_control)
        {
            return Err(ConfigError::Exception);
        }
        let filename = match self.ecosystem.as_str() {
            "python" => "pyproject.toml",
            "npm" => "package.json",
            _ => return Err(ConfigError::Exception),
        };
        if let Some(path) = &self.manifest
            && !valid_manifest(path, filename)
        {
            return Err(ConfigError::Exception);
        }
        Ok(())
    }

    fn validate(self, id: String) -> Result<PackageException, ConfigError> {
        self.validate_metadata(&id)?;
        let package = match self.ecosystem.as_str() {
            "python" => self
                .package
                .parse::<pep508_rs::PackageName>()
                .map_err(|_| ConfigError::Exception)?
                .to_string(),
            "npm" if npm_name(&self.package) => self.package,
            _ => return Err(ConfigError::Exception),
        };
        let constraint = Constraint::parse(&self.ecosystem, self.block, self.pin, self.defer)?;
        let expires = self
            .expires
            .map(|s| s.parse::<Timestamp>())
            .transpose()
            .map_err(|_| ConfigError::Exception)?;
        Ok(PackageException {
            id,
            reason: self.reason,
            expires,
            ecosystem: self.ecosystem,
            package,
            manifest: self.manifest,
            constraint,
        })
    }
}

pub(crate) fn validate(
    raw: BTreeMap<String, RawRule>,
) -> Result<Vec<PackageException>, ConfigError> {
    raw.into_iter()
        .map(|(id, rule)| rule.validate(id))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::Config;
    #[test]
    fn exception_and_advisory_ids_have_distinct_bounds() {
        let config = |id: &str, advisory: &str, manifest: &str| {
            Config::parse(&format!(
                "version: 1\nexceptions:\n  '{id}':\n    ecosystem: npm\n    package: '@org/lib'\n    manifest: '{manifest}'\n    reason: Pending upgrade\n    defer: '{advisory}'"
            ))
        };
        let id = "a".repeat(80);
        let advisory = "b".repeat(128);
        let manifest = "apps/ui/package.json";
        assert!(config(&id, &advisory, manifest).is_ok());
        assert!(config(&format!("{id}x"), &advisory, manifest).is_err());
        assert!(config(&id, &format!("{advisory}x"), manifest).is_err());
        assert!(config(&id, &advisory, "apps/ui/pyproject.toml").is_err());
        assert!(config(&id, &advisory, "apps/../package.json").is_err());
    }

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
    fn a_wildcard_union_still_checks_every_branch() {
        for invalid in ["1.x.3 - 2", "1.2.3 - ==2.3.4", ">=vv1.2.3"] {
            assert!(
                NpmRange::parse(&format!("* || {invalid}")).is_none(),
                "{invalid}"
            );
        }
        let range = NpmRange::parse("v0.0.0 - 1.0.0 || >=2.0.0-beta.1 <2.0.0").unwrap();
        assert!(range.matches("2.0.0-beta.2"));
        assert!(!range.matches("0.0.0-alpha"));
    }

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
