"""Replay the scheduled producer and delivery entrypoints using a local image."""

import argparse
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument(
    "--local-image",
    required=True,
    help="Production-format local image; substitute only image lookup/pull",
)
args = parser.parse_args()
examples = Path(__file__).resolve().parents[1] / "examples/azure-pipelines"
identifier = "00000000-0000-4000-8000-000000000002"


def entrypoint(file, env):
    return subprocess.run(
        ["bash", str(examples / file)],
        env=env,
        text=True,
        capture_output=True,
        check=False,
        timeout=60,
    )


def run(cmd, **kwargs):
    return subprocess.run(cmd, text=True, capture_output=True, check=True, **kwargs)


with tempfile.TemporaryDirectory(prefix="upkeep-scheduled-") as tmp:
    root = Path(tmp)
    repo = root / "repo"
    repo.mkdir()
    (repo / ".upkeep").mkdir()
    (repo / ".upkeep/azure.json").write_text(
        json.dumps(
            {
                "organization": "example",
                "project_id": "00000000-0000-4000-8000-000000000001",
                "repository_id": identifier,
                "branch": "main",
            }
        )
    )
    run(["git", "init", "-q", str(repo)])
    run(["git", "-C", str(repo), "add", "."])
    run(
        [
            "git",
            "-C",
            str(repo),
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ]
    )
    sha = run(["git", "-C", str(repo), "rev-parse", "HEAD"]).stdout.strip()
    (root / "cache").mkdir()
    shim = root / "docker"
    shim.write_text("""#!/usr/bin/env bash
set -eu
case "$1" in
  pull) exit 0 ;;
  image) exec "$REAL_DOCKER" image inspect --format "$4" "$LOCAL_IMAGE" ;;
  create) exec "$REAL_DOCKER" create --platform linux/amd64 "$LOCAL_IMAGE" ;;
  cp|rm) exec "$REAL_DOCKER" "$@" ;;
  run)
    [[ "$3" == --user && "$4" == "$(id -u):$(id -g)" ]]
    args=()
    for arg in "$@"; do
      if [[ "$arg" == "$UPKEEP_IMAGE" ]]; then arg="$LOCAL_IMAGE"; fi
      args+=("$arg")
    done
    exec "$REAL_DOCKER" "${args[@]}"
    ;;
  *) exit 1 ;;
esac
""")
    shim.chmod(0o755)
    env = {
        **os.environ,
        "PATH": f"{root}:{os.environ['PATH']}",
        "EXPECTED_ID": identifier,
        "REPOSITORY_ID": identifier,
        "SOURCE_BRANCH": "refs/heads/main",
        "SOURCE_SHA": sha,
        "CACHE_BRANCH": "refs/heads/main",
        "CACHE_SHA": sha,
        "CACHE_RUN": "42",
        "REAL_DOCKER": shutil.which("docker"),
        "LOCAL_IMAGE": args.local_image,
        "CHECKOUT": str(repo),
        "CACHE": str(root / "cache"),
        "ARTIFACT": str(root / "artifact"),
        "REPORT_DIR": str(root / "report"),
        "CREATION_BUDGET": "2",
        "UPKEEP_IMAGE": "ghcr.io/lhajoosten/upkeep-bot@sha256:" + "a" * 64,
        "RESOLVER_IMAGE": "example/resolver@sha256:" + "b" * 64,
    }
    result = entrypoint("prepare-entrypoint.sh", env)
    assert result.returncode == 0, (
        result.stderr,
        (root / "report/diagnostics.log").read_text(),
    )
    assert json.loads((root / "artifact/run.json").read_text())["creation_budget"] == 2
    assert json.loads((root / "report/summary.json").read_text())["status"] == "success"
    assert json.loads((root / "report/runtime.json").read_text())["cache_run"] == "42"
    assert not (root / "report/upkeep").exists()
    delivery = entrypoint(
        "run-entrypoint.sh",
        {
            **env,
            "REPORT_DIR": str(root / "delivery"),
            "OPERATION": "report_only",
            "PRODUCER_BRANCH": env["SOURCE_BRANCH"],
            "PRODUCER_SHA": sha,
            "PRODUCER_RUN": "43",
        },
    )
    assert delivery.returncode == 0, delivery.stderr
    preview = json.loads((root / "delivery/summary.json").read_text())
    assert preview["mode"] == "report_only" and preview["candidates"] == []

    env.update(
        ARTIFACT=str(root / "rejected"),
        REPORT_DIR=str(root / "rejected-report"),
        SOURCE_SHA="0" * 40,
    )
    result = entrypoint("prepare-entrypoint.sh", env)
    assert result.returncode != 0 and not (root / "rejected").exists()
    assert (
        json.loads((root / "rejected-report/summary.json").read_text())["stage"]
        == "target"
    )
    # An unsupported manifest makes monitoring incomplete; no artifact is published.
    (repo / "pyproject.toml").write_text("[project]\ndynamic = ['dependencies']\n")
    run(["git", "-C", str(repo), "add", "."])
    run(
        [
            "git",
            "-C",
            str(repo),
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "incomplete",
        ]
    )
    env.update(
        SOURCE_SHA=run(["git", "-C", str(repo), "rev-parse", "HEAD"]).stdout.strip(),
        ARTIFACT=str(root / "incomplete"),
        REPORT_DIR=str(root / "incomplete-report"),
    )
    result = entrypoint("prepare-entrypoint.sh", env)
    assert result.returncode != 0 and not (root / "incomplete").exists()
    assert (
        json.loads((root / "incomplete-report/summary.json").read_text())["stage"]
        == "monitor"
    )
    print(
        "scheduled entrypoint: successful empty run, wrong commit and incomplete inventory passed"
    )
