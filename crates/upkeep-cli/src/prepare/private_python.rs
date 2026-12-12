//! Fail closed unless the complete uv graph can be tied to a single approved index.
use super::{Change, Entry, Failure, fail};
use crate::feeds::Feeds;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(super) struct Index {
    pub(super) endpoint: String,
    pub(super) cache: PathBuf,
    pub(super) before: Graph,
    pub(super) after: Graph,
}

#[derive(Default)]
pub(super) struct Graph {
    packages: BTreeMap<String, Value>,
}

#[derive(PartialEq)]
struct Pin<'a> {
    version: &'a str,
    metadata: &'a str,
}

// Validate all aliases before the first metadata request. An unchanged direct
// dependency still participates in resolution and requires its own live evidence.
fn planned_pins<'a>(
    entries: &'a [Entry],
    manifest: &Path,
    config: &upkeep_config::Config,
    alias: &str,
    identity: &str,
) -> Result<BTreeMap<&'a str, Pin<'a>>, Failure> {
    let mut pins = BTreeMap::new();
    for entry in entries
        .iter()
        .filter(|e| e.declaration.manifest == manifest)
    {
        let dep = &entry.declaration;
        let evidence = entry
            .python_evidence
            .as_ref()
            .ok_or_else(|| fail("plan lacks trusted Python feed evidence"))?;
        if config.feed("python", &dep.name).ok() != Some(alias)
            || entry.feed.as_deref() != Some(alias)
            || evidence.route_sha256 != identity
        {
            return Err(fail(
                "Python feed route changed or project uses multiple indexes",
            ));
        }
        let version = dep
            .requirement
            .strip_prefix(&dep.name)
            .and_then(|s| s.strip_prefix("=="))
            .ok_or_else(|| fail("private Python requires plain exact pins"))?;
        let pin = Pin {
            version,
            metadata: &evidence.metadata_sha256,
        };
        if pins
            .get(dep.name.as_str())
            .is_some_and(|prior| prior != &pin)
        {
            return Err(fail("ambiguous private Python publication evidence"));
        }
        pins.insert(dep.name.as_str(), pin);
    }
    if pins.is_empty() || pins.len() > 64 {
        return Err(fail(
            "private Python requires 1 to 64 direct pins per project",
        ));
    }
    Ok(pins)
}

impl Index {
    pub(super) fn new(
        changes: &[Change],
        entries: &[Entry],
        config: &upkeep_config::Config,
        policy: &Feeds,
        cache_root: &Path,
    ) -> Result<Self, Failure> {
        let first = changes
            .first()
            .ok_or_else(|| fail("missing Python selection"))?;
        let alias = config
            .feed("python", &first.dep.name)
            .map_err(|_| fail("invalid Python route"))?;
        let (endpoint, identity) = policy.python_route(alias)?;
        let pins = planned_pins(entries, &first.dep.manifest, config, alias, &identity)?;
        let cache = cache_root.join(identity);
        if !cache.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(fail("missing isolated Python feed cache"));
        }
        let mut before = Graph::default();
        let mut after = Graph::default();
        let mut remaining = 32 * 1024 * 1024;
        for (name, pin) in pins {
            let target = changes
                .iter()
                .find(|c| c.dep.name == name)
                .map_or(pin.version, |change| change.target);
            let project = Project::fetch(policy, alias, name, pin.metadata, &mut remaining)?;
            before.insert(&endpoint, name, pin.version, &project)?;
            after.insert(&endpoint, name, target, &project)?;
        }
        Ok(Self {
            endpoint,
            cache,
            before,
            after,
        })
    }
}

#[derive(serde::Deserialize)]
struct Project {
    files: Vec<Value>,
}

impl Project {
    fn fetch(
        policy: &Feeds,
        alias: &str,
        package: &str,
        metadata: &str,
        remaining: &mut usize,
    ) -> Result<Self, Failure> {
        let body = policy
            .fetch(alias, "python", package)
            .map_err(|_| fail("approved Python feed lookup failed"))?;
        *remaining = remaining
            .checked_sub(body.len())
            .ok_or_else(|| fail("private Python project metadata exceeds 32 MiB"))?;
        if crate::digest_bytes(&body) != metadata {
            return Err(fail("Python feed metadata changed since planning"));
        }
        upkeep_registry::pypi::parse_simple_releases(package, &body, false)
            .map_err(|_| fail("invalid Python publication metadata"))?;
        serde_json::from_slice(&body).map_err(|_| fail("invalid Python publication metadata"))
    }

    fn wheel(&self, endpoint: &str, package: &str, version: &str) -> Result<Value, Failure> {
        let filename = format!("{}-{version}-py3-none-any.whl", package.replace('-', "_"));
        let url = format!("{endpoint}/{package}/{filename}");
        let mut matches = self
            .files
            .iter()
            .filter(|file| file["filename"] == filename);
        let invalid = || fail("private Python requires a unique approved wheel with SHA-256");
        let file = matches.next().ok_or_else(invalid)?;
        if matches.next().is_some()
            || file["url"] != url
            || file.get("yanked").is_some_and(|flag| flag != false)
        {
            return Err(invalid());
        }
        let hash = file["hashes"]["sha256"]
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(invalid)?;
        let mut wheel = json!({"url":url,"hash":format!("sha256:{hash}")});
        for key in ["size", "upload-time"] {
            if let Some(value) = file.get(key) {
                wheel[key] = value.clone();
            }
        }
        Ok(wheel)
    }
}

