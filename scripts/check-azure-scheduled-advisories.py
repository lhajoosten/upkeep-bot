"""Replay the Azure producer offline with a deterministic Docker/Trivy fixture."""

import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("--cli", required=True)
args = parser.parse_args()
cli = str(Path(args.cli).resolve())
entrypoint = (
    Path(__file__).resolve().parents[1]
    / "examples/azure-pipelines/prepare-entrypoint.sh"
)
identifier = "00000000-0000-4000-8000-000000000002"
with tempfile.TemporaryDirectory(prefix="upkeep-advisory-producer-") as tmp:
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
    owner = {
        "name": "fixture",
        "version": "1.0.0",
        "devDependencies": {"fixture-dev": "1.0.0"},
    }
    (repo / "package.json").write_text(json.dumps(owner))
    (repo / "package-lock.json").write_text(
        json.dumps(
            {
                "name": "fixture",
                "lockfileVersion": 3,
                "packages": {
                    "": owner,
                    "node_modules/fixture-dev": {"version": "1.0.0", "dev": True},
                },
            }
        )
    )
    (repo / "unrelated-secret").write_text("must not be mounted")

    def git(*args):
        return subprocess.run(
            ["git", "-C", str(repo), *args], check=True, capture_output=True, text=True
        ).stdout.strip()

    git("init", "-q")
    git("add", ".")
    git(
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "fixture",
    )
    (root / "cache").mkdir()
    shim = root / "docker"
    shim.write_text("""#!/usr/bin/env python3
import json, os, pathlib, shutil, sys
args = sys.argv[1:]
root = pathlib.Path(os.environ['FIXTURE_ROOT'])
if args[0] == 'pull': sys.exit(0)
if args[0] == 'image':
    print('linux/amd64' if args[3] == '{{.Os}}/{{.Architecture}}' else 'sha256:' + ('c' if args[4] == os.environ['SCANNER_IMAGE'] else 'b') * 64); sys.exit(0)
if args[0] == 'create': print('producer'); sys.exit(0)
if args[0] == 'cp': shutil.copyfile(os.environ['CLI'], args[2]); sys.exit(0)
if args[0] == 'rm': sys.exit(0)
assert args[:2] == ['--host', 'unix:///var/run/docker.sock']
args = args[2:]
if args[0] == 'create':
    assert '--network=none' in args and '--read-only' in args and '--pull=never' in args and '--include-dev-deps' in args
    assert args[args.index('--entrypoint') + 2] == 'sha256:' + 'c' * 64
    mounts = [args[i+1] for i, x in enumerate(args) if x == '--mount']
    work = pathlib.Path(next(x.split(',')[1][4:] for x in mounts if ',dst=/work,' in x))
    assert sorted(str(p.relative_to(work)) for p in work.rglob('*') if p.is_file()) == ['package-lock.json', 'package.json']
    report = next(x.split(',')[1][4:] for x in mounts if ',dst=/report.json' in x)
    (root / 'report-path').write_text(report)
    print('d' * 64)
elif args[0] == 'start':
    if os.environ.get('SCAN_FAILURE') != '1':
        packages = [] if os.environ.get('INCOMPLETE') == '1' else [{'Name':'fixture-dev','Version':'1.0.0'}]
        pathlib.Path((root / 'report-path').read_text()).write_text(json.dumps({'SchemaVersion':2,'ArtifactType':'filesystem','Results':[{'Target':'package-lock.json','Class':'lang-pkgs','Type':'npm','Packages':packages,'Vulnerabilities':[]}]}))
    print('started')
elif args[0] == 'wait': print('1' if os.environ.get('SCAN_FAILURE') == '1' else '0')
elif args[0] == 'rm': pass
else: raise RuntimeError(args)
""")
    shim.chmod(0o755)
    env = {
        **os.environ,
        "PATH": f"{root}:{os.environ['PATH']}",
        "CLI": cli,
        "FIXTURE_ROOT": str(root),
        "EXPECTED_ID": identifier,
        "REPOSITORY_ID": identifier,
        "SOURCE_BRANCH": "refs/heads/main",
        "SOURCE_SHA": git("rev-parse", "HEAD"),
        "CACHE_BRANCH": "refs/heads/main",
        "CACHE_SHA": git("rev-parse", "HEAD"),
        "CACHE_RUN": "1",
        "CHECKOUT": str(repo),
        "CACHE": str(root / "cache"),
        "CREATION_BUDGET": "2",
        "UPKEEP_IMAGE": "ghcr.io/lhajoosten/upkeep-bot@sha256:" + "a" * 64,
        "RESOLVER_IMAGE": "example/resolver@sha256:" + "b" * 64,
        "SCANNER_IMAGE": "example/scanner@sha256:" + "c" * 64,
        "ADVISORY_MODE": "true",
    }
    for label, extra, stage in [
        ("complete", {}, None),
        ("incomplete", {"INCOMPLETE": "1"}, "monitor"),
        ("failed", {"SCAN_FAILURE": "1"}, "scan"),
    ]:
        report, artifact = root / (label + "-report"), root / (label + "-artifact")
        result = subprocess.run(
            ["bash", str(entrypoint)],
            env={**env, **extra, "REPORT_DIR": str(report), "ARTIFACT": str(artifact)},
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        if stage is None:
            assert result.returncode == 0, (
                result.stderr,
                (report / "diagnostics.log").read_text(),
            )
            assert json.loads((artifact / "run.json").read_text())["candidates"] == []
            monitor = json.loads((report / "monitor.json").read_text())
            assert monitor["plan"]["advisory_assessment"]["complete"] is True
            assert (
                json.loads((report / "runtime.json").read_text())["scanner_image_id"]
                == "sha256:" + "c" * 64
            )
        else:
            assert result.returncode != 0 and not artifact.exists()
            assert json.loads((report / "summary.json").read_text())["stage"] == stage
            if stage == "monitor":
                assert (
                    json.loads((report / "monitor.json").read_text())["status"]
                    == "partial"
                )
    print(
        "scheduled advisory producer: complete empty, incomplete coverage, and scan failure passed"
    )
