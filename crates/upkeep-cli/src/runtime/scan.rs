//! Decode full Trivy image reports. Image config digests differ from FROM index digests.
use super::{Approval, BTreeSet, Deserialize, Failure, Path, Receipt, digest_bytes, invalid, read};
use crate::advisories::Severity;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Scan {
    schema_version: u32,
    artifact_type: String,
    metadata: Metadata,
    trivy: Scanner,
    results: Vec<Packages>,
}

#[derive(Deserialize)]
struct Scanner {
    #[serde(rename = "Version")]
    version: String,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(rename = "ImageID")]
    image: String,
    #[serde(rename = "ImageConfig")]
    config: Config,
}

#[derive(Deserialize)]
struct Config {
    os: String,
    architecture: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Packages {
    class: String,
    packages: Vec<Package>,
    #[serde(default)]
    vulnerabilities: Vec<Finding>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Package {
    name: String,
    #[serde(rename = "ID")]
    id: String,
    version: String,
    release: Option<String>,
    epoch: Option<u64>,
    arch: Option<String>,
    analyzed_by: Option<String>,
}

struct Installed<'a> {
    id: &'a str,
    version: String,
}

impl Package {
    // Trivy's RPM analyzer uses version-release.arch for ID while its
    // vulnerability detector uses epoch:version-release for InstalledVersion.
    fn installed(&self) -> Result<Installed<'_>, Failure> {
        let version = match self.release.as_deref() {
            Some(release) if !release.is_empty() => format!("{}-{release}", self.version),
            _ => self.version.clone(),
        };
        let installed = match self.epoch {
            Some(epoch) if epoch != 0 => format!("{epoch}:{version}"),
            _ => version.clone(),
        };
        let expected = if self.analyzed_by.as_deref() == Some("rpm") {
            format!("{}@{version}.{}", self.name, self.rpm_arch()?)
        } else {
            format!("{}@{installed}", self.name)
        };
        if self.id != expected {
            return Err(invalid("inconsistent runtime package identity"));
        }
        Ok(Installed {
            id: &self.id,
            version: installed,
        })
    }

    fn rpm_arch(&self) -> Result<&str, Failure> {
        if self.release.as_deref().is_none_or(str::is_empty) {
            return Err(invalid("missing RPM release"));
        }
        match self.arch.as_deref() {
            // Trivy reports an empty RPM architecture as "None" but uses the
            // original empty string in the ID (e.g. gpg-pubkey).
            Some("None") => Ok(""),
            Some(arch @ ("x86_64" | "noarch")) => Ok(arch),
            _ => Err(invalid("unsupported RPM architecture for linux/amd64")),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Finding {
    #[serde(rename = "VulnerabilityID")]
    id: String,
    pkg_name: String,
    #[serde(rename = "PkgID")]
    pkg_id: String,
    installed_version: String,
    #[serde(rename = "Severity")]
    _severity: Severity,
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
}

impl Packages {
    fn inventory(&self) -> Result<BTreeMap<&str, Installed<'_>>, Failure> {
        if self.class != "os-pkgs" || self.packages.is_empty() || self.packages.len() > 16_384 {
            return Err(invalid("expected a complete OS package inventory"));
        }
        let mut installed = BTreeMap::new();
        for p in &self.packages {
            if !identifier(&p.name)
                || p.version.is_empty()
                || installed.insert(p.name.as_str(), p.installed()?).is_some()
            {
                return Err(invalid("invalid or duplicate runtime package"));
            }
        }
        Ok(installed)
    }

    fn findings(&self) -> Result<BTreeSet<String>, Failure> {
        let installed = self.inventory()?;
        let mut ids = BTreeSet::new();
        for v in &self.vulnerabilities {
            if !identifier(&v.id)
                || !installed
                    .get(v.pkg_name.as_str())
                    .is_some_and(|p| p.id == v.pkg_id && p.version == v.installed_version)
                || !ids.insert(format!("{}:{}", v.pkg_name, v.id))
                || ids.len() > 4096
            {
                return Err(invalid("invalid, duplicate or excessive runtime findings"));
            }
        }
        Ok(ids)
    }
}

impl Scan {
    fn checked(&self, receipt: &Receipt) -> Result<BTreeSet<String>, Failure> {
        let platform = format!(
            "{}/{}",
            self.metadata.config.os, self.metadata.config.architecture
        );
        if self.schema_version != 2
            || self.artifact_type != "container_image"
            || platform != receipt.snapshot.platform
            || self.metadata.image != receipt.image
            || !identifier(&self.trivy.version)
            || self.trivy.version != receipt.snapshot.scanner_version
        {
            return Err(invalid(
                "Trivy image identity, scanner or platform mismatch",
            ));
        }
        let [packages] = &self.results[..] else {
            return Err(invalid("expected exactly one Trivy OS package result"));
        };
        packages.findings()
    }
}

pub(super) fn findings(
    dir: &Path,
    approval: &Approval,
    receipt: &Receipt,
    candidate: bool,
) -> Result<BTreeSet<String>, Failure> {
    let (name, image, patch) = if candidate {
        (
            "after.json",
            &approval.after_image,
            Some(&approval.patch_sha256),
        )
    } else {
        ("before.json", &approval.before_image, None)
    };
    if !receipt.smoke_passed
        || receipt.base_revision != approval.base_revision
        || receipt.patch_sha256.as_ref() != patch
        || &receipt.image != image
        || receipt.snapshot != approval.snapshot
    {
        return Err(invalid(
            "unverified runtime smoke test or mismatched build receipt",
        ));
    }
    let bytes = read(&dir.join(name), 32 * 1024 * 1024)?;
    if digest_bytes(&bytes) != receipt.scan_sha256 {
        return Err(invalid("runtime scan differs from the trusted receipt"));
    }
    let scan: Scan =
        serde_json::from_slice(&bytes).map_err(|_| invalid("invalid Trivy image scan"))?;
    scan.checked(receipt)
}
