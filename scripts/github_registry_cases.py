#!/usr/bin/env python3
"""Fixed-scope, read-only RC3 previews for the private registry canary."""
from __future__ import annotations

import json
import hashlib
import os
import subprocess
import sys
import tempfile
import re
from urllib.parse import urlencode
from pathlib import Path

sys.path.append(str(Path(__file__).resolve().parent))
from github_pin_publisher import Runner, command_json, target_descriptor, write_json
from github_scheduler import SchedulerError, api, checkout, jwt, revoke

OWNER = "lhajoosten"
REPO = "lhajoosten/upkeep-rc3-registry-canary"
REPO_ID = 1520762595
APP_ID = 6211988
BOT_ID = 368993582
BASE_SHA = "150d1d8c491964de475fe63f274a3bc233f129dd"
IMAGE = "docker.io/lhajoosten/upkeep-bot@sha256:75b330f5b79cb0de8f2762cb7d1b0902aa3d80074481af44bd4616084b48b25e"
MANIFEST_CASES = {"npm": "npm-grouped-patch", "pnpm": "pnpm-catalog",
                  "cargo": "cargo-pinned", "npm-lockfile": "npm-lockfile-only"}
NODE_IMAGE = "node@sha256:91800df00693b328158b9ed5ed77eb28d63afdba500fed37789eed57dc17e214"
CASES = {
    "npm": ["npm-group/package.json", "npm-range/package.json", "npm-major/package.json"],
    "pnpm": ["web/package.json", "web/pnpm-lock.yaml", "web/pnpm-workspace.yaml"],
    "cargo": ["rust-pin/Cargo.toml", "rust-pin/Cargo.lock"],
    "npm-lockfile": ["npm-range/package.json", "npm-range/package-lock.json"],
}


def require(ok: bool, reason: str) -> None:
    if not ok:
        raise SchedulerError(reason)


def validate(case: str, repo_id: int, image: str, files: list[str]) -> None:
    require(case in CASES, "unsupported case")
    require(type(repo_id) is int and repo_id == REPO_ID, "wrong repository")
    require(image == IMAGE, "wrong immutable digest")
    require(files == CASES[case], "wrong fixture scope")
    require(all(not Path(p).is_absolute() and ".." not in Path(p).parts for p in files),
            "unsafe fixture path")


def preview(case: str, cli: str, root: Path, repo_id: int) -> tuple[int, str]:
    if case == "npm":
        scenarios = []
        policies = {
            "npm-group": {"version": 1, "updates": {"groups": {"tools": {
                "ecosystem": "npm", "packages": ["ms", "picocolors"], "manifests": ["package.json"]}}}},
            "npm-range": {"version": 1, "updates": {}},
            "npm-major": {"version": 1, "updates": {"npm": {"is-number": {"major": "propose"}}}},
        }
        for folder, policy in policies.items():
            config = root.parent / (folder + "-policy.json")
            config.write_text(json.dumps(policy), encoding="utf-8")
            args = [cli, "monitor", "--path", str(root / folder), "--target", str(repo_id),
                    "--minimum-days", "7", "--config", str(config)]
            proc = subprocess.run(args, text=True, capture_output=True, timeout=300, check=False)
            report = json.loads(proc.stdout) if proc.stdout else {}
            require(proc.returncode == 0 and report.get("plan", {}).get("complete") is True,
                    "npm fixture monitor did not complete")
            entries = report.get("plan", {}).get("entries", [])
            if folder == "npm-group":
                require(len(entries) == 2 and all("tools" in x.get("matched_groups", []) for x in entries),
                        "grouped npm candidate scope mismatch")
            elif folder == "npm-range":
                require(any(x.get("footprint") == "lockfile_only" for x in entries),
                        "lockfile-only candidate missing")
            else:
                require(any(x.get("category") == "major" and x.get("policy") == "propose" for x in entries),
                        "opt-in major candidate missing")
            scenarios.append({"fixture": folder, "status": report.get("status"),
                              "candidates": len(entries), "checks": "passed"})
        return 0, json.dumps(scenarios, sort_keys=True)
    elif case == "pnpm":
        args = [cli, "pnpm-inventory", "--path", str(root / "web")]
    elif case == "cargo":
        args = [cli, "cargo-inventory", "--path", str(root / "rust-pin")]
    proc = subprocess.run(args, text=True, capture_output=True, timeout=300, check=False)
    return proc.returncode, (proc.stdout + proc.stderr)[:8000]


