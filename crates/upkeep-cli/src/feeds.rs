//! Runner-owned mapping from repository aliases to endpoints and credential references.
use super::Failure;
use serde::Deserialize;
use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feed {
    ecosystem: String,
    endpoint: String,
    authorization_env: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Feeds {
    feeds: BTreeMap<String, Feed>,
}
impl Feeds {
    pub(super) fn load(path: Option<&Path>, checkout: &Path) -> Result<Self, Failure> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let resolved = path
            .canonicalize()
            .map_err(|_| Failure::new(4, "cannot access runner feed policy"))?;
        let root = checkout
            .canonicalize()
            .map_err(|_| Failure::new(4, "cannot access repository"))?;
        if resolved.starts_with(root) {
            return Err(Failure::new(
                4,
                "runner feed policy must be outside the repository",
            ));
        }
        let mut data = Vec::new();
        File::open(path)
            .map_err(|_| Failure::new(4, "cannot open runner feed policy"))?
            .take(65537)
            .read_to_end(&mut data)
            .map_err(|_| Failure::new(4, "cannot read runner feed policy"))?;
        if data.len() > 65536 {
            return Err(Failure::new(4, "runner feed policy exceeds 64 KiB"));
        }
        let policy: Self = serde_json::from_slice(&data)
            .map_err(|_| Failure::new(4, "invalid runner feed policy"))?;
        if policy.feeds.contains_key("public") {
            return Err(Failure::new(4, "public feed cannot be overridden"));
        }
        Ok(policy)
    }
    pub(super) fn fetch(
        &self,
        alias: &str,
        ecosystem: &str,
        name: &str,
    ) -> Result<Vec<u8>, Failure> {
        let registry = if ecosystem == "npm" {
            upkeep_registry::fetch::Registry::Npm
        } else {
            upkeep_registry::fetch::Registry::Pypi
        };
        if alias == "public" {
            return registry
                .fetch(name, None)
                .map_err(|e| Failure::new(4, e.to_string()));
        }
        let feed = self
            .feeds
            .get(alias)
            .filter(|f| f.ecosystem == ecosystem)
            .ok_or_else(|| Failure::new(4, "feed alias is not approved for this ecosystem"))?;
        let authorization = feed
            .authorization_env
            .as_ref()
            .map(|key| {
                if key.is_empty()
                    || !key
                        .bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
                {
                    return Err(Failure::new(4, "invalid credential reference"));
                }
                std::env::var(key).map_err(|_| Failure::new(4, "feed credential unavailable"))
            })
            .transpose()?;
        upkeep_registry::fetch::from_endpoint(
            registry,
            name,
            &feed.endpoint,
            authorization.as_deref(),
        )
        .map_err(|e| Failure::new(4, e.to_string()))
    }
}
