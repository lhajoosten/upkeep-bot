//! Offline, report-only planning from runner-reviewed release evidence.
use super::{Failure, digest, digest_bytes, plan::revision, pr_context::read};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};
use upkeep_managers::workflow_pins::{Host, Pin, Source, Status, Workflow, discover};

#[derive(clap::Args)]
pub(super) struct Args {
    /// Consumer root. GitHub discovery checks .github/workflows.
    #[arg(long, default_value = ".")]
    path: PathBuf,
    /// Repository-relative Azure pipeline YAML file, repeatable.
    #[arg(long)]
    azure: Vec<String>,
    /// Trusted single-target release evidence outside the checkout.
    #[arg(long, requires = "repository")]
    evidence: Option<PathBuf>,
    /// Runner-confirmed consumer identity, for example owner/repo.
    #[arg(long, requires = "evidence")]
    repository: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    schema_version: u8,
    repository: String,
    base_revision: String,
    file: String,
    input_sha256: String,
    source: Source,
    current_commit: String,
    current_version: String,
    target_commit: String,
    target_version: String,
    target_file_sha256: String,
    release: Release,
    repository_approval: Option<RepositoryApproval>,
}

// Explicit runner approval for all files reachable through an Azure resource ref.
// Even a single template can check out its own repository and invoke other files.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RepositoryApproval {
    repository_url: String,
    commit: String,
    tree: String,
    approved: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Release {
    Github {
        resolved_commit: String,
        tree: Option<String>,
        immutable: bool,
        draft: bool,
        prerelease: bool,
        tag_name: String,
        html_url: String,
    },
    AzureManifest {
        commit: String,
        version: String,
        organization: String,
        reviewed: bool,
        manifest_sha256: String,
        tree: Option<String>,
    },
}

fn invalid() -> Failure {
    Failure::new(
        4,
        "workflow evidence is invalid, stale, unverified or ambiguous",
    )
}

fn hex(value: &str, size: usize) -> bool {
    value.len() == size
        && value.bytes().all(|c| c.is_ascii_hexdigit())
        && value.bytes().any(|c| c != b'0')
}

fn stable(value: &str) -> Result<Version, Failure> {
    let version = Version::parse(value).map_err(|_| invalid())?;
    if !version.build.is_empty() || !version.pre.is_empty() {
        return Err(invalid());
    }
    Ok(version)
}