def prepare_lockfile(runner: Runner, repo: dict, root: Path, workspace: Path) -> tuple[dict, Path, dict]:
    config = workspace / "npm-lockfile-policy.json"
    write_json(config, {"version": 1, "managers": ["npm"],
                        "exclude_paths": ["npm-group", "npm-major", "package.json", "pyproject.toml",
                                          "uv-group", "uv-range", "uv.lock", "web", "web-range",
                                          "web-group", "rust-pin", "rust-range", ".github", "registry"]})
    status, monitor = command_json([runner.upkeep, "monitor", "--path", str(root), "--config", str(config),
                                    "--target", str(REPO_ID), "--minimum-days", "7"])
    require(status == 0 and monitor.get("plan", {}).get("complete") is True
            and monitor["plan"].get("base_revision") == BASE_SHA,
            "lockfile candidate plan is incomplete or has a different base")
    entries = monitor["plan"].get("entries", [])
    require(len(entries) == 1 and entries[0].get("declaration", {}).get("manifest") == "npm-range/package.json"
            and entries[0].get("declaration", {}).get("name") == "picocolors"
            and entries[0].get("footprint") == "lockfile_only" and entries[0].get("target") == "1.1.1",
            "lockfile candidate differs from the approved fixed case")
    plan = workspace / "plan.json"
    write_json(plan, monitor["plan"])
    identity = subprocess.check_output(["docker", "image", "inspect", "--format", "{{.Id}} {{.Os}}/{{.Architecture}}",
                                        NODE_IMAGE], text=True, stderr=subprocess.DEVNULL, timeout=30).strip().split()
    require(identity == [NODE_IMAGE.split("@", 1)[1], "linux/amd64"], "unexpected resolver image identity")
    cache = workspace / "npm-cache"
    proc = subprocess.run(["npm", "cache", "add", "--cache", str(cache), "--ignore-scripts", "--no-audit",
                           "--no-fund", "--registry=https://registry.npmjs.org", "picocolors@1.1.1"],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=300, check=False)
    require(proc.returncode == 0, "could not seed the bounded npm resolver cache")
    patch = workspace / "candidate.patch"
    status, report = command_json([runner.upkeep, "prepare", "--path", str(root), "--config", str(config),
                                   "--plan", str(plan), "--manifest", "npm-range/package.json",
                                   "--group", "dependencies", "--package", "picocolors", "--target", "1.1.1",
                                   "--resolver-image", identity[0], "--resolver-cache", str(cache),
                                   "--delivery-report", "--output", str(patch)])
    require(status == 0 and report.get("base_revision") == BASE_SHA and report.get("schema_version") == 1,
            "RC3 preparation did not bind the approved base")
    require(sorted(report.get("files", {})) == ["npm-range/package-lock.json", "npm-range/package.json"]
            and len(report.get("updates", [])) == 1
            and report["updates"][0].get("lockfile_only") is True
            and report["updates"][0].get("baseline") == "1.1.0"
            and report["updates"][0].get("target") == "1.1.1",
            "prepared lockfile patch differs from the fixed case")
    patch_sha = hashlib.sha256(patch.read_bytes()).hexdigest()
    require(patch_sha == report.get("patch_sha256"), "patch hash differs from preparation evidence")
    report_path = workspace / "report.json"
    write_json(report_path, report)
    target = workspace / "target.json"
    write_json(target, target_descriptor(repo, runner.app_id, runner.bot_id))
    status, rendered = command_json([runner.upkeep, "render-pr", "--report", str(report_path), "--patch", str(patch)])
    require(status == 0 and rendered.get("title") == "chore(deps): Update picocolors from 1.1.0 to 1.1.1",
            "native PR rendering differs from the fixed candidate")
    delivery = ["--path", str(root), "--target", str(target), "--report", str(report_path), "--patch", str(patch)]
    status, native_preview = command_json([runner.upkeep, "github-preview", *delivery])
    require(status == 0 and native_preview.get("publication") == "eligible"
            and native_preview.get("expected_base") == BASE_SHA
            and native_preview.get("patch_sha256") == patch_sha
            and native_preview.get("pull_request", {}).get("base") == "main",
            "native GitHub preview rejected the exact fixed patch")
    return native_preview, patch, report_path


