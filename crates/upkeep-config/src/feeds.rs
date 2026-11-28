//! Repository-selected feed aliases; endpoints remain runner controlled.
use crate::ConfigError;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Feeds {
    npm: Routes,
    python: Routes,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Routes {
    default: Option<String>,
    packages: BTreeMap<String, String>,
}
fn alias(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
impl Feeds {
    pub(crate) fn validate(&mut self) -> Result<(), ConfigError> {
        for (python, routes) in [(false, &mut self.npm), (true, &mut self.python)] {
            if routes.default.as_deref().is_some_and(|s| !alias(s)) {
                return Err(ConfigError::FeedRoute);
            }
            let mut normalized = BTreeMap::new();
            for (name, feed) in std::mem::take(&mut routes.packages) {
                if !alias(&feed) {
                    return Err(ConfigError::FeedRoute);
                }
                let key = if python {
                    name.parse::<pep508_rs::PackageName>()
                        .map_err(|_| ConfigError::FeedRoute)?
                        .to_string()
                } else {
                    let part = name.strip_suffix("/*").unwrap_or(&name);
                    let valid = |s: &str| {
                        !s.is_empty()
                            && !s.starts_with('.')
                            && s.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c))
                    };
                    let ok = if let Some(scoped) = part.strip_prefix('@') {
                        scoped.split_once('/').map_or_else(
                            || name.ends_with("/*") && valid(scoped),
                            |(a, b)| valid(a) && valid(b) && !name.ends_with("/*"),
                        )
                    } else {
                        valid(part) && !name.ends_with("/*")
                    };
                    if !ok || name.len() > 214 {
                        return Err(ConfigError::FeedRoute);
                    }
                    name
                };
                if normalized.insert(key, feed).is_some() {
                    return Err(ConfigError::FeedRoute);
                }
            }
            routes.packages = normalized;
        }
        Ok(())
    }
    pub(crate) fn npm_resolver_routes(&self) -> (&str, &BTreeMap<String, String>) {
        (
            self.npm.default.as_deref().unwrap_or("public"),
            &self.npm.packages,
        )
    }
    pub(crate) fn has_private_routes(&self, ecosystem: &str) -> bool {
        let routes = if ecosystem == "npm" {
            &self.npm
        } else {
            &self.python
        };
        routes.default.as_deref().is_some_and(|s| s != "public")
            || routes.packages.values().any(|s| s != "public")
    }
    pub(crate) fn route(&self, ecosystem: &str, name: &str) -> Result<&str, ConfigError> {
        let routes = if ecosystem == "npm" {
            &self.npm
        } else {
            &self.python
        };
        let scope = name
            .strip_prefix('@')
            .and_then(|s| s.split_once('/'))
            .map(|(s, _)| format!("@{s}/*"));
        let exact = routes.packages.get(name);
        let scoped = scope.as_ref().and_then(|s| routes.packages.get(s));
        if exact.is_some() && scoped.is_some() {
            return Err(ConfigError::AmbiguousFeed);
        }
        Ok(exact
            .or(scoped)
            .or(routes.default.as_ref())
            .map_or("public", String::as_str))
    }
}
