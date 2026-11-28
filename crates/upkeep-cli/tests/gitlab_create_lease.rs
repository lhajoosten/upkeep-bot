//! Exercise the Git create-only lease against an actual local receive-pack.
#![allow(clippy::unwrap_used)]
use std::{
    path::Path,
    process::{Command, Output, Stdio},
    thread,
};

fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Upkeep")
        .env("GIT_AUTHOR_EMAIL", "upkeep@example.invalid")
        .env("GIT_COMMITTER_NAME", "Upkeep")
        .env("GIT_COMMITTER_EMAIL", "upkeep@example.invalid")
        .env("GIT_AUTHOR_DATE", "@1700000000 +0000")
        .env("GIT_COMMITTER_DATE", "@1700000000 +0000")
        .stdin(Stdio::null())
        .args(args)
        .output()
        .unwrap()
}
fn checked(dir: &Path, args: &[&str]) -> Output {
    let out = git(dir, args);
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}
fn is_new_branch(out: &Output) -> bool {
    out.status.success()
        && String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|line| line.starts_with("*\t") && line.ends_with("\t[new branch]"))
}
#[test]
fn empty_lease_only_accepts_a_new_ref_even_for_same_object_or_race() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let remote = root.join("remote.git");
    let local = root.join("local");
    std::fs::create_dir(&local).unwrap();
    checked(
        root,
        &["init", "--bare", "--template=", remote.to_str().unwrap()],
    );
    checked(&local, &["init", "--template="]);
    checked(&local, &["commit", "--allow-empty", "-m", "base"]);
    let dest = remote.to_str().unwrap();
    let push = [
        "push",
        "--porcelain",
        "--force-with-lease=refs/heads/upkeep/test:",
        dest,
        "HEAD:refs/heads/upkeep/test",
    ];
    let first = checked(&local, &push);
    assert!(is_new_branch(&first));
    let same = git(&local, &push);
    assert!(same.status.success());
    assert!(
        String::from_utf8_lossy(&same.stdout)
            .lines()
            .any(|line| line.starts_with("=\t"))
    );
    assert!(
        !is_new_branch(&same),
        "an up-to-date ref must never count as creation"
    );
    checked(&local, &["commit", "--allow-empty", "-m", "different"]);
    let occupied = git(&local, &push);
    assert!(!occupied.status.success());
    let race = [
        "push",
        "--porcelain",
        "--force-with-lease=refs/heads/upkeep/race:",
        dest,
        "HEAD:refs/heads/upkeep/race",
    ];
    let (a, b) = thread::scope(|scope| {
        let a = scope.spawn(|| git(&local, &race));
        let b = scope.spawn(|| git(&local, &race));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(
        usize::from(is_new_branch(&a)) + usize::from(is_new_branch(&b)),
        1
    );
}

#[test]
fn plumbing_constructs_deterministic_single_parent_tree_preserving_modes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    checked(root, &["init", "--template="]);
    std::fs::write(root.join("manifest"), "old\n").unwrap();
    std::fs::write(root.join("untouched"), "keep\n").unwrap();
    checked(root, &["add", "--", "manifest", "untouched"]);
    checked(root, &["update-index", "--chmod=+x", "manifest"]);
    checked(root, &["commit", "-m", "base"]);
    let base = String::from_utf8(checked(root, &["rev-parse", "HEAD"]).stdout).unwrap();
    let base = base.trim();
    std::fs::write(root.join("manifest"), "verified\n").unwrap();
    let blob = String::from_utf8(checked(root, &["hash-object", "-w", "manifest"]).stdout).unwrap();
    checked(
        root,
        &[
            "update-index",
            "--cacheinfo",
            &format!("100755,{},manifest", blob.trim()),
        ],
    );
    let tree = String::from_utf8(checked(root, &["write-tree"]).stdout).unwrap();
    let tree = tree.trim();
    let commit = || {
        String::from_utf8(
            checked(root, &["commit-tree", tree, "-p", base, "-m", "candidate"]).stdout,
        )
        .unwrap()
    };
    let one = commit();
    assert_eq!(one, commit());
    let parsed = String::from_utf8(checked(root, &["cat-file", "-p", one.trim()]).stdout).unwrap();
    assert!(parsed.starts_with(&format!("tree {tree}\nparent {base}\n")));
    assert_eq!(
        parsed
            .lines()
            .filter(|line| line.starts_with("parent "))
            .count(),
        1
    );
    let entries = String::from_utf8(checked(root, &["ls-tree", tree]).stdout).unwrap();
    assert!(
        entries
            .lines()
            .any(|line| line.starts_with("100755 blob ") && line.ends_with("\tmanifest"))
    );
    assert!(
        entries
            .lines()
            .any(|line| line.starts_with("100644 blob ") && line.ends_with("\tuntouched"))
    );
    assert_eq!(
        checked(root, &["show", &format!("{}:manifest", one.trim())]).stdout,
        b"verified\n"
    );
    assert_eq!(
        checked(root, &["show", &format!("{}:untouched", one.trim())]).stdout,
        b"keep\n"
    );
}
