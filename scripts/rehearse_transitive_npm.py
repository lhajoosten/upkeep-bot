"""Generate the hosted transitive advisory case or rehearse it entirely on loopback."""

import argparse
import hashlib
import json
import subprocess
from html import unescape
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Thread

RECORDINGS = Path(__file__).resolve().parents[1] / "tests/fixtures/registry/npm"
PROJECT = "00000000-0000-4000-8000-000000000001"
REPOSITORY = "00000000-0000-4000-8000-000000000002"
LOCK = "package-lock.json"
FIXES = {"CVE-2026-4800": "4.18.0", "CVE-2026-2950": "4.18.1"}
POLICY = """version: 1
exceptions:
  patched:
    ecosystem: npm
    package: lodash
    pin: 4.18.1
    reason: Both advisories require the later compatible release
"""


def write(path: Path, data: dict):
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def recording(name: str) -> bytes:
    return (RECORDINGS / f"transitive-{name}.json").read_bytes()


def publication(name: str, version: str) -> dict:
    record = json.loads(recording(name))["versions"][version]
    return {
        "version": version,
        "resolved": record["dist"]["tarball"],
        "integrity": record["dist"]["integrity"],
        "license": record["license"],
        **{k: record[k] for k in ("dependencies", "engines") if k in record},
    }


def lockfile(version: str) -> dict:
    identity = {"name": "demo", "version": "1.0.0"}
    return {
        **identity,
        "lockfileVersion": 3,
        "requires": True,
        "packages": {
            "": {**identity, "dependencies": {"lodash-deep": "2.0.0"}},
            "node_modules/lodash": publication("lodash", version),
            "node_modules/lodash-deep": publication("lodash-deep", "2.0.0"),
        },
    }


def fixture(repo: Path):
    repo.mkdir()
    lock = lockfile("4.17.23")
    write(repo / "package.json", lock["packages"][""])
    write(repo / LOCK, lock)
    (repo / "upkeep.yaml").write_text(POLICY, encoding="utf-8")


class Registry(BaseHTTPRequestHandler):
    timeout = 5

    def do_GET(self):
        if self.path not in ("/lodash", "/lodash-deep"):
            self.send_error(404)
            return
        data = recording(self.path[1:])
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def require(condition: bool, reason: str):
    if not condition:
        raise ValueError(reason)


def verify_scan(report: dict, version: str, expected: dict):
    (result,) = report["Results"]
    require(result["Target"] == LOCK and result["Type"] == "npm", "wrong scan target")
    installed = sorted((p["Name"], p["Version"]) for p in result["Packages"])
    require(
        installed == [("lodash", version), ("lodash-deep", "2.0.0")], "wrong inventory"
    )
    found = sorted(
        (
            v["PkgName"],
            v["InstalledVersion"],
            v["VulnerabilityID"],
            v.get("FixedVersion"),
        )
        for v in result.get("Vulnerabilities", [])
    )
    wanted = sorted(("lodash", version, key, value) for key, value in expected.items())
    require(found == wanted, "unexpected advisories or database drift")


def verify_receipt(report: dict, scanner: str):
    (update,) = report["updates"]
    require(
        update["lockfile_only"]
        and update["declaration"]["group"] == "transitive:lodash-deep",
        "expected one transitive lockfile update",
    )
    evidence = report["security"]
    require(evidence["scanner_image"] == scanner, "scanner changed")
    require(not evidence["unresolved_findings"], "unresolved findings")
    (check,) = evidence["checks"]
    require(
        check
        == {
            "package": "lodash",
            "lockfile": LOCK,
            "baseline": "4.17.23",
            "target": "4.18.1",
            "cleared": ["CVE-2026-2950"],
            "remaining": [],
        },
        "wrong fix claim",
    )


def run(repo: Path, *args) -> bytes:
    return subprocess.run(
        args, cwd=repo, check=True, timeout=360, stdout=subprocess.PIPE
    ).stdout


def setup(repo: Path):
    fixture(repo)
    config = repo / "upkeep.yaml"
    config.write_text(POLICY + "feeds:\n  npm:\n    default: local\n", encoding="utf-8")
    (repo / ".upkeep").mkdir()
    write(
        repo / ".upkeep/azure.json",
        {
            "organization": "example",
            "project_id": PROJECT,
            "repository_id": REPOSITORY,
            "branch": "main",
        },
    )
    run(repo, "git", "init", "-q", "-b", "main")
    run(repo, "git", "add", ".")
    run(
        repo,
        "git",
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "fixture",
    )


