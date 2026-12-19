"""Rehearse grouped pnpm preparation with a real dependency that ships agent skills.

Run with the verified pnpm 12.30.0+ resolver image ID and its exact version.
The fixture uses public npm packages and disposable local checkouts and caches.
"""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from github_pnpm import Project
from github_pnpm_tools import supports_skill_control
from github_uv_cache import seed_container, seed_pnpm
from github_workspace_inputs import WorkspaceSelection

WORKSPACE = '''permissions:
  "@tanstack/react-router":
    skills: true
skills:
  dirs: [.agents/skills, ../unexpected-skills]
'''
CANDIDATE = {
    "kind": "pnpm_group", "manifest": "package.json", "group": "dependencies",
    "package": "react", "target": "19.2.1", "update_group": "react",
    "packages": ["react", "react-dom"],
}


def run(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, timeout=300)


def install(project, cache, image, options, skills="[]"):
    args = seed_container(project, cache)
    if "--offline" in options:
        args.extend(["--network", "none"])
    run(*args, "-e", f"PNPM_CONFIG_SKILLS_DIRS={skills}", "-e", "XDG_CACHE_HOME=/seed/cache",
        "-e", "CI=true", "--entrypoint", "pnpm", image, "install", "--ignore-scripts",
        "--ignore-pnpmfile", "--store-dir=/seed/store", "--registry=https://registry.npmjs.org",
        "--config.trust-lockfile=false", *options)


def fixture(directory, image, version):
    repo, cache = directory / "repo", directory / "initial-cache"
    repo.mkdir()
    cache.mkdir()
    manifest = {
        "name": "fixture", "private": True, "packageManager": f"pnpm@{version}",
        "dependencies": {"react": "19.2.0", "react-dom": "19.2.0", "@tanstack/react-router": "1.171.0"},
        "scripts": {"preinstall": "exit 93", "postinstall": "exit 94"},
    }
    owner = repo / "package.json"
    owner.write_text(json.dumps(manifest) + "\n")
    (repo / "pnpm-workspace.yaml").write_text(WORKSPACE)
    install(repo, cache, image, ["--lockfile-only", "--no-frozen-lockfile"])
    # Retain exact react-dom, but make React a compatible-range member of the group.
    manifest["dependencies"]["react"] = "^19.2.0"
    owner.write_text(json.dumps(manifest) + "\n")
    install(repo, cache, image, ["--lockfile-only", "--no-frozen-lockfile"])
    (repo / "upkeep.yaml").write_text("version: 1\nupdates:\n  groups:\n    react:\n      ecosystem: npm\n      packages: [react, react-dom]\n")
    run("git", "init", "-q", "--template=", cwd=repo)
    run("git", "add", ".", cwd=repo)
    run("git", "-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid",
        "commit", "-qm", "skill workspace", cwd=repo)
    return repo, cache, run("git", "rev-parse", "HEAD", cwd=repo).decode().strip()


def positive_control(repo, cache, directory, image):
    control = directory / "control"
    shutil.copytree(repo, control, ignore=shutil.ignore_patterns(".git"))
    install(control, cache, image, ["--frozen-lockfile"], skills='[".agents/skills"]')
    assert (control / ".agents/skills/react-router/SKILL.md").is_file(), "fixture package must expose a real linkable skill"


def verify_no_links(project):
    assert (project / "pnpm-workspace.yaml").read_text() == WORKSPACE
    for path in (project / ".agents", project.parent / "unexpected-skills"):
        assert not path.exists() and not path.is_symlink()


def rehearse(cli, image, version, directory):
    repo, initial, base = fixture(directory, image, version)
    positive_control(repo, initial, directory, image)
    evidence = directory / "evidence"
    evidence.mkdir()
    project = Project.select(cli, WorkspaceSelection(repo, "", evidence, CANDIDATE, ["package.json"]))
    assert project is not None, "group must remain eligible"
    seed, cache = directory / "seed-project", directory / "cache"
    seed_pnpm(image, project, seed, cache)
    verify_no_links(seed)
    patch = directory / "update.patch"
    report = json.loads(run(*project.prepare_args(image, cache, base, patch)))
    assert [member["lockfile_only"] for member in report["updates"]] == [True, False]
    assert report["files"]["pnpm-workspace.yaml"]["before"] == report["files"]["pnpm-workspace.yaml"]["after"]
    assert not run("git", "status", "--porcelain", cwd=repo)
    run("git", "apply", patch, cwd=repo)
    verify_no_links(repo)
    assert sorted(run("git", "diff", "--name-only", cwd=repo).decode().splitlines()) == ["package.json", "pnpm-lock.yaml"]
    install(repo, cache, image, ["--offline", "--frozen-store", "--frozen-lockfile"])
    verify_no_links(repo)
    manifest = json.loads((repo / "package.json").read_text())
    assert manifest["dependencies"]["react"] == "^19.2.0"
    assert manifest["dependencies"]["react-dom"] == "19.2.1"
    for name in ("react", "react-dom"):
        installed = json.loads((repo / "node_modules" / name / "package.json").read_text())
        assert installed["version"] == "19.2.1"
    print("Verified skill-link suppression, mixed group seed, offline patch and frozen lock", flush=True)


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 4 or not supports_skill_control(sys.argv[3]):
        sys.exit("Run python3 scripts/check-pnpm-skill-preparation.py CLI IMAGE_ID PNPM_VERSION (12.30.0+)")
    with tempfile.TemporaryDirectory(prefix="upkeep-skill-preparation-") as temp:
        rehearse(str(Path(sys.argv[1]).resolve()), sys.argv[2], sys.argv[3], Path(temp))
