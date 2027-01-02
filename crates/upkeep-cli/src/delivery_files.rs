//! Reconstruct reviewed file edits against the exact Git base in an isolated index.
use super::{
    Failure, digest_bytes,
    pr_context::{Prepared, read},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) fn git(path: &Path, args: &[&str]) -> Result<Vec<u8>, Failure> {
    let result = Command::new("git")
        .current_dir(path)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .args(args)
        .output()
        .map_err(|_| Failure::new(5, "could not run Git for delivery verification"))?;
    if !result.status.success() {
        return Err(Failure::new(
            5,
            "could not verify or apply the patch against its recorded Git base",
        ));
    }
    Ok(result.stdout)
}

fn relative(path: &Path) -> Result<&str, Failure> {
    path.to_str()
        .filter(|p| {
            !p.is_empty()
                && !p.contains('\\')
                && !p.chars().any(char::is_control)
                && path
                    .components()
                    .all(|c| matches!(c, Component::Normal(s) if !s.eq_ignore_ascii_case(".git")))
        })
        .ok_or_else(|| Failure::new(5, "invalid verified file path"))
}

fn expected(report: &Prepared) -> Result<BTreeSet<PathBuf>, Failure> {
    if let Some(member) = report.updates.first()
        && member.lockfile.ends_with("pnpm-lock.yaml")
    {
        for path in report.files.keys() {
            relative(path)?;
        }
        return super::pnpm::delivery_paths(report, member);
    }
    if let [member] = &report.updates[..]
        && member.lockfile.ends_with("Cargo.lock")
    {
        for path in report.files.keys() {
            relative(path)?;
        }
        return super::cargo_workspace::delivery_paths(report, member);
    }
    registry_paths(report)
}

fn registry_paths(report: &Prepared) -> Result<BTreeSet<PathBuf>, Failure> {
    let mut paths = BTreeSet::new();
    if report.runtime {
        paths.insert(PathBuf::from("Dockerfile"));
    }
    for member in &report.updates {
        let manifest = &member.declaration.manifest;
        let (name, lock) = match member.declaration.ecosystem {
            upkeep_core::Ecosystem::Npm => ("package.json", "package-lock.json"),
            upkeep_core::Ecosystem::Python => ("pyproject.toml", "uv.lock"),
            upkeep_core::Ecosystem::Cargo => {
                return Err(Failure::new(5, "use dedicated Cargo delivery evidence"));
            }
        };
        if manifest.file_name().and_then(|s| s.to_str()) != Some(name)
            || member.lockfile != manifest.with_file_name(lock)
        {
            return Err(Failure::new(5, "invalid manifest or lockfile ownership"));
        }
        relative(manifest)?;
        paths.insert(manifest.clone());
        paths.insert(member.lockfile.clone());
    }
    if paths.len() > 512 || paths.iter().ne(report.files.keys()) {
        return Err(Failure::new(
            5,
            "regenerate preparation evidence with verified file digests",
        ));
    }
    Ok(paths)
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Validate resolver-produced file contents without tools or credentials in the container.
pub(crate) fn embedded(report: &Prepared) -> Result<Option<BTreeMap<PathBuf, String>>, Failure> {
    if !report.files.values().any(|f| f.content.is_some()) {
        return Ok(None);
    }
    let mut changes = BTreeMap::new();
    for path in expected(report)? {
        let file = &report.files[&path];
        if !valid_digest(&file.before) {
            return Err(Failure::new(5, "invalid base file digest"));
        }
        match &file.content {
            Some(content)
                if file.before != file.after
                    && content.len() <= 1024 * 1024
                    && digest_bytes(content.as_bytes()) == file.after =>
            {
                changes.insert(path, content.clone());
            }
            None if file.before == file.after => {}
            _ => {
                return Err(Failure::new(
                    5,
                    "delivery content differs from verified file evidence",
                ));
            }
        }
    }
    Ok(Some(changes))
}
pub(super) fn verified_patch(
    repo: &Path,
    report: &Prepared,
    patch: &Path,
) -> Result<BTreeMap<PathBuf, String>, Failure> {
    let recorded = embedded(report)?;
    let changes = apply(repo, report, patch)?;
    if changes.is_empty() || recorded.is_some_and(|files| files != changes) {
        return Err(Failure::new(
            5,
            "embedded delivery content differs from verified patch",
        ));
    }
    Ok(changes)
}

pub(crate) fn apply(
    repo: &Path,
    report: &Prepared,
    patch: &Path,
) -> Result<BTreeMap<PathBuf, String>, Failure> {
    let scratch =
        tempfile::tempdir().map_err(|_| Failure::new(5, "cannot stage delivery verification"))?;
    let work = scratch.path().join("project");
    fs::create_dir(&work)
        .map_err(|_| Failure::new(5, "cannot create isolated delivery directory"))?;
    git(&work, &["init", "-q", "--template="])?;
    stage_base(repo, report, &work)?;
    git(&work, &["add", "--", "."])?;
    let tree = git(&work, &["write-tree"])?;
    let tree = std::str::from_utf8(&tree)
        .map_err(|_| Failure::new(5, "invalid Git tree"))?
        .trim();
    apply_patch(&work, scratch.path(), report, patch)?;
    let modified = git(
        &work,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            tree,
            "--",
        ],
    )?;
    verified_changes(&work, report, &modified)
}

