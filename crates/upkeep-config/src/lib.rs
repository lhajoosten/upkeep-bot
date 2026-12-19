//! Strict, bounded YAML configuration parsing, independent of process I/O.
mod exceptions;
mod feeds;
mod npm_patterns;
mod policy;
mod rollout;
pub use exceptions::PackageException;
pub use rollout::Rollout;

fn valid_group_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

use policy::Updates;
pub use policy::{Action, Policy, UpdateGroup};
use serde::Deserialize;
use std::path::PathBuf;
use thiserror::Error;

/// Minimal configuration emitted by `upkeep init`.
pub const DEFAULT_CONFIG: &str = "version: 1\nmanagers:\n  - python\n  - npm\n";
/// Maximum UTF-8 configuration size in bytes.
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;

/// Validated manager selection. Construct through `parse` or `default`.
#[derive(Debug)]
pub struct Config {
    managers: Vec<String>,
    exclude_paths: Vec<PathBuf>,
    exceptions: Vec<PackageException>,
    updates: Updates,
    feeds: feeds::Feeds,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: u32,
    #[serde(default)]
    exceptions: std::collections::BTreeMap<String, exceptions::RawRule>,
    #[serde(default = "default_managers")]
    managers: Vec<String>,
    #[serde(default)]
    exclude_paths: Vec<String>,
    #[serde(default)]
    updates: Updates,
    #[serde(default)]
    feeds: feeds::Feeds,
}

fn default_managers() -> Vec<String> {
    vec!["python".to_owned(), "npm".to_owned()]
}

/// Configuration structure or policy validation error.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Input exceeds the documented configuration limit.
    #[error("configuration exceeds the 64 KiB limit")]
    TooLarge,
    /// YAML does not match the schema.
    #[error("invalid configuration: {0}")]
    Syntax(#[from] serde_saphyr::Error),
    /// Schema version is not implemented.
    #[error("unsupported configuration version {0}; use version: 1")]
    Version(u32),
    /// A manager identifier is unsupported.
    #[error("unsupported manager; supported identifiers: python, npm")]
    Manager,
    /// Repeated managers usually indicate a configuration mistake.
    #[error("duplicate manager; list each manager once")]
    DuplicateManager,
    /// Exclusions must be unique, portable repository-relative paths.
    #[error("invalid or duplicate discovery exclusion path")]
    ExclusionPath,
    /// Invalid or duplicated normalized Python policy key.
    #[error("invalid or duplicate Python package override")]
    PackageOverride,
    /// Invalid group name, ecosystem or match pattern.
    #[error("invalid update group name, ecosystem or match pattern")]
    UpdateGroup,
    /// Feed alias or package routing rule is invalid.
    #[error("invalid feed routing configuration")]
    FeedRoute,
    /// More than one package rule matched.
    #[error("ambiguous feed routing rules")]
    AmbiguousFeed,
    /// Invalid package exception, constraint, scope, rationale or expiry.
    #[error("invalid package exception")]
    Exception,
}

fn validate_exclusions(paths: Vec<String>) -> Result<Vec<PathBuf>, ConfigError> {
    if paths.len() > 128 {
        return Err(ConfigError::ExclusionPath);
    }
    let mut validated = std::collections::BTreeSet::new();
    for path in paths {
        let segments = path.split('/');
        if path.len() > 1024
            || segments.clone().any(|segment| {
                segment.is_empty()
                    || matches!(segment, "." | "..")
                    || segment.ends_with(['.', ' '])
                    || segment.chars().any(|c| {
                        c.is_control()
                            || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                    })
            })
            || !validated.insert(PathBuf::from(path))
        {
            return Err(ConfigError::ExclusionPath);
        }
    }
    Ok(validated.into_iter().collect())
}

impl Config {
    /// Parse and validate YAML; unknown fields and duplicate keys are errors.
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let config = upkeep_config::Config::parse("version: 1")?;
    /// assert!(config.python_enabled());
    /// let disabled = upkeep_config::Config::parse("version: 1\nmanagers: []")?;
    /// assert!(!disabled.python_enabled());
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(input: &str) -> Result<Self, ConfigError> {
        if input.len() > MAX_CONFIG_BYTES {
            return Err(ConfigError::TooLarge);
        }
        let options = serde_saphyr::options! {
            with_snippet: false,
            duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
            reject_unsupported_tags: true,
            budget: serde_saphyr::budget! {
                max_depth: 16,
                max_events: 4096,
                max_total_scalar_bytes: MAX_CONFIG_BYTES,
            },
        };
        let mut config: RawConfig = serde_saphyr::from_str_with_options(input, options)?;
        if config.version != 1 {
            return Err(ConfigError::Version(config.version));
        }
        if config
            .managers
            .iter()
            .any(|manager| !matches!(manager.as_str(), "python" | "npm"))
        {
            return Err(ConfigError::Manager);
        }
        if config
            .managers
            .iter()
            .enumerate()
            .any(|(index, manager)| config.managers[..index].contains(manager))
        {
            return Err(ConfigError::DuplicateManager);
        }
        config.updates.normalize()?;
        config.feeds.validate()?;
        Ok(Self {
            managers: config.managers,
            exclude_paths: validate_exclusions(config.exclude_paths)?,
            exceptions: exceptions::validate(config.exceptions)?,
            updates: config.updates,
            feeds: config.feeds,
        })
    }