def verify_app_pr(runner: Runner, preview: dict, rendered: dict, patch_sha: str) -> dict:
    token = runner.token(REPO_ID, {"contents": "read", "pull_requests": "read"})
    try:
        branch = preview["pull_request"]["head"]
        query = urlencode({"state": "all", "head": f"{OWNER}:{branch}", "base": "main", "per_page": 100})
        matches = api(f"/repos/{REPO}/pulls?{query}", token)
        require(isinstance(matches, list) and len(matches) == 1, "native App PR history is missing or ambiguous")
        pr = api(f"/repos/{REPO}/pulls/{matches[0]['number']}", token)
        require(pr.get("state") == "open" and pr.get("draft") is True
                and pr.get("user", {}).get("id") == BOT_ID
                and pr.get("head", {}).get("repo", {}).get("id") == REPO_ID
                and pr.get("head", {}).get("ref") == branch
                and pr.get("base", {}).get("ref") == "main"
                and pr.get("base", {}).get("sha") == BASE_SHA
                and pr.get("title") == rendered.get("title") and pr.get("body") == rendered.get("body")
                and patch_sha in pr.get("body", ""),
                "native App PR differs from the exact reviewed patch")
        files = api(f"/repos/{REPO}/pulls/{pr['number']}/files?per_page=100", token)
        require(isinstance(files, list) and [x.get("filename") for x in files] == ["npm-range/package-lock.json"],
                "native App PR changed files outside the lockfile-only scope")
        return {"number": pr["number"], "url": pr["html_url"], "author": pr["user"]["login"],
                "head": pr["head"]["sha"], "title": pr["title"], "patch_sha256": patch_sha}
    finally:
        revoke(token)


