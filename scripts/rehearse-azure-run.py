import atexit
import difflib
import hashlib
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

root = pathlib.Path(tempfile.mkdtemp(prefix="upkeep-pipeline-"))
root.chmod(0o755)
atexit.register(shutil.rmtree, root, ignore_errors=True)
checkout = root / "checkout"
checkout.mkdir()
subprocess.run(["git", "init", "-q", str(checkout)], check=True)
(checkout / ".upkeep").mkdir()
repo = "00000000-0000-4000-8000-000000000002"
target = {
    "organization": "fixture",
    "project_id": "00000000-0000-4000-8000-000000000001",
    "repository_id": repo,
    "branch": "main",
}
(checkout / ".upkeep/azure.json").write_text(json.dumps(target))
(checkout / "package.json").write_text('{"dependencies":{"widget":"1.0.0"}}\n')
(checkout / "package-lock.json").write_text(
    '{"lockfileVersion":3,"packages":{"":{"dependencies":{"widget":"1.0.0"}},"node_modules/widget":{"version":"1.0.0"}}}\n'
)
subprocess.run(["git", "-C", str(checkout), "add", "."], check=True)
subprocess.run(
    [
        "git",
        "-C",
        str(checkout),
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "fixture",
    ],
    check=True,
)
sha = subprocess.check_output(
    ["git", "-C", str(checkout), "rev-parse", "HEAD"], text=True
).strip()


def digest(value):
    return hashlib.sha256(value.encode()).hexdigest()


art = root / "artifact"
art.mkdir()
out = root / "result"
bindir = root / "bin"
bindir.mkdir()
image = "ghcr.io/lhajoosten/upkeep-bot@sha256:" + "a" * 64
(bindir / "docker").write_text(
    """#!/usr/bin/env bash
set -euo pipefail
echo "$1" >> "$FIXTURE_LOG"
if [[ "$1" == pull ]]; then exit 0; fi
[[ "$1" == run && " $* " == *" --pull=never "* ]]
args=()
network_disabled=0
token_forwarded=0
publish=0
for arg in "$@"; do
    [[ "$arg" != --network=none ]] || network_disabled=1
    [[ "$arg" != UPKEEP_AZURE_TOKEN ]] || token_forwarded=1
    [[ "$arg" != --publish ]] || publish=1
    [[ "$arg" != "$UPKEEP_AZURE_TOKEN" ]]
    if [[ "$arg" == "$UPKEEP_IMAGE" ]]; then arg="$FIXTURE_IMAGE"; fi
    args+=("$arg")
done
if [[ "$OPERATION" == publish ]]; then
    (( publish && token_forwarded && ! network_disabled ))
    printf '%s\\n' '{"mode":"publish","candidates":[{"status":"failed"}]}'
    exit 5
fi
(( network_disabled && ! token_forwarded && ! publish ))
exec "$REAL_DOCKER" "${args[@]}"
"""
)
(bindir / "docker").chmod(0o755)
before = (checkout / "package.json").read_text()
after = before.replace("1.0.0", "1.0.1")
lock_before = (checkout / "package-lock.json").read_text()
lock_after = lock_before.replace("1.0.0", "1.0.1")
patch = "".join(
    difflib.unified_diff(
        before.splitlines(True),
        after.splitlines(True),
        "a/package.json",
        "b/package.json",
    )
) + "".join(
    difflib.unified_diff(
        lock_before.splitlines(True),
        lock_after.splitlines(True),
        "a/package-lock.json",
        "b/package-lock.json",
    )
)
report = {
    "schema_version": 1,
    "base_revision": sha,
    "resolver_image": "sha256:" + "1" * 64,
    "patch_sha256": digest(patch),
    "update_group": None,
    "files": {
        "package.json": {
            "before": digest(before),
            "after": digest(after),
            "content": after,
        },
        "package-lock.json": {
            "before": digest(lock_before),
            "after": digest(lock_after),
            "content": lock_after,
        },
    },
    "updates": [
        {
            "declaration": {
                "manifest": "package.json",
                "ecosystem": "npm",
                "name": "widget",
                "group": "dependencies",
                "requirement": "1.0.0",
                "constraint": "1.0.0",
            },
            "baseline": "1.0.0",
            "target": "1.0.1",
            "category": "patch",
            "release_notes": None,
            "lockfile": "package-lock.json",
            "lockfile_only": False,
        }
    ],
}


