"""Rehearse atomic grouped updates with a local uv image and synthetic offline wheels."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
from zipfile import ZipFile


def run(*args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, text=True, **kwargs).stdout


def wheel(index, name, version):
    package = index / name
    package.mkdir(exist_ok=True)
    filename = f"{name}-{version}-py3-none-any.whl"
    with ZipFile(package / filename, "w") as archive:
        metadata = f"{name}-{version}.dist-info"
        archive.writestr(f"{metadata}/METADATA", f"Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n")
        archive.writestr(f"{metadata}/WHEEL", "Wheel-Version: 1.0\nGenerator: upkeep-test\nRoot-Is-Purelib: true\nTag: py3-none-any\n")
        archive.writestr(f"{metadata}/RECORD", "")
    with (package / "index.html").open("a") as page:
        page.write(f'<a href="{filename}">{filename}</a>\n')


def rehearse(cli, image, root):
    cache = root / "cache"
    index = cache / "index"
    index.mkdir(parents=True)
    packages = ("widget", "wrench")
    for name in packages:
        wheel(index, name, "1.0.0")
    wheel(index, "widget", "2.0.0")
    repo = root / "repo"
    repo.mkdir()
    (repo / "upkeep.yaml").write_text("version: 1\nupdates:\n  groups:\n    tools:\n      ecosystem: python\n      packages: ['*']\n")
    for project, requirements in [("a", ["widget==1.0.0"]), ("b", ["widget>=1,<2 ; python_version < '3.12'", "widget==2.0.0 ; python_version >= '3.12'", "wrench==1.0.0"])]:
        work = repo / project
        work.mkdir()
        (work / "pyproject.toml").write_text(
            f'[project]\nname="project-{project}"\nversion="0.1.0"\nrequires-python=">=3.11"\ndependencies={json.dumps(requirements)}\n'
        )
        run("docker", "--host", "unix:///var/run/docker.sock", "run", "--rm", "--network=none", "--pull=never",
            "--user", f"{os.getuid()}:{os.getgid()}", "--cap-drop=ALL", "--read-only", "--tmpfs", "/tmp",
            "--mount", f"type=bind,src={work},dst=/work", "--mount", f"type=bind,src={cache},dst=/seed,readonly",
            "--workdir", "/work", "--entrypoint", "uv", image,
            "lock", "--offline", "--no-build", "--no-python-downloads", "--cache-dir", "/tmp/cache",
            "--default-index", "file:///seed/index")
    run("git", "init", "-q", cwd=repo)
    run("git", "add", ".", cwd=repo)
    run("git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "-c", "commit.gpgsign=false", "commit", "-qm", "seed", cwd=repo)
    catalog = {"pypi": {name: {"info": {"name": name}, "releases": {"01.00.01": [
        {"yanked": False, "upload_time_iso_8601": "2024-01-01T00:00:00Z"}]}} for name in packages}}
    plan = root / "plan.json"
    plan.write_text(run(cli, "plan", "--stdin", "--format", "json", cwd=repo, input=json.dumps(catalog)))
    output = root / "tools.patch"
    prepare = [cli, "prepare", "--plan", plan, "--update-group", "tools", "--resolver-image", image,
               "--resolver-cache", cache, "--output", output]
    wheel(index, "widget", "1.0.1")
    failed = subprocess.run(prepare, cwd=repo, capture_output=True, text=True)
    assert failed.returncode == 5 and "isolated resolution failed" in failed.stderr, failed.stderr
    assert not output.exists() and not run("git", "status", "--porcelain", cwd=repo)
    wheel(index, "wrench", "1.0.1")
    git_colors = dict(os.environ, GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="color.ui", GIT_CONFIG_VALUE_0="always")
    report_file = root / "prepared.json"
    report_file.write_text(run(*prepare, "--report", cwd=repo, env=git_colors))
    render = [cli, "render-pr", "--patch", output, "--report", report_file]
    preview = json.loads(run(*render, cwd=repo))
    assert preview["title"] == "Update dependency group tools"
    assert preview["body"].count("Release notes unavailable") == 3
    assert "Offline resolution verified" in preview["body"]
    azure_target = root / "azure-target.json"
    target = {"organization":"fixture","project_id":"00000000-0000-4000-8000-000000000001",
              "repository_id":"00000000-0000-4000-8000-000000000002","branch":"main"}
    azure_target.write_text(json.dumps(target))
    delivery = [cli, "azure-preview", "--report", report_file, "--patch", output, "--target", azure_target]
    request = json.loads(run(*delivery, cwd=repo))
    assert request == json.loads(run(*delivery, cwd=repo))
    assert request["expected_base"] == run("git","rev-parse","HEAD",cwd=repo).strip()
    assert request["pull_request"]["title"] == preview["title"]
    assert request["pull_request"]["description"] == preview["body"]
    assert request["pull_request"]["isDraft"] and request["pull_request"]["targetRefName"] == "refs/heads/main"
    branch = request["pull_request"]["sourceRefName"]
    assert branch.startswith("refs/heads/upkeep/")
    target["branch"] = "release/maintenance"
    azure_target.write_text(json.dumps(target))
    assert json.loads(run(*delivery, cwd=repo))["pull_request"]["sourceRefName"] != branch
    template = root / "template.json"
    template.write_text(json.dumps({"title": "deps - {{summary}}", "body": "{{validation}}\n{{updates}}"}))
    assert json.loads(run(*render, "--template", template, cwd=repo))["title"] == "deps - Update dependency group tools"
    template.write_text(json.dumps({"title": "{{unknown}}", "body": "{{updates}}"}))
    invalid = subprocess.run([*render, "--template", template], cwd=repo, capture_output=True, text=True)
    assert invalid.returncode == 5 and "placeholder" in invalid.stderr
    tampered = root / "tampered.patch"
    tampered.write_bytes(output.read_bytes() + b"\n")
    mismatch = subprocess.run([cli, "render-pr", "--patch", tampered, "--report", report_file],
                              cwd=repo, capture_output=True, text=True)
    assert mismatch.returncode == 5 and "do not match" in mismatch.stderr
    assert not run("git", "status", "--porcelain", cwd=repo)
    applied = root / "applied"
    run("git", "clone", "-q", repo, applied)
    run("git", "apply", "--check", output, cwd=applied)
    run("git", "apply", output, cwd=applied)
    assert run("git", "diff", "--name-only", cwd=applied).splitlines() == [
        "a/pyproject.toml", "a/uv.lock", "b/pyproject.toml", "b/uv.lock"]
    assert "widget>=1,<2" in (applied / "b/pyproject.toml").read_text()
    inventory = json.loads(run(cli, "inventory", cwd=applied))
    assert inventory["complete"]
    assert sorted((r["lockfile"], r["name"], r["version"]) for r in inventory["resolved"]) == [
        ("a/uv.lock", "widget", "1.0.1"), ("b/uv.lock", "widget", "1.0.1"), ("b/uv.lock", "widget", "2.0.0"), ("b/uv.lock", "wrench", "1.0.1")]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path)
    parser.add_argument("--resolver-image", required=True, help="local sha256 image ID with uv and UV_DEFAULT_INDEX=file:///seed/index")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temporary:
        rehearse(args.cli.resolve(), args.resolver_image, Path(temporary))
    print("Grouped resolution, rollback, and patch application passed.")