fn identity(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl Evidence {
    fn check(&self, repository: Option<&str>, base: Option<&str>) -> Result<(), Failure> {
        if self.schema_version != 1
            || repository != Some(&self.repository)
            || base != Some(&self.base_revision)
            || !hex(&self.target_commit, 40)
            || self
                .target_commit
                .eq_ignore_ascii_case(&self.current_commit)
            || !hex(&self.target_file_sha256, 64)
            || stable(&self.target_version)? <= stable(&self.current_version)?
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn reference(&self) -> Result<String, Failure> {
        let repo = &self.source.repository;
        match (&self.source.host, &self.release) {
            (
                Host::Github,
                Release::Github {
                    resolved_commit,
                    immutable: true,
                    draft: false,
                    prerelease: false,
                    tag_name,
                    html_url,
                    ..
                },
            ) if resolved_commit == &self.target_commit
                && tag_name == &format!("v{}", self.target_version)
                && html_url == &format!("https://github.com/{repo}/releases/tag/{tag_name}") =>
            {
                Ok(html_url.clone())
            }
            (
                Host::AzureRepos,
                Release::AzureManifest {
                    commit,
                    version,
                    organization,
                    reviewed: true,
                    manifest_sha256,
                    ..
                },
            ) if commit == &self.target_commit
                && version == &self.target_version
                && identity(organization)
                && hex(manifest_sha256, 64) =>
            {
                let (project, name) = repo.split_once('/').ok_or_else(invalid)?;
                Ok(format!(
                    "https://dev.azure.com/{organization}/{project}/_git/{name}/commit/{}",
                    self.target_commit
                ))
            }
            _ => Err(invalid()),
        }
    }

    fn approved_tree(&self, file: &Workflow) -> Result<Option<String>, Failure> {
        if !file.requires_repository_approval {
            return Ok(None);
        }
        let missing = || {
            Failure::new(
                4,
                "Azure repository refs require explicit approval of the full target commit and tree",
            )
        };
        let approval = self.repository_approval.as_ref().ok_or_else(missing)?;
        let repo = &self.source.repository;
        let (url, tree) = match &self.release {
            Release::Github { tree, .. } => (format!("https://github.com/{repo}"), tree),
            Release::AzureManifest {
                organization, tree, ..
            } => {
                let (project, name) = repo.split_once('/').ok_or_else(invalid)?;
                (
                    format!("https://dev.azure.com/{organization}/{project}/_git/{name}"),
                    tree,
                )
            }
        };
        if !approval.approved
            || approval.repository_url != url
            || approval.commit != self.target_commit
            || !hex(&approval.tree, 40)
            || tree.as_ref() != Some(&approval.tree)
        {
            return Err(missing());
        }
        Ok(Some(approval.tree.clone()))
    }

    fn selected<'a>(
        &self,
        files: &'a BTreeMap<String, Workflow>,
    ) -> Result<(&'a Pin, &'a Workflow), Failure> {
        let file = files.get(&self.file).ok_or_else(invalid)?;
        let mut candidates = file
            .pins
            .iter()
            .filter(|pin| pin.source.as_ref() == Some(&self.source));
        let pin = candidates.next().ok_or_else(invalid)?;
        if candidates.next().is_some()
            || pin.commit.as_deref() != Some(&self.current_commit)
            || digest(file.text()) != self.input_sha256
        {
            return Err(invalid());
        }
        Ok((pin, file))
    }

    fn preview(
        &self,
        files: &BTreeMap<String, Workflow>,
        evidence_sha256: String,
    ) -> Result<Preview, Failure> {
        let (pin, file) = self.selected(files)?;
        let text = file.text();
        let release = self.reference()?;
        let approved_tree = self.approved_tree(file)?;
        let edit = upkeep_edit::workflow_edit(
            text,
            pin.offset.ok_or_else(invalid)?,
            &self.current_commit,
            &self.target_commit,
            &self.current_version,
            &self.target_version,
        )
        .map_err(|_| invalid())?;
        let mut changed = text.to_owned();
        changed.replace_range(edit.offset..edit.offset + edit.before.len(), &edit.after);
        Ok(Preview {
            file: self.file.clone(),
            release,
            approved_tree,
            current_version: self.current_version.clone(),
            target_version: self.target_version.clone(),
            target_file_sha256: self.target_file_sha256.clone(),
            result_sha256: digest(&changed),
            evidence_sha256,
            edit,
        })
    }
}

#[derive(Serialize)]
struct Preview {
    file: String,
    current_version: String,
    target_version: String,
    release: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    approved_tree: Option<String>,
    target_file_sha256: String,
    evidence_sha256: String,
    edit: upkeep_edit::WorkflowEdit,
    result_sha256: String,
}

fn preview(
    args: &Args,
    files: &BTreeMap<String, Workflow>,
    base: Option<&str>,
) -> Result<Option<Preview>, Failure> {
    let Some(path) = &args.evidence else {
        return Ok(None);
    };
    let canonical = |p: &Path| p.canonicalize().map_err(|_| invalid());
    if canonical(path)?.starts_with(canonical(&args.path)?) {
        return Err(invalid());
    }
    let bytes = read(path, 64 * 1024).map_err(|_| invalid())?;
    let evidence: Evidence = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    evidence.check(args.repository.as_deref(), base)?;
    Ok(Some(evidence.preview(files, digest_bytes(&bytes))?))
}

#[derive(Serialize)]
struct File<'a> {
    requires_repository_approval: bool,
    input_sha256: String,
    pins: &'a [Pin],
}

#[derive(Serialize)]
struct Report<'a> {
    schema_version: u8,
    complete: bool,
    repository: Option<String>,
    base_revision: Option<String>,
    files: BTreeMap<&'a str, File<'a>>,
    preview: Option<Preview>,
}

pub(super) fn run(args: Args) -> Result<(), Failure> {
    if let Some(repository) = &args.repository
        && (!(2..=3).contains(&repository.split('/').count())
            || !repository.split('/').all(identity))
    {
        return Err(invalid());
    }
    let inputs = discover(&args.path, &args.azure).map_err(|e| Failure::new(4, e.to_string()))?;
    let complete = inputs
        .values()
        .flat_map(|f| &f.pins)
        .all(|p| p.status == Status::Pinned);
    let base_revision = revision(&args.path);
    let preview = if complete {
        preview(&args, &inputs, base_revision.as_deref())?
    } else {
        None
    };
    let files = inputs
        .iter()
        .map(|(path, file)| {
            (
                path.as_str(),
                File {
                    requires_repository_approval: file.requires_repository_approval,
                    input_sha256: digest(file.text()),
                    pins: &file.pins,
                },
            )
        })
        .collect();
    let report = Report {
        schema_version: 1,
        complete,
        repository: args.repository,
        base_revision,
        files,
        preview,
    };
    serde_json::to_writer_pretty(io::stdout().lock(), &report)
        .map_err(|_| Failure::new(1, "cannot write workflow inventory"))?;
    if !complete {
        return Err(Failure::new(
            4,
            "floating or unsupported workflow references, see inventory",
        ));
    }
    Ok(())
}