def write_candidate(report=report, candidate="/evidence/prepared.json"):
    body = json.dumps(report)
    (art / "prepared.json").write_text(body)
    (art / "update.patch").write_text(patch)
    manifest = {
        "target": "/workspace/.upkeep/azure.json",
        "target_sha256": digest(json.dumps(target)),
        "path": "/workspace",
        "creation_budget": 1,
        "candidates": [
            {
                "report": candidate,
                "report_sha256": digest(body),
                "patch": "/evidence/update.patch",
                "patch_sha256": digest(patch),
            }
        ],
    }
    (art / "run.json").write_text(json.dumps(manifest))


env = {
    **os.environ,
    "PATH": str(bindir) + ":" + os.environ["PATH"],
    "EXPECTED_ID": repo,
    "REPOSITORY_ID": repo,
    "SOURCE_BRANCH": "refs/heads/main",
    "PRODUCER_BRANCH": "refs/heads/main",
    "SOURCE_SHA": sha,
    "PRODUCER_SHA": sha,
    "PRODUCER_RUN": "123",
    "CHECKOUT": str(checkout),
    "ARTIFACT": str(art),
    "REPORT_DIR": str(out),
    "UPKEEP_IMAGE": image,
    "OPERATION": "report_only",
    "UPKEEP_AZURE_TOKEN": "fake-secret",
    "FIXTURE_IMAGE": sys.argv[1],
    "FIXTURE_LOG": str(root / "docker.log"),
    "REAL_DOCKER": shutil.which("docker"),
}
script = "examples/azure-pipelines/run-entrypoint.sh"


def run_entrypoint(operation="report_only"):
    shutil.rmtree(out, ignore_errors=True)
    (root / "docker.log").unlink(missing_ok=True)
    return subprocess.run(
        ["bash", script], env={**env, "OPERATION": operation}, text=True, capture_output=True
    )


write_candidate()
for key, value in [("PRODUCER_RUN", "invalid"), ("PRODUCER_SHA", "0" * 40),
                   ("PRODUCER_BRANCH", "refs/heads/other")]:
    original = env[key]
    env[key] = value
    rejected = run_entrypoint()
    assert rejected.returncode != 0
    assert json.loads((out / "summary.json").read_text())["stage"] == "target"
    assert not (root / "docker.log").exists()
    env[key] = original
p = run_entrypoint()
assert p.returncode == 0, (p.stdout, p.stderr, (out / "diagnostics.log").read_text())
assert (
    json.loads((out / "summary.json").read_text())["candidates"][0]["status"]
    == "previewed"
)
partial = run_entrypoint("publish")
assert partial.returncode == 5, (partial.stdout, partial.stderr)
assert json.loads((out / "summary.json").read_text()) == {
    "mode": "publish",
    "candidates": [{"status": "failed"}],
}


def assert_rejected():
    result = run_entrypoint()
    assert result.returncode != 0, "preflight unexpectedly succeeded"
    assert json.loads((out / "summary.json").read_text())["stage"] == "evidence"
    assert not (root / "docker.log").exists(), "Docker invoked for invalid evidence"


write_candidate({**report, "base_revision": "b" * 40})
assert_rejected()
write_candidate(candidate="/evidence/../prepared.json")
assert_rejected()
write_candidate(candidate="/evidence/prepared.json\nignored")
assert_rejected()
write_candidate()
(art / "prepared.json").unlink()
(art / "prepared.json").symlink_to("/etc/passwd")
assert_rejected()
print(
    "embedded candidate preview, simulated partial publish and unsafe evidence rejection passed"
)
