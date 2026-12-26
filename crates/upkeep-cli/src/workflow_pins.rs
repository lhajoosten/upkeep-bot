//! Offline planning with separate opt-in delivery of reviewed workflow pins.
mod group;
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
    /// Source TypeScript workflow input. Native pin semantics are unsupported.
    #[arg(long)]
    source: Option<PathBuf>,
    /// Repository-relative Azure pipeline YAML file, repeatable.
    #[arg(long)]
    azure: Vec<String>,
    /// Trusted release evidence outside the checkout.
    #[arg(long, requires = "repository")]
    evidence: Option<PathBuf>,
    /// Runner-confirmed consumer identity, for example owner/repo.
    #[arg(long, requires = "evidence")]
    repository: Option<String>,
    /// Publish one draft via an external GitHub pin authorization.
    #[arg(long, requires = "evidence")]
    publish_github: Option<PathBuf>,
    /// Persist publication intents and verified review receipts on upkeep/state.
    #[arg(long, requires = "publish_github", conflicts_with_all = ["prior_publication", "stage_branch", "resume_branch"])]
    persist_state: bool,
    /// Reconcile an exact interrupted draft without creating a ref or pull request.
    #[arg(long, requires = "persist_state")]
    reconcile_only: bool,
    /// Replay GitHub responses on loopback without credentials.
    #[arg(long, requires = "publish_github")]
    replay_port: Option<u16>,
    #[command(flatten)]
    handoff: crate::branch_handoff::Args,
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
    repository_approval: RepositoryApproval,
}

// A reusable workflow or template can invoke co-located actions and scripts.
// Approval always covers the entire repository at the released commit.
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
        tree: String,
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
        tree: String,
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

    fn approved_tree(&self) -> Result<String, Failure> {
        let approval = &self.repository_approval;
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
            || tree != &approval.tree
        {
            return Err(Failure::new(
                4,
                "workflow pins require explicit approval of the full target repository, commit and tree",
            ));
        }
        Ok(approval.tree.clone())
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
        self.preview_pin(pin, file, evidence_sha256)
    }

    fn preview_pin(
        &self,
        pin: &Pin,
        file: &Workflow,
        evidence_sha256: String,
    ) -> Result<Preview, Failure> {
        let text = file.text();
        let release = self.reference()?;
        let approved_tree = self.approved_tree()?;
        let edit = upkeep_edit::workflow_edit(
            text,
            pin.offset.ok_or_else(invalid)?,
            (&self.current_commit, &self.target_commit),
            (&self.current_version, &self.target_version),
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
            changed,
            tool: self.repository_approval.repository_url.clone(),
            current_commit: self.current_commit.clone(),
            target_commit: self.target_commit.clone(),
            evidence_sha256,
            edit,
        })
    }
}

#[derive(Serialize)]
struct Preview {
    #[serde(skip)]
    changed: String,
    #[serde(skip)]
    tool: String,
    #[serde(skip)]
    current_commit: String,
    #[serde(skip)]
    target_commit: String,
    file: String,
    current_version: String,
    target_version: String,
    release: String,
    approved_tree: String,
    target_file_sha256: String,
    evidence_sha256: String,
    edit: upkeep_edit::WorkflowEdit,
    result_sha256: String,
}

fn external(root: &Path, path: &Path) -> Result<(), Failure> {
    let canonical = |p: &Path| p.canonicalize().map_err(|_| invalid());
    if canonical(path)?.starts_with(canonical(root)?) {
        return Err(invalid());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(untagged)]
enum EvidenceDocument {
    Single(Box<Evidence>),
    Group(group::GroupEvidence),
}

#[derive(Serialize)]
#[serde(untagged)]
enum PlanPreview {
    Single(Preview),
    Group(group::GroupPreview),
}

fn preview(
    args: &Args,
    files: &BTreeMap<String, Workflow>,
    base: Option<&str>,
) -> Result<Option<PlanPreview>, Failure> {
    let Some(path) = &args.evidence else {
        return Ok(None);
    };
    external(&args.path, path)?;
    let bytes = read(path, 2 * 1024 * 1024).map_err(|_| invalid())?;
    let evidence: EvidenceDocument = serde_json::from_slice(&bytes).map_err(|_| {
        Failure::new(
            4,
            "invalid workflow evidence, expected release.tree and explicit repository_approval",
        )
    })?;
    let sha = digest_bytes(&bytes);
    let planned = match evidence {
        EvidenceDocument::Single(evidence) => {
            if bytes.len() > 64 * 1024 {
                return Err(invalid());
            }
            evidence.check(args.repository.as_deref(), base)?;
            PlanPreview::Single(evidence.preview(files, sha)?)
        }
        EvidenceDocument::Group(evidence) => {
            PlanPreview::Group(evidence.preview(files, args.repository.as_deref(), base, sha)?)
        }
    };
    Ok(Some(planned))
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
    preview: Option<PlanPreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation: Option<serde_json::Value>,
}

struct Delivery<'a> {
    primary: &'a Preview,
    changes: BTreeMap<PathBuf, String>,
    originals: BTreeMap<String, &'a str>,
    result: &'a str,
    body: String,
}

