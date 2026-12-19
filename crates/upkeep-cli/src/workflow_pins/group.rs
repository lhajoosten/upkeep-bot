//! Atomic GitHub workflow upgrades with complete call-site coverage.
use super::{Delivery, Evidence, Failure, Host, Preview, Workflow, digest, invalid};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GroupEvidence {
    schema_version: u8,
    members: Vec<Member>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    evidence: Evidence,
    call_count: usize,
    current_workflow: String,
    target_workflow: String,
}

#[derive(Serialize)]
struct CallPreview {
    source_path: String,
    line: Option<u64>,
    #[serde(flatten)]
    preview: Preview,
}

#[derive(Serialize)]
pub(super) struct GroupPreview {
    approved_tree: String,
    evidence_sha256: String,
    result_sha256: String,
    members: Vec<CallPreview>,
    files: BTreeMap<String, String>,
    #[serde(skip)]
    changes: BTreeMap<PathBuf, String>,
}

fn same_transition(a: &Evidence, b: &Evidence) -> bool {
    (
        &a.source.repository,
        &a.current_commit,
        &a.current_version,
        &a.target_commit,
        &a.target_version,
    ) == (
        &b.source.repository,
        &b.current_commit,
        &b.current_version,
        &b.target_commit,
        &b.target_version,
    )
}

impl Member {
    fn check(
        &self,
        first: &Evidence,
        repository: Option<&str>,
        base: Option<&str>,
    ) -> Result<(), Failure> {
        let e = &self.evidence;
        e.check(repository, base)?;
        if e.source.host != Host::Github
            || !e.file.starts_with(".github/workflows/")
            || !e.source.path.starts_with(".github/workflows/")
            || !same_transition(e, first)
            || e.approved_tree()? != first.approved_tree()?
            || self.call_count == 0
            || digest(&self.target_workflow) != e.target_file_sha256
        {
            return Err(invalid());
        }
        self.check_interface()
    }

    fn check_interface(&self) -> Result<(), Failure> {
        if !upkeep_managers::workflow_pins::same_github_call_interface(
            &self.current_workflow,
            &self.target_workflow,
        )
        .map_err(|_| invalid())?
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn previews(
        &self,
        files: &BTreeMap<String, Workflow>,
        sha: &str,
    ) -> Result<Vec<CallPreview>, Failure> {
        let e = &self.evidence;
        let file = files.get(&e.file).ok_or_else(invalid)?;
        if digest(file.text()) != e.input_sha256 {
            return Err(invalid());
        }
        let pins = file
            .pins
            .iter()
            .filter(|pin| pin.source.as_ref() == Some(&e.source))
            .collect::<Vec<_>>();
        if pins.len() != self.call_count
            || pins
                .iter()
                .any(|pin| pin.commit.as_deref() != Some(&e.current_commit))
        {
            return Err(invalid());
        }
        pins.into_iter()
            .map(|pin| {
                let mut preview = e.preview_pin(pin, file, sha.to_owned())?;
                // The aggregate patch is constructed once below. Retain only edit evidence.
                preview.changed = String::new();
                Ok(CallPreview {
                    source_path: e.source.path.clone(),
                    line: pin.line,
                    preview,
                })
            })
            .collect()
    }
}

impl GroupEvidence {
    pub(super) fn preview(
        &self,
        files: &BTreeMap<String, Workflow>,
        repository: Option<&str>,
        base: Option<&str>,
        sha: String,
    ) -> Result<GroupPreview, Failure> {
        let first = &self.members.first().ok_or_else(invalid)?.evidence;
        if self.schema_version != 2 || self.members.len() > 64 {
            return Err(invalid());
        }
        let mut covered = BTreeSet::new();
        let mut previews = Vec::new();
        for member in &self.members {
            member.check(first, repository, base)?;
            let e = &member.evidence;
            if !covered.insert((&e.file, &e.source.path)) {
                return Err(invalid());
            }
            previews.extend(member.previews(files, &sha)?);
        }
        let total = files
            .values()
            .flat_map(|file| &file.pins)
            .filter(|pin| {
                pin.source.as_ref().is_some_and(|source| {
                    source.host == Host::Github
                        && source
                            .repository
                            .eq_ignore_ascii_case(&first.source.repository)
                })
            })
            .count();
        if previews.len() != total || !(2..=256).contains(&total) {
            return Err(invalid());
        }
        GroupPreview::new(files, previews, sha, first.approved_tree()?)
    }
}

impl GroupPreview {
    fn new(
        files: &BTreeMap<String, Workflow>,
        mut members: Vec<CallPreview>,
        evidence_sha256: String,
        approved_tree: String,
    ) -> Result<Self, Failure> {
        members.sort_by(|a, b| {
            (&a.preview.file, a.preview.edit.offset).cmp(&(&b.preview.file, b.preview.edit.offset))
        });
        let mut changes = BTreeMap::new();
        // Descending byte offsets preserve the original offsets even when annotations change length.
        for member in members.iter().rev() {
            let member = &member.preview;
            let text = changes
                .entry(PathBuf::from(&member.file))
                .or_insert_with(|| files[&member.file].text().to_owned());
            let edit = &member.edit;
            let range = edit.offset..edit.offset + edit.before.len();
            if text.get(range.clone()) != Some(edit.before.as_str()) {
                return Err(invalid());
            }
            text.replace_range(range, &edit.after);
        }
        let hashes: BTreeMap<String, String> = changes
            .iter()
            .map(|(path, text)| (path.to_string_lossy().into_owned(), digest(text)))
            .collect();
        let result_sha256 = digest(&serde_json::to_string(&hashes).map_err(|_| invalid())?);
        Ok(Self {
            approved_tree,
            evidence_sha256,
            result_sha256,
            members,
            files: hashes,
            changes,
        })
    }

    pub(super) fn delivery<'a>(
        &'a self,
        files: &'a BTreeMap<String, Workflow>,
    ) -> Result<Delivery<'a>, Failure> {
        let first = &self.members.first().ok_or_else(invalid)?.preview;
        let originals = self
            .files
            .keys()
            .map(|path| Ok((path.clone(), files.get(path).ok_or_else(invalid)?.text())))
            .collect::<Result<BTreeMap<_, _>, Failure>>()?;
        let paths = self
            .files
            .keys()
            .map(|path| format!("- `{path}`"))
            .collect::<Vec<_>>()
            .join("\n");
        let body = format!(
            "Update {} workflow calls from `{}` to `{}` atomically.\n\n{}\n\n[Reviewed stable release]({}) · Approved repository tree `{}`\n\nEvidence SHA-256 `{}` · Result SHA-256 `{}`",
            self.members.len(),
            first.current_commit,
            first.target_commit,
            paths,
            first.release,
            self.approved_tree,
            self.evidence_sha256,
            self.result_sha256
        );
        Ok(Delivery {
            primary: first,
            changes: self.changes.clone(),
            originals,
            result: &self.result_sha256,
            body,
        })
    }
}
