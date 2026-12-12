//! Offline public npm evidence for a single approved workspace update.
use crate::{Failure, feeds};
use std::{
    io::Read,
    path::{Path, PathBuf},
};
use upkeep_registry::{MAX_METADATA_BYTES, github::Releases, npm};

#[derive(clap::Args)]
pub(super) struct Options {
    /// Runner-owned full public npm metadata for the selected package, outside the checkout.
    #[arg(long, requires = "github_releases")]
    npm_metadata: Option<PathBuf>,
    /// Trusted GitHub release evidence for offline matching, outside the checkout.
    #[arg(long, requires = "npm_metadata")]
    github_releases: Option<PathBuf>,
}

impl Options {
    pub(super) fn match_target(
        &self,
        checkout: &Path,
        package: &str,
        target: &str,
    ) -> Result<Option<String>, Failure> {
        let (Some(metadata), Some(snapshot)) = (&self.npm_metadata, &self.github_releases) else {
            return Ok(None);
        };
        let body = read(metadata, checkout)?;
        validate_public_target(&body, package, target)?;
        let github = Releases::parse(&read(snapshot, checkout)?)
            .map_err(|_| Failure::new(5, "invalid GitHub releases snapshot"))?;
        let releases = npm::parse_with_releases(package, &body, &github)
            .map_err(|_| Failure::new(5, "invalid public npm metadata"))?;
        let release = releases
            .into_iter()
            .find(|r| r.published_version == target)
            .ok_or_else(|| Failure::new(5, "missing npm target release"))?;
        Ok(release
            .release_notes
            .as_deref()
            .and_then(upkeep_registry::review_link))
    }
}

fn read(path: &Path, checkout: &Path) -> Result<Vec<u8>, Failure> {
    let invalid = || {
        Failure::new(
            5,
            "require a regular release input outside the checkout (8 MiB maximum)",
        )
    };
    let mut data = Vec::new();
    feeds::open_runner_file(path, checkout)
        .map_err(|_| invalid())?
        .take(MAX_METADATA_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| invalid())?;
    if data.len() > MAX_METADATA_BYTES {
        return Err(invalid());
    }
    Ok(data)
}

// The runner vouches for metadata provenance. Reject private routes and stale records
// before looking up any links. The tarball URL is compared as data and never fetched.
fn validate_public_target(body: &[u8], name: &str, version: &str) -> Result<(), Failure> {
    let invalid = || Failure::new(5, "expected the exact target in public npm metadata");
    let metadata: serde_json::Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    let record = &metadata["versions"][version];
    let basename = name.rsplit_once('/').map_or(name, |(_, leaf)| leaf);
    let public = format!("https://registry.npmjs.org/{name}/-/{basename}-{version}.tgz");
    if metadata["name"] != name
        || record["name"] != name
        || record["version"] != version
        || record["dist"]["tarball"] != public
        || [&metadata, record]
            .iter()
            .any(|entry| entry.get("private").is_some_and(|flag| flag != false))
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io};

    #[test]
    fn exact_public_target_uses_only_matching_evidence() -> io::Result<()> {
        let runner = tempfile::tempdir()?;
        let checkout = tempfile::tempdir()?;
        let metadata = runner.path().join("metadata.json");
        let snapshot = runner.path().join("github.json");
        let evidence = Options {
            npm_metadata: Some(metadata.clone()),
            github_releases: Some(snapshot.clone()),
        };
        let package = "@scope/web";
        let record = serde_json::json!({
            "name":package, "time":{}, "versions":{"1.0.1":{
                "name":package,"version":"1.0.1",
                "dist":{"tarball":"https://registry.npmjs.org/@scope/web/-/web-1.0.1.tgz"},
                "repository":{"url":"git+https://github.com/sample/web.git"}
            }}
        });
        fs::write(&metadata, record.to_string())?;
        let lookup = || evidence.match_target(checkout.path(), package, "1.0.1");
        let write_snapshot = |tags: &[&str]| {
            fs::write(
                &snapshot,
                serde_json::json!({
                    "schema_version":1,"unavailable":[],"rate_limited":false,
                    "sources":{"sample/web":{"commit":null,"entries":tags,"rejected":0}}
                })
                .to_string(),
            )
        };
        write_snapshot(&["v1.0.0", "v1.0.1"])?;
        assert!(
            matches!(lookup(), Ok(Some(link)) if link == "https://github.com/sample/web/releases/tag/v1.0.1")
        );
        assert!(
            evidence
                .match_target(checkout.path(), package, "1.0.2")
                .is_err()
        );
        assert!(
            evidence
                .match_target(checkout.path(), "other", "1.0.1")
                .is_err()
        );
        write_snapshot(&["v1.0.0"])?;
        assert!(matches!(lookup(), Ok(None)));
        write_snapshot(&["v1.0.1", "1.0.1"])?;
        assert!(matches!(lookup(), Ok(None)));
        fs::write(&snapshot, b"invalid")?;
        assert!(lookup().is_err());
        let mut private = record;
        private["versions"]["1.0.1"]["dist"]["tarball"] = "https://private.example/web.tgz".into();
        assert!(validate_public_target(private.to_string().as_bytes(), package, "1.0.1").is_err());
        Ok(())
    }

    #[test]
    fn both_inputs_require_bounded_runner_files() -> io::Result<()> {
        let checkout = tempfile::tempdir()?;
        let inside = checkout.path().join("repo.json");
        fs::write(&inside, "[]")?;
        assert!(read(&inside, checkout.path()).is_err());
        let runner = tempfile::tempdir()?;
        assert!(read(runner.path(), checkout.path()).is_err());
        let large = runner.path().join("large.json");
        fs::File::create(&large)?.set_len(MAX_METADATA_BYTES as u64 + 1)?;
        assert!(read(&large, checkout.path()).is_err());
        #[cfg(unix)]
        {
            let link = runner.path().join("link");
            std::os::unix::fs::symlink(&inside, &link)?;
            assert!(read(&link, checkout.path()).is_err());
        }
        Ok(())
    }
}
