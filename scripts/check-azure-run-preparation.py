"""Rehearse fixed-run preparation using a preseeded local npm cache and Docker."""

import argparse
import hashlib
import json
import os
import pathlib
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser()
parser.add_argument("--cli", required=True)
parser.add_argument("--resolver-image", required=True)
parser.add_argument(
    "--npm-cache",
    required=True,
    help="Cache containing yallist 3.1.1 and 5.0.0 and its registry metadata",
)
args = parser.parse_args()
bin = pathlib.Path(args.cli).resolve()
image = args.resolver_image


def run(cmd, cwd, **kw):
    p = subprocess.run(
        cmd, cwd=cwd, text=True, capture_output=True, check=False, timeout=150, **kw
    )
    if p.returncode:
        raise RuntimeError(f"{cmd}: {p.returncode} {p.stderr}")
    return p


with tempfile.TemporaryDirectory(prefix="upkeep-run-fixture-") as tmp:
    root = pathlib.Path(tmp)
    repo = root / "repo"
    repo.mkdir()
    (repo / ".upkeep").mkdir()
    (root / "cache").mkdir()
    cacache = (
        pathlib.Path(subprocess.check_output(["npm", "root", "-g"], text=True).strip())
        / "npm/node_modules/cacache"
    )
    seed = root / "seed.js"
    seed.write_text("""const [library, source, destination] = process.argv.slice(2);
const cache = require(library);
const registry = 'make-fetch-happen:request-cache:https://registry.npmjs.org/';
const paths = ['yallist', 'yallist/-/yallist-3.1.1.tgz', 'yallist/-/yallist-5.0.0.tgz'];
async function seedCache() {
    for (const path of paths) {
        const key = registry + path;
        const {data, metadata} = await cache.get(source + '/_cacache', key);
        await cache.put(destination + '/_cacache', key, data, {metadata});
    }
}
seedCache().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
""")
    run(
        [
            "node",
            str(seed),
            str(cacache),
            str(pathlib.Path(args.npm_cache).resolve()),
            str(root / "cache"),
        ],
        root,
    )
    (repo / ".upkeep/azure.json").write_text(
        json.dumps(
            {
                "organization": "example",
                "project_id": "00000000-0000-4000-8000-000000000001",
                "repository_id": "00000000-0000-4000-8000-000000000002",
                "branch": "main",
            }
        )
    )
    (repo / "upkeep.yaml").write_text(
        "version: 1\nupdates:\n  defaults:\n    major: propose\n"
    )
    (repo / "package.json").write_text(
        json.dumps(
            {
                "name": "fixture",
                "version": "1.0.0",
                "dependencies": {"yallist": "3.1.1"},
            }
        )
    )
    run(
        [
            "npm",
            "install",
            "--package-lock-only",
            "--offline",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--cache",
            str(root / "cache"),
        ],
        repo,
    )
    for args in [
        ["init", "-q"],
        ["add", "."],
        [
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ],
    ]:
        run(["git", *args], repo)
    catalog = {
        "npm": {
            "yallist": {
                "name": "yallist",
                "versions": {"5.0.0": {}},
                "time": {"5.0.0": "2024-01-01T00:00:00Z"},
            }
        }
    }
    plan = run(
        [str(bin), "plan", "--stdin", "--format", "json"],
        repo,
        input=json.dumps(catalog),
    ).stdout
    print("plan", [(x["target"], x["policy"]) for x in json.loads(plan)["entries"]])
    (root / "plan.json").write_text(plan)
    run(
        [
            str(bin),
            "azure-prepare-run",
            "--plan",
            str(root / "plan.json"),
            "--creation-budget",
            "1",
            "--resolver-image",
            image,
            "--resolver-cache",
            str(root / "cache"),
            "--output",
            str(root / "artifact"),
        ],
        repo,
    )
    manifest = json.loads((root / "artifact/run.json").read_text())
    assert len(manifest["candidates"]) == 1, manifest
    candidate = manifest["candidates"][0]
    for field in ["report", "patch"]:
        path = root / "artifact" / pathlib.Path(candidate[field]).name
        assert (
            hashlib.sha256(path.read_bytes()).hexdigest()
            == candidate[field + "_sha256"]
        )
        candidate[field] = str(path)
    manifest["target"] = str(repo / ".upkeep/azure.json")
    manifest["path"] = str(repo)
    (root / "local.json").write_text(json.dumps(manifest))
    result = run([str(bin), "azure-run", "--run", str(root / "local.json")], repo)
    summary = json.loads(result.stdout)
    assert len(summary["candidates"]) == 1
    print(
        "real Docker offline preparation and Azure preflight passed; candidate count:",
        len(summary["candidates"]),
    )
    # Add a second independent project and make only its selected version unavailable.
    (repo / "z").mkdir()
    (repo / "z/package.json").write_text((repo / "package.json").read_text())
    (repo / "z/package-lock.json").write_text((repo / "package-lock.json").read_text())
    run(["git", "add", "."], repo)
    run(
        [
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "second",
        ],
        repo,
    )
    plan = json.loads(
        run(
            [str(bin), "plan", "--stdin", "--format", "json"],
            repo,
            input=json.dumps(catalog),
        ).stdout
    )
    for entry in plan["entries"]:
        if entry["declaration"]["manifest"] == "z/package.json":
            entry["target"] = "99.0.0"
    (root / "plan.json").write_text(json.dumps(plan))
    shim = root / "docker"
    log = root / "docker-starts"
    shim.write_text(
        '#!/bin/sh\nif [ "$3" = start ]; then echo start >> "'
        + str(log)
        + '"; fi\nexec '
        + str(shutil.which("docker"))
        + ' "$@"\n'
    )
    shim.chmod(0o755)
    failed = subprocess.run(
        [
            str(bin),
            "azure-prepare-run",
            "--plan",
            str(root / "plan.json"),
            "--creation-budget",
            "1",
            "--resolver-image",
            image,
            "--resolver-cache",
            str(root / "cache"),
            "--output",
            str(root / "failed"),
        ],
        cwd=repo,
        text=True,
        capture_output=True,
        check=False,
        timeout=240,
        env={**os.environ, "PATH": str(root) + ":" + os.environ["PATH"]},
    )
    assert failed.returncode == 5 and not (root / "failed/run.json").exists(), (
        failed.stderr
    )
    assert len(log.read_text().splitlines()) >= 2, "second resolver did not run"
    print("real Docker second candidate failure left no run.json")
