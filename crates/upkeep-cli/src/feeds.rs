//! Runner-owned mapping from repository aliases to endpoints and credential references.
use super::Failure;
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

/// Only digests leave the host-side registry client.
#[derive(Clone, Deserialize, Serialize)]
pub(super) struct PythonEvidence {
    pub(super) route_sha256: String,
    pub(super) metadata_sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feed {
    ecosystem: String,
    endpoint: String,
    authorization_env: Option<String>,
    protocol: Option<String>,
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
        let data = read_policy(path, checkout)?;
        let policy: Self = serde_json::from_slice(&data)
            .map_err(|_| Failure::new(4, "invalid runner feed policy"))?;
        if policy.feeds.contains_key("public") {
            return Err(Failure::new(4, "public feed cannot be overridden"));
        }
        let mut references = BTreeSet::new();
        for feed in policy.feeds.values() {
            if !matches!(
                (feed.ecosystem.as_str(), feed.protocol.as_deref()),
                ("npm", None | Some("npm"))
                    | ("python", None | Some("warehouse") | Some("simple-json"))
            ) {
                return Err(Failure::new(4, "invalid feed protocol"));
            }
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
    pub(super) fn npm_endpoint(&self, alias: &str) -> Result<String, Failure> {
        let endpoint = if alias == "public" {
            "https://registry.npmjs.org"
        } else {
            &self
                .feeds
                .get(alias)
                .filter(|f| f.ecosystem == "npm")
                .ok_or_else(|| Failure::new(4, "feed alias is not approved for npm"))?
                .endpoint
        };
        Self::validated_endpoint(endpoint)
    }
    pub(super) fn python_route(&self, alias: &str) -> Result<(String, String), Failure> {
        let feed = self
            .feeds
            .get(alias)
            .filter(|f| f.ecosystem == "python" && f.protocol.as_deref() == Some("simple-json"))
            .ok_or_else(|| {
                Failure::new(5, "private Python preparation requires a Simple JSON route")
            })?;
        let endpoint = Self::validated_endpoint(&feed.endpoint)?;
        if endpoint != feed.endpoint.trim_end_matches('/') {
            return Err(Failure::new(
                5,
                "private Python resolver requires a canonical index URL",
            ));
        }
        let identity = serde_json::to_vec(&(alias, &endpoint, &feed.authorization_env))
            .map_err(|_| Failure::new(5, "invalid Python route"))?;
        Ok((endpoint, super::digest_bytes(&identity)))
    }
    fn validated_endpoint(endpoint: &str) -> Result<String, Failure> {
        let parsed =
            url::Url::parse(endpoint).map_err(|_| Failure::new(4, "invalid feed endpoint"))?;
        let loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]"));
        if !(parsed.scheme() == "https" || parsed.scheme() == "http" && loopback)
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(Failure::new(4, "invalid feed endpoint"));
        }
        Ok(parsed.as_str().trim_end_matches('/').to_owned())
    }
    pub(super) fn python_simple(&self, alias: &str) -> Result<bool, Failure> {
        if alias == "public" {
            return Ok(false);
        }
        Ok(self
            .feeds
            .get(alias)
            .filter(|f| f.ecosystem == "python")
            .is_some_and(|feed| feed.protocol.as_deref() == Some("simple-json")))
    }
    pub(super) fn fetch(
        &self,
        alias: &str,
        ecosystem: &str,
        name: &str,
    ) -> Result<Vec<u8>, Failure> {
        let registry = if ecosystem == "python" && self.python_simple(alias)? {
            upkeep_registry::fetch::Registry::PythonSimple
        } else if ecosystem == "npm" {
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

/// Bind every configured npm route, including those reached only transitively.
pub(super) fn npm_routes_identity(
    config: &upkeep_config::Config,
    policy: &Feeds,
) -> Result<String, Failure> {
    let (default, routes) = config.npm_resolver_routes();
    let mut endpoints = BTreeMap::new();
    endpoints.insert(default, policy.npm_endpoint(default)?);
    for alias in routes.values() {
        endpoints.insert(alias.as_str(), policy.npm_endpoint(alias)?);
    }
    let encoded =
        serde_json::to_vec(&endpoints).map_err(|_| Failure::new(4, "invalid feed policy"))?;
    Ok(super::digest_bytes(&encoded))
}

/// Hash only the selected publication, independent of unrelated packument changes.
pub(super) fn npm_publication_identity(
    name: &str,
    version: &str,
    body: &[u8],
) -> Result<String, Failure> {
    let invalid = || Failure::new(4, "npm publication evidence unavailable");
    let metadata: serde_json::Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    if metadata.get("name").and_then(serde_json::Value::as_str) != Some(name) {
        return Err(invalid());
    }
    let publication = metadata
        .get("versions")
        .and_then(|v| v.get(version))
        .ok_or_else(invalid)?;
    let dist = publication.get("dist").ok_or_else(invalid)?;
    let tarball = dist
        .get("tarball")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(invalid)?;
    let integrity = dist
        .get("integrity")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(invalid)?;
    let empty = serde_json::json!({});
    let dependencies = publication.get("dependencies").unwrap_or(&empty);
    let optional = publication.get("optionalDependencies").unwrap_or(&empty);
    let peer = publication.get("peerDependencies").unwrap_or(&empty);
    let bundled = publication
        .get("bundleDependencies")
        .or_else(|| publication.get("bundledDependencies"));
    let value = serde_json::to_vec(&(
        name,
        version,
        tarball,
        integrity,
        dependencies,
        optional,
        peer,
        bundled,
    ))
    .map_err(|_| invalid())?;
    Ok(super::digest_bytes(&value))
}

fn policy_path(path: &Path, checkout: &Path) -> Result<PathBuf, Failure> {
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
    resolve_external(lexical, &root)
}
fn resolve_external(lexical: PathBuf, root: &Path) -> Result<PathBuf, Failure> {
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
    Ok(resolved)
}
/// Require a regular runner input outside the checkout, without symlink traversal.
/// Callers must bound the read and map policy diagnostics for other input types.
pub(super) fn open_runner_file(path: &Path, checkout: &Path) -> Result<cap_std::fs::File, Failure> {
    let resolved = policy_path(path, checkout)?;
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
    Ok(file)
}

fn read_policy(path: &Path, checkout: &Path) -> Result<Vec<u8>, Failure> {
    let mut data = Vec::new();
    open_runner_file(path, checkout)?
        .take(65537)
        .read_to_end(&mut data)
        .map_err(|_| Failure::new(4, "cannot read runner feed policy"))?;
    if data.len() > 65536 {
        return Err(Failure::new(4, "runner feed policy exceeds 64 KiB"));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::npm_publication_identity;

    #[test]
    fn selected_publication_identity_ignores_unrelated_metadata()
    -> Result<(), Box<dyn std::error::Error>> {
        let original = br#"{"name":"widget","versions":{"1.0.1":{"dist":{"tarball":"https://feed.test/widget.tgz","integrity":"sha512-a"}}}}"#;
        let reordered = br#"{"versions":{"2.0.0":{},"1.0.1":{"dist":{"integrity":"sha512-a","tarball":"https://feed.test/widget.tgz"}}},"name":"widget"}"#;
        let changed = br#"{"name":"widget","versions":{"1.0.1":{"dist":{"tarball":"https://feed.test/widget.tgz","integrity":"sha512-b"}}}}"#;
        assert_eq!(
            npm_publication_identity("widget", "1.0.1", original).map_err(|_| "invalid fixture")?,
            npm_publication_identity("widget", "1.0.1", reordered)
                .map_err(|_| "invalid fixture")?
        );
        assert_ne!(
            npm_publication_identity("widget", "1.0.1", original).map_err(|_| "invalid fixture")?,
            npm_publication_identity("widget", "1.0.1", changed).map_err(|_| "invalid fixture")?
        );
        assert!(npm_publication_identity("other", "1.0.1", original).is_err());
        Ok(())
    }
}