def run() -> int:
    case = os.environ.get("UPKEEP_REGISTRY_CASE", "")
    phase = os.environ.get("UPKEEP_REGISTRY_PHASE", "preview")
    approved_patch = os.environ.get("UPKEEP_APPROVED_PATCH_SHA256", "")
    require(phase in {"preview", "publish"}, "unsupported phase")
    if phase == "publish":
        require(case == "npm-lockfile" and re.fullmatch(r"[0-9a-f]{64}", approved_patch) is not None,
                "publish phase requires one fixed lockfile case and exact approved patch digest")
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    app_id, bot_id = int(os.environ.get("UPKEEP_APP_ID", "0")), int(os.environ.get("UPKEEP_BOT_ID", "0"))
    cli = os.environ.get("UPKEEP_BINARY", "")
    require(bool(key) and app_id == APP_ID and bot_id == BOT_ID and bool(cli),
            "missing trusted runner configuration")
    installation = api(f"/users/{OWNER}/installation", jwt(app_id, key))
    require(installation.get("app_id") == APP_ID and installation.get("account", {}).get("id") == 168067651
            and installation.get("suspended_at") is None and type(installation.get("id")) is int,
            "unexpected App installation")
    runner = Runner(app_id, bot_id, installation["id"], key, cli)
    token = runner.token(REPO_ID, {"contents": "read"})
    try:
        repo = api(f"/repositories/{REPO_ID}", token)
        require(repo.get("id") == REPO_ID and repo.get("full_name") == REPO and repo.get("private") is True
                and repo.get("default_branch") == "main" and not repo.get("archived"),
                "unexpected private canary")
        with tempfile.TemporaryDirectory(prefix="upkeep-registry-preview-") as temp:
            root = Path(temp) / "checkout"
            head = api(f"/repos/{REPO}/git/ref/heads/main", token).get("object", {}).get("sha", "")
            require(head == BASE_SHA, "canary main differs from the reviewed fixed baseline")
            checkout(repo, token, root, head)
            manifest = json.loads((root / "registry-cases.json").read_text(encoding="utf-8"))
            require(manifest.get("target_repository_id") == REPO_ID and manifest.get("image") == IMAGE,
                    "manifest target or image mismatch")
            entry = next((x for x in manifest.get("cases", []) if x.get("id") == MANIFEST_CASES.get(case)), None)
            require(entry is not None, "case not in fixed manifest")
            files = CASES[case]
            validate(case, REPO_ID, IMAGE, files)
            require(all((root / p).is_file() for p in files), "fixture file missing")
            if case == "npm-lockfile":
                native_preview, patch, report_path = prepare_lockfile(runner, repo, root, Path(temp))
                patch_sha = native_preview["patch_sha256"]
                rendered_status, rendered = command_json([runner.upkeep, "render-pr", "--report", str(report_path),
                                                          "--patch", str(patch)])
                require(rendered_status == 0, "native PR rendering failed")
                if phase == "preview":
                    print(json.dumps({"phase": phase, "case": case, "repository_id": REPO_ID,
                                      "base": head, "image": IMAGE, "patch_sha256": patch_sha,
                                      "publication": native_preview["publication"],
                                      "title": rendered["title"]}, sort_keys=True))
                    return 0
                require(approved_patch == patch_sha, "approved patch digest does not match prepared bytes")
                target = Path(temp) / "target.json"
                report = Path(temp) / "report.json"
                delivery = ["--path", str(root), "--target", str(target), "--report", str(report),
                            "--patch", str(patch)]
                first = runner.invoke_publication(repo, [runner.upkeep, "github-publish", *delivery])
                require(first in {"created", "existing", "reconciled"}, "native App publish was deferred")
                second = runner.invoke_publication(repo, [runner.upkeep, "github-publish", *delivery])
                require(second in {"existing", "reconciled"}, "native App replay did not reuse the same proposal")
                readback = verify_app_pr(runner, native_preview, rendered, patch_sha)
                print(json.dumps({"phase": phase, "case": case, "first": first, "replay": second,
                                  "repository_id": REPO_ID, "base": head, "image": IMAGE,
                                  "pull_request": readback}, sort_keys=True))
                return 0
            status, output = preview(case, cli, root, REPO_ID)
            print(json.dumps({"phase": phase, "case": case, "repository_id": REPO_ID, "base": head,
                              "image": IMAGE, "exit_code": status, "output": output}, sort_keys=True))
            return 0 if status == 0 and phase == "preview" else 2
    finally:
        revoke(token)


def self_test() -> None:
    validate("npm", REPO_ID, IMAGE, CASES["npm"])
    negatives = [
        ("npm", REPO_ID + 1, IMAGE, CASES["npm"]),
        ("npm", REPO_ID, IMAGE.replace("75b330", "85b330"), CASES["npm"]),
        ("npm", REPO_ID, IMAGE, ["../package.json"]),
    ]
    for args in negatives:
        try:
            validate(*args)
        except SchedulerError:
            continue
        raise AssertionError("negative control passed")
    print("3 negative controls rejected")


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--self-test"]:
            self_test()
        else:
            raise SystemExit(run())
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        print("private registry preview failed closed")
        raise SystemExit(1)