fn verify_workspace(work: &Path, report: &Prepared) -> Result<(), Failure> {
    for member in &report.updates {
        if member.lockfile.ends_with("pnpm-lock.yaml") {
            super::pnpm::verify_delivery(work, report, member)?;
        }
    }
    if let [member] = &report.updates[..]
        && member.lockfile.ends_with("Cargo.lock")
    {
        super::cargo_workspace::verify_delivery(work, report, member)?;
    }
    Ok(())
}

fn stage_base(repo: &Path, report: &Prepared, work: &Path) -> Result<(), Failure> {
    let mut total = 0;
    for path in expected(report)? {
        let contents = base_blob(repo, report, &path, &mut total)?;
        let staged = work.join(&path);
        fs::create_dir_all(
            staged
                .parent()
                .ok_or_else(|| Failure::new(5, "invalid path"))?,
        )
        .and_then(|()| fs::write(staged, contents))
        .map_err(|_| Failure::new(5, "cannot stage base files"))?;
    }
    Ok(())
}

pub(super) fn base_blob(
    repo: &Path,
    report: &Prepared,
    path: &Path,
    total: &mut usize,
) -> Result<Vec<u8>, Failure> {
    let name = relative(path)?;
    let meta = git(repo, &["ls-tree", "-z", &report.base_revision, "--", name])?;
    if !meta.starts_with(b"100644 blob ") && !meta.starts_with(b"100755 blob ") {
        return Err(Failure::new(
            5,
            "expected a committed regular manifest or lockfile",
        ));
    }
    let object = format!("{}:{name}", report.base_revision);
    let size = git(repo, &["cat-file", "-s", &object])?;
    let size = std::str::from_utf8(&size)
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|n| *n <= 1024 * 1024)
        .ok_or_else(|| Failure::new(5, "delivery input exceeds file limit"))?;
    *total += size;
    if *total > 32 * 1024 * 1024 {
        return Err(Failure::new(5, "delivery files exceed 32 MiB"));
    }
    let contents = git(repo, &["cat-file", "blob", &object])?;
    if digest_bytes(&contents) != report.files[path].before {
        return Err(Failure::new(
            5,
            "prepared bytes differ from the committed base",
        ));
    }
    Ok(contents)
}

fn apply_patch(
    work: &Path,
    scratch: &Path,
    report: &Prepared,
    patch: &Path,
) -> Result<(), Failure> {
    let bytes = read(patch, 32 * 1024 * 1024)?;
    if digest_bytes(&bytes) != report.patch_sha256 {
        return Err(Failure::new(
            5,
            "patch changed during delivery verification",
        ));
    }
    fs::write(scratch.join("input.patch"), bytes)
        .map_err(|_| Failure::new(5, "cannot stage patch"))?;
    if !git(work, &["apply", "--summary", "../input.patch"])?.is_empty() {
        return Err(Failure::new(
            5,
            "delivery patch contains file creation, deletion, rename or mode changes",
        ));
    }
    git(
        work,
        &["apply", "--index", "--whitespace=nowarn", "../input.patch"],
    )?;
    Ok(())
}

fn verified_changes(
    work: &Path,
    report: &Prepared,
    modified: &[u8],
) -> Result<BTreeMap<PathBuf, String>, Failure> {
    let mut changes = BTreeMap::new();
    for raw in modified.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let path =
            Path::new(std::str::from_utf8(raw).map_err(|_| Failure::new(5, "invalid patch path"))?);
        let evidence = report
            .files
            .get(path)
            .filter(|f| f.before != f.after)
            .ok_or_else(|| Failure::new(5, "patch modifies an unexpected file"))?;
        let body = read(&work.join(path), 1024 * 1024)?;
        if digest_bytes(&body) != evidence.after {
            return Err(Failure::new(
                5,
                "patch result differs from verified resolution",
            ));
        }
        changes.insert(
            path.to_owned(),
            String::from_utf8(body).map_err(|_| Failure::new(5, "non-UTF8 delivery content"))?,
        );
    }
    if changes.is_empty()
        || changes.len()
            != report
                .files
                .values()
                .filter(|f| f.before != f.after)
                .count()
    {
        return Err(Failure::new(5, "incomplete delivery patch"));
    }
    verify_workspace(work, report)?;
    Ok(changes)
}