impl Graph {
    fn insert(
        &mut self,
        endpoint: &str,
        name: &str,
        version: &str,
        project: &Project,
    ) -> Result<(), Failure> {
        let wheel = project.wheel(endpoint, name, version)?;
        self.packages.insert(
            name.to_owned(),
            json!({
                "name":name, "version":version, "source":{"registry":endpoint}, "wheels":[wheel]
            }),
        );
        Ok(())
    }

    pub(super) fn verify(&self, manifest: &str, lock: &str) -> Result<(), Failure> {
        let mut dependencies = Vec::new();
        let mut requirements = Vec::new();
        let mut pins = Vec::new();
        for (name, package) in &self.packages {
            let version = package["version"]
                .as_str()
                .ok_or_else(|| fail("missing Python version"))?;
            dependencies.push(json!({"name":name}));
            requirements.push(json!({"name":name,"specifier":format!("=={version}")}));
            pins.push(format!("{name}=={version}"));
        }
        // For prefix names such as foo and foo-bar, name order differs from
        // sorting the full "name==version" requirement strings.
        pins.sort();
        let project = exact_project(manifest, pins)?;
        let root = json!({
            "name":project["name"], "version":project["version"], "source":{"virtual":"."},
            "dependencies":dependencies, "metadata":{"requires-dist":requirements}
        });
        let mut packages: Vec<_> = self.packages.values().cloned().collect();
        packages.push(root);
        packages.sort_by(package_order);
        let expected = json!({
            "version":1,"revision":5,"requires-python":project["requires-python"],
            "package":packages
        });
        // Compare the entire graph, including edge metadata. Unknown source forms,
        // extra packages and hidden resolver settings must never be ignored.
        let invalid = || fail("private uv lock differs from the approved index or supported graph");
        let mut actual: Value = toml::from_str(lock).map_err(|_| invalid())?;
        actual
            .get_mut("package")
            .and_then(Value::as_array_mut)
            .ok_or_else(invalid)?
            .sort_by(package_order);
        if actual != expected {
            return Err(invalid());
        }
        Ok(())
    }
}

fn package_order(a: &Value, b: &Value) -> std::cmp::Ordering {
    a["name"].as_str().cmp(&b["name"].as_str())
}

fn exact_project(manifest: &str, pins: Vec<String>) -> Result<Value, Failure> {
    let invalid = || fail("private Python requires a virtual project with plain exact pins");
    let mut parsed: Value = toml::from_str(manifest).map_err(|_| invalid())?;
    // uv orders root edges by name regardless of the declaration order.
    let project = parsed.get_mut("project").ok_or_else(invalid)?;
    project
        .get_mut("dependencies")
        .and_then(Value::as_array_mut)
        .ok_or_else(invalid)?
        .sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    let mut expected = json!({"dependencies":pins});
    for key in ["name", "version", "requires-python"] {
        expected[key] = Value::String(project[key].as_str().ok_or_else(invalid)?.to_owned());
    }
    if parsed != json!({"project":expected}) {
        return Err(invalid());
    }
    Ok(expected)
}

#[cfg(test)]
mod tests {
    use super::{Graph, Project, json};

    const MANIFEST: &str = r#"[project]
name = "app"
version = "1.0"
requires-python = ">=3.11"
dependencies = ["widget==1.0.1"]
"#;
    const LOCK: &str = r#"version = 1
revision = 5
requires-python = ">=3.11"

[[package]]
name = "widget"
version = "1.0.1"
source = { registry = "https://feed.test/simple" }
wheels = [{ url = "https://feed.test/simple/widget/widget-1.0.1-py3-none-any.whl", hash = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }]

[[package]]
name = "app"
version = "1.0"
source = { virtual = "." }
dependencies = [{ name = "widget" }]

[package.metadata]
requires-dist = [{ name = "widget", specifier = "==1.0.1" }]
"#;

    fn approved() -> Project {
        Project {
            files: vec![json!({
                "filename":"widget-1.0.1-py3-none-any.whl",
                "url":"https://feed.test/simple/widget/widget-1.0.1-py3-none-any.whl",
                "hashes":{"sha256":"a".repeat(64)}
            })],
        }
    }

    fn verify(project: &Project, manifest: &str, lock: &str) -> Result<(), super::Failure> {
        let mut graph = Graph::default();
        graph.insert("https://feed.test/simple", "widget", "1.0.1", project)?;
        graph.verify(manifest, lock)
    }

