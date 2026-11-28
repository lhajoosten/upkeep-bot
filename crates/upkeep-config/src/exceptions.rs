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
    NpmRange(node_semver::Range),
    NpmPin(String),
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
    pub fn restricts_npm(&self, version: &node_semver::Version) -> bool {
        match &self.constraint {
            Constraint::NpmRange(range) => version.satisfies(range),
            Constraint::NpmPin(pin) => *pin != version.to_string(),
            _ => false,
        }
    }
}

fn npm_name(s: &str) -> bool {
    let part = |s: &str| {
        !s.is_empty()
            && !s.starts_with(['.', '_'])
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-~_.".contains(&b))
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
                    Constraint::NpmRange(node_semver::Range::parse(s).map_err(|_| invalid())?)
                }
                ("npm", None, Some(s), None) => Constraint::NpmPin(
                    node_semver::Version::parse(s)
                        .map_err(|_| invalid())?
                        .to_string(),
                ),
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