    /// Explicit repository-relative file or subtree exclusions.
    pub fn exclude_paths(&self) -> &[PathBuf] {
        &self.exclude_paths
    }

    /// Whether this ecosystem has any non-public route, including routes for transitive dependencies.
    pub fn has_private_feeds(&self, ecosystem: &str) -> bool {
        self.feeds.has_private_routes(ecosystem)
    }

    /// Return npm route aliases for constructing a restricted resolver configuration.
    pub fn npm_resolver_routes(&self) -> (&str, &std::collections::BTreeMap<String, String>) {
        self.feeds.npm_resolver_routes()
    }

    /// Select a feed alias without exposing endpoint details.
    pub fn feed(&self, ecosystem: &str, package: &str) -> Result<&str, ConfigError> {
        self.feeds.route(ecosystem, package)
    }

    /// Version exceptions scoped to this package and manifest, in rule-name order.
    pub fn package_exceptions(
        &self,
        ecosystem: &str,
        package: &str,
        manifest: &str,
    ) -> Vec<&PackageException> {
        self.exceptions
            .iter()
            .filter(|r| r.applies(ecosystem, package, manifest))
            .collect()
    }

    /// Return only named update-group rules for one ecosystem, excluding registry and update policy.
    pub fn group_policy(&self, ecosystem: &str) -> std::collections::BTreeMap<&str, &UpdateGroup> {
        self.updates.group_policy(ecosystem)
    }

    /// Matching update group names, in deterministic order. Multiple matches are ambiguous.
    pub fn update_groups(&self, ecosystem: &str, package: &str, manifest: &str) -> Vec<&str> {
        self.updates.groups(ecosystem, package, manifest)
    }

    /// Effective policy for a normalized name in the given manager.
    pub fn policy(&self, manager: &str, name: &str) -> Policy {
        self.updates.effective(manager, name)
    }

    /// Whether Python discovery is enabled. An empty manager list disables it.
    pub fn python_enabled(&self) -> bool {
        self.managers.iter().any(|manager| manager == "python")
    }
    /// Whether npm/TypeScript discovery is enabled.
    pub fn npm_enabled(&self) -> bool {
        self.managers.iter().any(|manager| manager == "npm")
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            managers: default_managers(),
            exclude_paths: Vec::new(),
            exceptions: Vec::new(),
            updates: Updates::default(),
            feeds: feeds::Feeds::default(),
        }
    }
}

// Test setup/assertions intentionally fail fast on unexpected errors.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn discovery_exclusions_require_unique_portable_relative_paths() {
        let config = super::Config::parse(
            "version: 1\nexclude_paths: [tests/fixtures, example/package.json]",
        )
        .unwrap();
        assert_eq!(
            config.exclude_paths(),
            [
                super::PathBuf::from("example/package.json"),
                super::PathBuf::from("tests/fixtures")
            ]
        );
        for value in [
            "['']",
            "['.']",
            "['../fixtures']",
            "['/fixtures']",
            "['C:/fixtures']",
            "['fixtures/*']",
            "['fixtures//nested']",
            "['fixtures/./nested']",
            "['fixtures', 'fixtures']",
        ] {
            assert!(super::Config::parse(&format!("version: 1\nexclude_paths: {value}")).is_err());
        }
    }

    #[test]
    fn generated_configuration_enables_python_and_npm() {
        let config = super::Config::parse(super::DEFAULT_CONFIG).unwrap();
        assert!(config.python_enabled());
        assert!(config.npm_enabled());
    }
    #[test]
    fn rejects_invalid_schema_and_unsupported_managers() {
        for yaml in [
            "version: 2",
            "version: 1\nmanagers: [cargo]",
            "version: 1\nmanager: [python]",
            "version: 1\nmanagers: python",
            "version: 1\nmanagers: [python, python]",
            "version: 1\nversion: 1",
            "version: [",
            "managers: [python]",
            "version: 1\nmanagers: null",
            "version: 1\n---\nversion: 1",
        ] {
            assert!(super::Config::parse(yaml).is_err(), "accepted: {yaml}");
        }
    }

    #[test]
    fn defaults_and_explicit_disable_are_distinct() {
        assert!(super::Config::parse("version: 1").unwrap().python_enabled());
        assert!(
            !super::Config::parse("version: 1\nmanagers: []")
                .unwrap()
                .python_enabled()
        );
    }

    #[test]
    fn rejects_oversized_and_excessively_nested_configuration() {
        assert!(super::Config::parse(&" ".repeat(super::MAX_CONFIG_BYTES + 1)).is_err());
        let nested = format!(
            "version: 1\nmanagers: {}python{}",
            "[".repeat(100),
            "]".repeat(100)
        );
        assert!(super::Config::parse(&nested).is_err());
    }
}
