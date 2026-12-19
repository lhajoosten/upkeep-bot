//! Repository-wide update policy with exact package overrides.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Action for a classified update.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Include in a proposed change.
    Propose,
    /// Show for manual review.
    Report,
    /// Exclude from proposals and report the policy decision.
    Skip,
}

/// Effective policy after merging repository defaults and exact package overrides.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    /// First numeric release component.
    pub major: Action,
    /// Second numeric release component.
    pub minor: Action,
    /// Third numeric release component.
    pub patch: Action,
    /// Nonstandard or ambiguous transitions.
    pub other: Action,
    /// Consider preview releases.
    pub prereleases: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            major: Action::Report,
            minor: Action::Propose,
            patch: Action::Propose,
            other: Action::Report,
            prereleases: false,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Overrides {
    major: Option<Action>,
    minor: Option<Action>,
    patch: Option<Action>,
    other: Option<Action>,
    prereleases: Option<bool>,
}
impl Overrides {
    fn apply(&self, base: Policy) -> Policy {
        Policy {
            major: self.major.unwrap_or(base.major),
            minor: self.minor.unwrap_or(base.minor),
            patch: self.patch.unwrap_or(base.patch),
            other: self.other.unwrap_or(base.other),
            prereleases: self.prereleases.unwrap_or(base.prereleases),
        }
    }
}

/// Policy fields accepted under the updates configuration key.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Updates {
    defaults: Overrides,
    python: BTreeMap<String, Overrides>,
    npm: BTreeMap<String, Overrides>,
    groups: BTreeMap<String, UpdateGroup>,
}

/// Validated package and manifest selectors for a named update group.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateGroup {
    ecosystem: String,
    packages: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    manifests: Vec<String>,
}

fn matches(pattern: &str, value: &str) -> bool {
    match pattern.split_once('*') {
        Some((prefix, suffix)) => value
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.ends_with(suffix)),
        None => pattern == value,
    }
}

impl Updates {
    pub(super) fn normalize(&mut self) -> Result<(), super::ConfigError> {
        for (name, group) in &self.groups {
            if !super::valid_group_name(name)
                || !matches!(group.ecosystem.as_str(), "python" | "npm")
                || group.packages.is_empty()
                || group
                    .packages
                    .iter()
                    .chain(&group.exclude)
                    .chain(&group.manifests)
                    .any(|p| {
                        p.is_empty()
                            || p.len() > 512
                            || p.matches('*').count() > 1
                            || p.contains(['?', '[', ']'])
                            || p.chars().any(char::is_control)
                    })
            {
                return Err(super::ConfigError::UpdateGroup);
            }
        }
        for (name, rule) in std::mem::take(&mut self.python) {
            let name: pep508_rs::PackageName = name
                .parse()
                .map_err(|_| super::ConfigError::PackageOverride)?;
            if self.python.insert(name.to_string(), rule).is_some() {
                return Err(super::ConfigError::PackageOverride);
            }
        }
        Ok(())
    }

    pub(super) fn group_policy(&self, ecosystem: &str) -> BTreeMap<&str, &UpdateGroup> {
        self.groups
            .iter()
            .filter(|(_, group)| group.ecosystem == ecosystem)
            .map(|(name, group)| (name.as_str(), group))
            .collect()
    }

    pub(super) fn groups(&self, ecosystem: &str, package: &str, manifest: &str) -> Vec<&str> {
        self.groups
            .iter()
            .filter(|(_, g)| {
                g.ecosystem == ecosystem
                    && g.packages.iter().any(|p| matches(p, package))
                    && !g.exclude.iter().any(|p| matches(p, package))
                    && (g.manifests.is_empty() || g.manifests.iter().any(|p| matches(p, manifest)))
            })
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub(super) fn effective(&self, manager: &str, name: &str) -> Policy {
        let base = self.defaults.apply(Policy::default());
        match manager {
            "npm" => self.npm.get(name),
            "python" => self.python.get(name),
            _ => None,
        }
        .map_or(base, |rule| rule.apply(base))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    #[test]
    fn overrides_inherit_defaults_and_use_canonical_python_names() -> Result<(), crate::ConfigError>
    {
        let config = Config::parse(
            "version: 1\nupdates:\n  defaults:\n    minor: skip\n  python:\n    Some_Package:\n      patch: report\n",
        )?;
        let policy = config.policy("python", "some-package");
        assert_eq!(policy.minor, Action::Skip);
        assert_eq!(policy.patch, Action::Report);
        assert_eq!(config.policy("npm", "some-package").patch, Action::Propose);
        assert!(
            Config::parse("version: 1\nupdates:\n  python:\n    some.pkg: {}\n    some-pkg: {}\n")
                .is_err()
        );
        assert!(Config::parse("version: 1\nupdates:\n  defaults:\n    major: merge\n").is_err());
        Ok(())
    }
}
