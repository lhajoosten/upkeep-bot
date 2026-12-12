//! Fail closed unless the complete uv graph can be tied to a single approved index.
use super::{Change, Failure, fail};
use crate::feeds::Feeds;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) struct Index {
    pub(super) endpoint: String,
    pub(super) cache: PathBuf,
    package: String,
    files: Vec<Value>,
}

impl Index {
    pub(super) fn new(
        changes: &[Change],
        config: &upkeep_config::Config,
        policy: &Feeds,
        cache_root: &Path,
    ) -> Result<Self, Failure> {
        let [change] = changes else {
            return Err(fail("private Python requires one exact pin per project"));
        };
        let package = &change.dep.name;
        let alias = config
            .feed("python", package)
            .map_err(|_| fail("invalid Python route"))?;
        let evidence = change
            .python_evidence
            .ok_or_else(|| fail("plan lacks trusted Python feed evidence"))?;
        let (endpoint, identity) = policy.python_route(alias)?;
        if change.feed != Some(alias) || evidence.route_sha256 != identity {
            return Err(fail("Python feed route changed since planning"));
        }
        let cache = cache_root.join(identity);
        if !cache.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(fail("missing isolated Python feed cache"));
        }
        let body = policy
            .fetch(alias, "python", package)
            .map_err(|_| fail("approved Python feed lookup failed"))?;
        if crate::digest_bytes(&body) != evidence.metadata_sha256 {
            return Err(fail("Python feed metadata changed since planning"));
        }
        upkeep_registry::pypi::parse_simple_releases(package, &body, false)
            .map_err(|_| fail("invalid Python publication metadata"))?;
        #[derive(serde::Deserialize)]
        struct Project {
            files: Vec<Value>,
        }
        let project: Project = serde_json::from_slice(&body)
            .map_err(|_| fail("invalid Python publication metadata"))?;
        Ok(Self {
            endpoint,
            cache,
            package: package.clone(),
            files: project.files,
        })
    }

    fn wheel(&self, version: &str) -> Result<Value, Failure> {
        let filename = format!(
            "{}-{version}-py3-none-any.whl",
            self.package.replace('-', "_")
        );
        let url = format!("{}/{}/{filename}", self.endpoint, self.package);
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

    pub(super) fn verify(&self, manifest: &str, lock: &str, version: &str) -> Result<(), Failure> {
        let project = exact_project(manifest, &self.package, version)?;
        let root = json!({
            "name":project["name"], "version":project["version"], "source":{"virtual":"."},
            "dependencies":[{"name":self.package}],
            "metadata":{"requires-dist":[{"name":self.package,"specifier":format!("=={version}")}]}
        });
        let publication = json!({
            "name":self.package,"version":version,"source":{"registry":self.endpoint},
            "wheels":[self.wheel(version)?]
        });
        // Compare the entire graph, including edge metadata. Unknown source forms,
        // extra packages and hidden resolver settings must never be ignored.
        let expected = json!({
            "version":1,"revision":5,"requires-python":project["requires-python"],
            "package":[root, publication]
        });
        let invalid = || fail("private uv lock differs from the approved index or supported graph");
        let mut actual: Value = toml::from_str(lock).map_err(|_| invalid())?;
        let packages = actual
            .get_mut("package")
            .and_then(Value::as_array_mut)
            .ok_or_else(invalid)?;
        if packages.len() == 2 && packages[1]["source"]["virtual"] == "." {
            packages.swap(0, 1);
        }
        if actual != expected {
            return Err(invalid());
        }
        Ok(())
    }
}

fn exact_project(manifest: &str, package: &str, version: &str) -> Result<Value, Failure> {
    let invalid =
        || fail("private Python supports only a virtual project with one plain exact pin");
    let parsed: Value = toml::from_str(manifest).map_err(|_| invalid())?;
    let project = &parsed["project"];
    let mut expected = json!({"dependencies":[format!("{package}=={version}")]});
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
    use super::{Index, json};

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

    fn approved() -> Index {
        Index {
            endpoint: "https://feed.test/simple".into(),
            cache: Default::default(),
            package: "widget".into(),
            files: vec![json!({
                "filename":"widget-1.0.1-py3-none-any.whl",
                "url":"https://feed.test/simple/widget/widget-1.0.1-py3-none-any.whl",
                "hashes":{"sha256":"a".repeat(64)}
            })],
        }
    }

    #[test]
    fn checks_entire_lock_including_source_and_edges() {
        let index = approved();
        assert!(index.verify(MANIFEST, LOCK, "1.0.1").is_ok());
        for lock in [
            LOCK.replacen("feed.test", "pypi.org", 1),
            LOCK.replace("simple/widget/", "simple/other/"),
            LOCK.replace("sha256:a", "sha256:b"),
            LOCK.replace("wheels =", "dependencies = [{name='extra'}]\nwheels ="),
            LOCK.replace("==1.0.1", ">=1.0.0"),
            format!("{LOCK}\n[[package]]\nname='unexpected'\n"),
        ] {
            assert!(index.verify(MANIFEST, &lock, "1.0.1").is_err());
        }
    }

    #[test]
    fn rejects_other_index_settings_and_ambiguous_or_unapproved_files() {
        let extra = format!("{MANIFEST}\n[[tool.uv.index]]\nurl='https://pypi.org/simple'\n");
        assert!(approved().verify(&extra, LOCK, "1.0.1").is_err());
        let mut index = approved();
        index.files.push(index.files[0].clone());
        assert!(index.verify(MANIFEST, LOCK, "1.0.1").is_err());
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
            assert!(index.verify(MANIFEST, LOCK, "1.0.1").is_err());
        }
    }
}