fn publish(
    args: &Args,
    files: &BTreeMap<String, Workflow>,
    base: Option<&str>,
    preview: &PlanPreview,
    path: &Path,
) -> Result<serde_json::Value, Failure> {
    external(&args.path, path)?;
    args.handoff.require_external(&args.path)?;
    if let Some(path) = &args.handoff.prior_publication {
        external(&args.path, path)?;
    }
    let Delivery {
        primary,
        changes,
        originals,
        result,
        body,
    } = match preview {
        PlanPreview::Single(preview) => {
            let originals = BTreeMap::from([(
                preview.file.clone(),
                files.get(&preview.file).ok_or_else(invalid)?.text(),
            )]);
            let changes = BTreeMap::from([(PathBuf::from(&preview.file), preview.changed.clone())]);
            let body = format!(
                "Update the pin in `{}` from `{}` to `{}`.\n\n[Reviewed stable release]({}) · Approved repository tree `{}`\n\nEvidence SHA-256 `{}` · Result SHA-256 `{}`",
                preview.file,
                preview.current_commit,
                preview.target_commit,
                preview.release,
                preview.approved_tree,
                preview.evidence_sha256,
                preview.result_sha256
            );
            Delivery {
                primary: preview,
                changes,
                originals,
                result: &preview.result_sha256,
                body,
            }
        }
        PlanPreview::Group(group) => group.delivery(files)?,
    };
    let pin = crate::github::PinRequest {
        repository: args.repository.as_deref().ok_or_else(invalid)?,
        base: base.ok_or_else(invalid)?,
        originals: &originals,
        changes: &changes,
        evidence: &primary.evidence_sha256,
        result,
        tool: &primary.tool,
        current: &primary.current_commit,
        proposed: &primary.target_commit,
        title: format!(
            "chore(ci): update workflow pin from v{} to v{}",
            primary.current_version, primary.target_version
        ),
        body,
    };
    pin.publish(
        path,
        args.replay_port,
        &args.handoff,
        (args.persist_state, args.reconcile_only),
    )
}

fn plan(
    args: &Args,
    inputs: &BTreeMap<String, Workflow>,
    base: Option<&str>,
    complete: bool,
) -> Result<(Option<PlanPreview>, Option<serde_json::Value>), Failure> {
    args.handoff.check(args.publish_github.is_some())?;
    if !complete {
        return Ok((None, None));
    }
    let preview = preview(args, inputs, base)?;
    let publication = match &args.publish_github {
        None => None,
        Some(path) => Some(publish(
            args,
            inputs,
            base,
            preview.as_ref().ok_or_else(invalid)?,
            path,
        )?),
    };
    Ok((preview, publication))
}

pub(super) fn run(args: Args) -> Result<(), Failure> {
    if args.source.is_some() {
        return Err(Failure::new(
            4,
            "TanStack Source TypeScript workflow pins are unsupported",
        ));
    }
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
        .all(|p| matches!(p.status, Status::Pinned | Status::Local));
    let base_revision = revision(&args.path);
    let (preview, publication) = plan(&args, &inputs, base_revision.as_deref(), complete)?;
    let files = inputs
        .iter()
        .map(|(path, file)| {
            (
                path.as_str(),
                File {
                    requires_repository_approval: true,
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
        observation: publication,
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
