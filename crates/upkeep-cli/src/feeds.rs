//! Runner-owned mapping from repository aliases to endpoints and credential references.
use super::Failure;
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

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
        // Reject checkout-controlled paths before resolving symlinks. Canonicalizing first
        // would let a repository symlink point at an operator-owned policy.
        let absolute = std::path::absolute(path)
            .map_err(|_| Failure::new(4, "cannot access runner feed policy"))?;
        let mut lexical = PathBuf::new();
        for part in absolute.components() {
            match part {
                Component::ParentDir => {
                    return Err(Failure::new(
                        4,
                        "runner feed policy path cannot contain parent traversal",
                    ));
                }
                Component::CurDir => {}
                _ => lexical.push(part.as_os_str()),
            }
        }
        let root = checkout
            .canonicalize()
            .map_err(|_| Failure::new(4, "cannot access repository"))?;
        if lexical.starts_with(&root) {
            return Err(Failure::new(
                4,
                "runner feed policy must be outside the repository",
            ));
        }
        let mut prefix = PathBuf::new();
        for component in lexical.components() {
            prefix.push(component.as_os_str());
            if fs::symlink_metadata(&prefix).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(Failure::new(
                    4,
                    "runner feed policy path cannot contain symlinks",
                ));
            }
        }
        if !fs::symlink_metadata(&lexical).is_ok_and(|m| m.file_type().is_file()) {
            return Err(Failure::new(4, "runner feed policy must be a regular file"));
        }
        let resolved = lexical
            .canonicalize()
            .map_err(|_| Failure::new(4, "cannot access runner feed policy"))?;
        if resolved.starts_with(root) {
            return Err(Failure::new(
                4,
                "runner feed policy must be outside the repository",
            ));
        }
        let mut data = Vec::new();
        if !fs::symlink_metadata(&resolved).is_ok_and(|m| m.file_type().is_file()) {
            return Err(Failure::new(4, "runner feed policy must be a regular file"));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let parent = resolved
            .parent()
            .ok_or_else(|| Failure::new(4, "cannot open runner feed policy"))?;
        let name = resolved
            .file_name()
            .ok_or_else(|| Failure::new(4, "cannot open runner feed policy"))?;
        let directory = Dir::open_ambient_dir(parent, ambient_authority())
            .map_err(|_| Failure::new(4, "cannot open runner feed policy"))?;
        let file = directory
            .open_with(name, &options)
            .map_err(|_| Failure::new(4, "cannot open runner feed policy"))?;
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return Err(Failure::new(4, "runner feed policy must be a regular file"));
        }
        file.take(65537)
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
        let mut references = BTreeSet::new();
        for feed in policy.feeds.values() {
            if let Some(reference) = &feed.authorization_env
                && !references.insert(reference)
            {
                return Err(Failure::new(
                    4,
                    "runner feed policy reuses a credential reference across feeds",
                ));
            }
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
        let body = upkeep_registry::fetch::from_endpoint(
            registry,
            name,
            &feed.endpoint,
            authorization.as_deref(),
        )
        .map_err(|e| Failure::new(4, e.to_string()))?;
        if let Some(credential) = authorization.as_deref() {
            reject_credential_reflection(&body, credential)?;
        }
        Ok(body)
    }
}

// Inspect decoded JSON keys and string values before any metadata is interpreted or emitted.
// Reject the entire response; changing an identity would select a different release.
fn reject_credential_reflection(body: &[u8], authorization: &str) -> Result<(), Failure> {
    let value: serde_json::Value = serde_json::from_slice(body)
        .map_err(|_| Failure::new(4, "invalid authenticated registry metadata"))?;
    let mut secrets = vec![authorization];
    secrets.extend(authorization.split_whitespace().skip(1));
    secrets.retain(|s| !s.is_empty());
    fn contains(value: &serde_json::Value, secrets: &[&str]) -> bool {
        let reflected = |s: &str| secrets.iter().any(|secret| s.contains(secret));
        match value {
            serde_json::Value::String(s) => reflected(s),
            serde_json::Value::Array(values) => values.iter().any(|v| contains(v, secrets)),
            serde_json::Value::Object(values) => values
                .iter()
                .any(|(key, value)| reflected(key) || contains(value, secrets)),
            _ => false,
        }
    }
    if contains(&value, &secrets) {
        return Err(Failure::new(
            4,
            "registry metadata contains credential material",
        ));
    }
    Ok(())
}
