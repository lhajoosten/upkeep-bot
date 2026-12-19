"""Rehearse real offline pnpm installation, runtime resolution and Azure loopback writes."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from rehearse_azure_publish import RehearsalRuntime, RehearsalDelivery, publish

FIXTURE = Path(__file__).resolve().parents[1] / "tests/pnpm"
WEB = "apps/web/package.json"
NESTED = "packages/nested/format/package.json"
CASES = (
    (WEB, "semver", "7.7.1", "7.7.2"),
    (NESTED, "picocolors", "1.1.0", "1.1.1"),
    (WEB, "ms", "2.1.2", "2.1.3"),
)
TARGET = {
    "organization": "fixture",
    "project_id": "00000000-0000-4000-8000-000000000001",
    "repository_id": "00000000-0000-4000-8000-000000000002",
    "branch": "main",
}

# This Node program runs exclusively against the trusted regression fixture.
RUNTIME = """
export XDG_CACHE_HOME=/tmp/cache
cp -R /seed/cache /tmp/cache
cp -R /work /tmp/project
cd /tmp/project
pnpm install --offline --frozen-store --store-dir=/seed/store --frozen-lockfile --ignore-scripts --ignore-pnpmfile
node - "$@" <<'JS'
const assert = require("node:assert/strict")
const from = require("node:module").createRequire
const web = from(process.cwd() + "/apps/web/package.json")
const core = from(web.resolve("@fixture/core/package.json"))
const nested = from(core.resolve("@fixture/nested/package.json"))
assert.deepEqual([web("semver/package.json").version, nested("picocolors/package.json").version,
                  web("ms/package.json").version], process.argv.slice(2))
assert.equal(web("semver/package.json").version, core("semver/package.json").version)
assert.equal(web("ms")("2s"), 2000)
assert.equal(nested("picocolors").createColors(false).green(core("semver").inc("1.2.3", "patch")), "1.2.4")
JS
"""


def run(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, timeout=120)


def runtime(repo, image, seed, name):
    versions = [new if package == name else old for _, package, old, new in CASES]
    run("docker", "--host", "unix:///var/run/docker.sock", "run", "--rm", "--pull=never",
        "--network=none", "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
        "--user", f"{os.getuid()}:{os.getgid()}", "--tmpfs", "/tmp:rw,nosuid,nodev,size=256m",
        "--env", "HOME=/tmp", "--mount", f"type=bind,src={repo},dst=/work,readonly",
        "--mount", f"type=bind,src={seed},dst=/seed,readonly", "--entrypoint", "/bin/sh",
        image, "-ec", RUNTIME, "runtime", *versions)


def fixture(cli, directory):
    repo = directory / "repo"
    shutil.copytree(FIXTURE, repo)
    root = repo / "package.json"
    manifest = json.loads(root.read_text())
    manifest["scripts"] = {"preinstall": "exit 93", "postinstall": "exit 94"}
    root.write_text(json.dumps(manifest))
    run("git", "init", "-q", "--template=", cwd=repo)
    run("git", "add", ".", cwd=repo)
    run("git", "-c", "user.name=fixture", "-c", "user.email=fixture@example.org",
        "commit", "-qm", "workspace", cwd=repo)
    inventory = directory / "inventory.json"
    inventory.write_bytes(run(cli, "pnpm-inventory", "--path", repo))
    return repo, inventory, run("git", "rev-parse", "HEAD", cwd=repo).decode().strip()


def reject(command, patch, message):
    result = subprocess.run(command, capture_output=True, timeout=120)
    assert result.returncode == 5 and message in result.stderr, result.stderr
    assert not result.stdout and not patch.exists()


def negatives(directory, repo, command, patch, seed):
    hook = repo / "packages/core/.pnpmfile.cjs"
    hook.write_text("throw Error('must never run')")
    reject(command, patch, b"unsupported pnpm hook")
    hook.unlink()
    manifest = repo / NESTED
    original = manifest.read_bytes()
    manifest.write_bytes(original + b"\n")
    reject(command, patch, b"matching pnpm inventory")
    manifest.write_bytes(original)
    empty = directory / "incomplete"
    shutil.copytree(seed / "cache", empty / "cache")
    (empty / "store").mkdir()
    missing = [empty if arg == seed else arg for arg in command]
    reject(missing, patch, b"offline")


def rehearse(cli, image, seed, directory, case):
    repo, inventory, base = fixture(cli, directory)
    manifest, name, old, new = case
    patch = directory / "update.patch"
    command = [cli, "pnpm-prepare", "--path", repo, "--inventory", inventory,
               "--base", base, "--manifest", manifest, "--package", name,
               "--from", old, "--to", new, "--resolver-image", image,
               "--resolver-cache", seed, "--output", patch]
    if case == CASES[0]:
        negatives(directory, repo, command, patch, seed)
    report = directory / "prepared.json"
    report.write_bytes(run(*command))
    assert not run("git", "status", "--porcelain", cwd=repo)
    evidence = json.loads(report.read_bytes())
    assert evidence["base_revision"] == base and evidence["resolver_image"] == image
    assert evidence["patch_sha256"] == hashlib.sha256(patch.read_bytes()).hexdigest()
    assert {p: f["before"] for p, f in evidence["files"].items()} == json.loads(
        inventory.read_bytes())["input_sha256"]
    target = directory / "target.json"
    target.write_text(json.dumps(TARGET))
    preview = json.loads(run(cli, "azure-preview", "--path", repo, "--target", target,
                             "--report", report, "--patch", patch))
    assert preview["publication"] == "deferred" and preview["pull_request"]["isDraft"]
    owner = WEB if name == "ms" else "pnpm-workspace.yaml"
    assert preview["files"] == sorted(["pnpm-lock.yaml", owner])
    publish(RehearsalRuntime(None, native_cli=cli), directory, repo, RehearsalDelivery(target, preview, patch))
    run("git", "apply", patch, cwd=repo)
    runtime(repo, image, seed, name)
    print(f"Verified {name} {new}, frozen install, runtime and repeat draft", flush=True)


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 4:
        sys.exit("Run python3 scripts/check-pnpm-preparation.py CLI IMAGE_ID SEED")
    for item in CASES:
        with tempfile.TemporaryDirectory() as scratch:
            rehearse(Path(sys.argv[1]).resolve(), sys.argv[2], Path(sys.argv[3]).resolve(),
                     Path(scratch), item)