    #[test]
    fn preflights_all_planned_routes_and_counts_distinct_packages()
    -> Result<(), Box<dyn std::error::Error>> {
        let config =
            upkeep_config::Config::parse("version: 1\nfeeds:\n  python:\n    default: internal\n")?;
        let entry = |name: &str, digest: &str| {
            serde_json::from_value::<super::Entry>(json!({
                "declaration": {
                    "manifest": "pyproject.toml", "group":"project", "name":name,
                    "ecosystem":"python", "requirement":format!("{name}==1.0.0"), "constraint":"==1.0.0"
                },
                "action":"update_candidate", "matched_groups":[], "feed":"internal",
                "python_evidence":{"route_sha256":"index","metadata_sha256":digest}
            }))
        };
        let verify = |entries: &[super::Entry]| {
            super::planned_pins(
                entries,
                std::path::Path::new("pyproject.toml"),
                &config,
                "internal",
                "index",
            )
            .map(|pins| pins.len())
        };
        let mut entries = (0..64)
            .map(|id| entry(&format!("pkg-{id}"), "one"))
            .collect::<Result<Vec<_>, _>>()?;
        entries.push(entry("pkg-0", "one")?);
        assert!(matches!(verify(&entries), Ok(64)));
        entries.push(entry("pkg-0", "stale")?);
        assert!(verify(&entries).is_err());
        entries.pop();
        entries.push(entry("pkg-64", "one")?);
        assert!(verify(&entries).is_err());
        entries.pop();
        entries[63].feed = Some("public".to_owned());
        assert!(verify(&entries).is_err());
        entries[63] = entry("pkg-63", "one")?;
        entries[63].python_evidence = None;
        assert!(verify(&entries).is_err());
        Ok(())
    }

    #[test]
    fn verifies_unchanged_siblings_in_unsorted_projects() -> Result<(), &'static str> {
        let endpoint = "https://feed.test/simple";
        let mut graph = Graph::default();
        graph
            .insert(endpoint, "widget", "1.0.1", &approved())
            .map_err(|_| "widget")?;
        let mut sibling = approved();
        sibling.files[0]["filename"] = json!("widget_extra-1.0.1-py3-none-any.whl");
        sibling.files[0]["url"] =
            json!("https://feed.test/simple/widget-extra/widget_extra-1.0.1-py3-none-any.whl");
        graph
            .insert(endpoint, "widget-extra", "1.0.1", &sibling)
            .map_err(|_| "sibling")?;
        let manifest = MANIFEST.replace(
            r#""widget==1.0.1""#,
            r#""widget-extra==1.0.1", "widget==1.0.1""#,
        );
        let lock = LOCK
            .replace(
                r#"[{ name = "widget" }]"#,
                r#"[{ name = "widget" }, { name = "widget-extra" }]"#,
            )
            .replace(
                r#"specifier = "==1.0.1" }]"#,
                r#"specifier = "==1.0.1" }, { name = "widget-extra", specifier = "==1.0.1" }]"#,
            );
        let lock = format!(
            r#"{lock}
[[package]]
name = "widget-extra"
version = "1.0.1"
source = {{ registry = "{endpoint}" }}
wheels = [{{ url = "{endpoint}/widget-extra/widget_extra-1.0.1-py3-none-any.whl", hash = "sha256:{}" }}]
"#,
            "a".repeat(64)
        );
        assert!(graph.verify(&manifest, &lock).is_ok());
        assert!(graph.verify(MANIFEST, &lock).is_err());
        let stale = lock.replace("widget-extra/widget_extra-", "other/widget_extra-");
        assert!(graph.verify(&manifest, &stale).is_err());
        let changed = manifest.replace("widget-extra==1.0.1", "widget-extra==1.0.2");
        assert!(graph.verify(&changed, &lock).is_err());
        Ok(())
    }

    #[test]
    fn checks_entire_lock_including_source_and_edges() {
        let index = approved();
        assert!(verify(&index, MANIFEST, LOCK).is_ok());
        for lock in [
            LOCK.replacen("feed.test", "pypi.org", 1),
            LOCK.replace("simple/widget/", "simple/other/"),
            LOCK.replace("sha256:a", "sha256:b"),
            LOCK.replace("wheels =", "dependencies = [{name='extra'}]\nwheels ="),
            LOCK.replace("==1.0.1", ">=1.0.0"),
            format!("{LOCK}\n[[package]]\nname='unexpected'\n"),
        ] {
            assert!(verify(&index, MANIFEST, &lock).is_err());
        }
    }

    #[test]
    fn rejects_other_index_settings_and_ambiguous_or_unapproved_files() {
        let extra = format!("{MANIFEST}\n[[tool.uv.index]]\nurl='https://pypi.org/simple'\n");
        assert!(verify(&approved(), &extra, LOCK).is_err());
        let mut index = approved();
        index.files.push(index.files[0].clone());
        assert!(verify(&index, MANIFEST, LOCK).is_err());
        for (field, value) in [
            ("yanked", json!(true)),
            ("hashes", json!({})),
            (
                "url",
                json!("https://feed.test/simple/widget/widget-1.0.1-py3-none-any.whl?token=value"),
            ),
        ] {
            let mut index = approved();
            index.files[0][field] = value;
            assert!(verify(&index, MANIFEST, LOCK).is_err());
        }
    }
}