def prepare(args: argparse.Namespace, repo: Path, port: int):
    root = repo.parent
    policy, plan = root / "feeds.json", root / "monitor.json"
    write(
        policy,
        {
            "feeds": {
                "local": {"ecosystem": "npm", "endpoint": f"http://127.0.0.1:{port}"}
            }
        },
    )
    plan.write_bytes(
        run(
            repo,
            args.cli,
            "monitor",
            "--target",
            REPOSITORY,
            "--trivy-report",
            root / "before.json",
            "--feed-policy",
            policy,
        )
    )
    decisions = {
        row["target"]: (row["policy"], row["reported_fix_for"])
        for row in json.loads(plan.read_bytes())["plan"]["entries"]
    }
    require(
        decisions
        == {
            "4.18.0": ("skip", ["CVE-2026-4800"]),
            "4.18.1": ("propose", ["CVE-2026-2950"]),
        },
        "expected exactly one permitted remediation",
    )
    (root / "cache").mkdir()
    run(
        repo,
        args.cli,
        "azure-prepare-run",
        "--plan",
        plan,
        "--feed-policy",
        policy,
        "--resolver-image",
        args.resolver_image,
        "--scanner-image",
        args.scanner_image,
        "--resolver-cache",
        root / "cache",
        "--creation-budget",
        "1",
        "--output",
        root / "artifact",
    )


def verify_preview(draft: dict, digest: str):
    require(
        draft["files"] == [LOCK] and draft["pull_request"]["isDraft"], "wrong preview"
    )
    text = unescape(draft["pull_request"]["description"])
    require(
        "CVE-2026-2950" in text and "CVE-2026-4800" not in text, "wrong draft claim"
    )
    require(
        digest in text and "transitive:lodash-deep" in text, "missing draft evidence"
    )


def check_patch(args: argparse.Namespace, repo: Path) -> str:
    artifact = repo.parent / "artifact"
    (candidate,) = json.loads((artifact / "run.json").read_bytes())["candidates"]
    report, patch = artifact / "candidate-0.json", artifact / "candidate-0.patch"
    verify_receipt(json.loads(report.read_bytes()), args.scanner_image)
    digest = hashlib.sha256(patch.read_bytes()).hexdigest()
    require(candidate["patch_sha256"] == digest, "artifact patch mismatch")
    preview = run(repo, args.cli, "azure-preview", "--report", report, "--patch", patch)
    (repo.parent / "preview.json").write_bytes(preview)
    verify_preview(json.loads(preview), digest)
    run(repo, "git", "apply", "--index", patch)
    require(
        run(repo, "git", "diff", "--cached", "--name-only") == b"package-lock.json\n",
        "unexpected patch scope",
    )
    require(json.loads((repo / LOCK).read_bytes()) == lockfile("4.18.1"), "wrong graph")
    return digest


def replay(args: argparse.Namespace):
    args.output.mkdir()
    repo = args.output / "repo"
    setup(repo)
    scan = [
        args.cli,
        "advisory-scan",
        "--scanner-image",
        args.scanner_image,
        "--output",
    ]
    before, after = args.output / "before.json", args.output / "after.json"
    run(repo, *scan, before)
    verify_scan(json.loads(before.read_bytes()), "4.17.23", FIXES)
    with HTTPServer(("127.0.0.1", 0), Registry) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            prepare(args, repo, server.server_port)
        finally:
            server.shutdown()
    digest = check_patch(args, repo)
    run(repo, *scan, after)
    verify_scan(json.loads(after.read_bytes()), "4.18.1", {})
    print(f"Verified transitive npm lockfile patch SHA-256 {digest}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    modes.add_parser("fixture").add_argument("output", type=Path)
    local = modes.add_parser("replay")
    local.add_argument("output", type=Path)
    local.add_argument("--cli", type=Path, required=True)
    local.add_argument("--resolver-image", required=True)
    local.add_argument("--scanner-image", required=True)
    options = parser.parse_args()
    if options.mode == "fixture":
        fixture(options.output)
    else:
        options.output = options.output.absolute()
        options.cli = options.cli.resolve(strict=True)
        replay(options)
