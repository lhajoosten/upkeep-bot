#!/usr/bin/env python3
"""Fixed-scope, read-only RC3 previews for the private registry canary."""
from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import re
from dataclasses import dataclass
from urllib.parse import urlencode
from contextlib import contextmanager
from pathlib import Path

sys.path.append(str(Path(__file__).resolve().parent))
from github_pin_publisher import PublicationFailure, Runner, command_json, target_descriptor, write_json
from github_scheduler import GitHubRequestError, SchedulerError, api, checkout, jwt, revoke

OWNER = "lhajoosten"
REPO = "lhajoosten/upkeep-rc3-registry-canary"
REPO_ID = 1520762595
APP_ID = 6211988
BOT_ID = 368993582
BASE_SHA = "150d1d8c491964de475fe63f274a3bc233f129dd"
IMAGE = "docker.io/lhajoosten/upkeep-bot@sha256:75b330f5b79cb0de8f2762cb7d1b0902aa3d80074481af44bd4616084b48b25e"
MANIFEST_CASES = {"npm": "npm-grouped-patch", "pnpm": "pnpm-catalog",
                  "cargo": "cargo-pinned", "npm-lockfile": "npm-lockfile-only"}
NODE_IMAGE = "node@sha256:4efb752c7d33702f7c9411ee09342c53b41dacc97fa06620593b20c33521bc7c"
NODE_CONFIG_ID = "sha256:7df5359c70915aa7be1b0e979c65bc453c7e1377e1151462ffd1ab02ab066104"
CASES = {
    "npm": ["npm-group/package.json", "npm-range/package.json", "npm-major/package.json"],
    "pnpm": ["web/package.json", "web/pnpm-lock.yaml", "web/pnpm-workspace.yaml"],
    "cargo": ["rust-pin/Cargo.toml", "rust-pin/Cargo.lock"],
    "npm-lockfile": ["npm-range/package.json", "npm-range/package-lock.json"],
}

@dataclass(frozen=True)
class RunContext:
    phase: str
    approved_patch: str
    runner: Runner
    repo: dict
    root: Path
    workspace: Path
    head: str


@dataclass(frozen=True)
class LockfileInputs:
    runner: Runner
    root: Path
    workspace: Path
    config: Path
    plan: Path
    cache: Path
    resolver: str


@dataclass(frozen=True)
class PreparedLockfile:
    preview: dict
    rendered: dict
    patch: Path
    report: Path
    resolver_input: str


SAFE_STAGES = frozenset({
    "preflight", "app_installation", "mint_scoped_token", "target_base_rules",
    "preview_preparation", "patch_digest", "native_publish", "native_readback",
})
SAFE_CODES = re.compile(r"[a-z][a-z0-9_]{0,63}")
SAFE_REFUSALS = {
    "lockfile candidate monitor failed": "lockfile_monitor_refused",
    "RC3 preparation failed": "rc3_prepare_refused",
    "approved patch digest does not match prepared bytes": "approved_digest_mismatch",
    "native App publish was deferred": "app_publish_deferred",
    "native App replay did not reuse the same proposal": "app_replay_mismatch",
    "native App PR history is missing or ambiguous": "app_pr_history_ambiguous",
    "native App PR is not an open draft": "app_pr_state_mismatch",
    "native PR author is not the Upkeep App": "app_author_mismatch",
    "native PR head repository mismatch": "app_head_repository_mismatch",
    "native PR branch differs from preview": "app_branch_mismatch",
    "native PR base ref is not main": "app_base_ref_mismatch",
    "native PR base SHA differs from approved baseline": "app_base_sha_mismatch",
    "native PR title mismatch": "app_title_mismatch",
    "native PR body mismatch": "app_body_mismatch",
    "native PR body omits the approved patch digest": "app_digest_missing",
    "native App PR changed files outside the lockfile-only scope": "app_files_scope_mismatch",
}


class CanaryStageFailure(Exception):
    """Failure details restricted to fixed stages and sanitized scalar fields."""

    def __init__(self, stage: str, *, category: str | None = None, reason: str | None = None,
                 error_type: str | None = None, http_status: int | None = None,
                 exit_code: int | None = None):
        super().__init__("private registry stage failed closed")
        self.stage = stage
        self.category = category
        self.reason = reason
        self.error_type = error_type
        self.http_status = http_status
        self.exit_code = exit_code


def safe_code(value: object, fallback: str) -> str:
    return value if isinstance(value, str) and SAFE_CODES.fullmatch(value) else fallback


def safe_type_name(value: object) -> str:
    return value if isinstance(value, str) and re.fullmatch(r"[A-Za-z][A-Za-z0-9]{0,63}", value) else "Exception"


def safe_error_type(error: BaseException) -> str:
    return safe_type_name(type(error).__name__)


def safe_failure_message(error: CanaryStageFailure) -> str:
    stage = error.stage if error.stage in SAFE_STAGES else "preflight"
    fields = [f"stage={stage}"]
    if error.category is not None:
        fields.append(f"category={safe_code(error.category, 'publication_failure')}")
    if error.reason is not None:
        fields.append(f"reason={safe_code(error.reason, 'refusal')}")
    if error.error_type is not None:
        fields.append(f"error_type={safe_type_name(error.error_type)}")
    if type(error.http_status) is int and 100 <= error.http_status <= 599:
        fields.append(f"http_status={error.http_status}")
    if type(error.exit_code) is int and -255 <= error.exit_code <= 255:
        fields.append(f"exit_code={error.exit_code}")
    return "private registry failed closed " + " ".join(fields)


@contextmanager
def diagnostic_stage(stage: str):
    stage = stage if stage in SAFE_STAGES else "preflight"
    try:
        yield
    except CanaryStageFailure:
        raise
    except PublicationFailure as error:
        category = safe_code(getattr(error, "category", None), "publication_failure")
        raise CanaryStageFailure(stage, category=category, error_type=safe_error_type(error)) from None
    except GitHubRequestError as error:
        status = error.status if type(error.status) is int and 100 <= error.status <= 599 else None
        raise CanaryStageFailure(stage, error_type="GitHubRequestError", http_status=status) from None
    except subprocess.CalledProcessError as error:
        code = error.returncode if type(error.returncode) is int and -255 <= error.returncode <= 255 else None
        raise CanaryStageFailure(stage, error_type="CalledProcessError", exit_code=code) from None
    except Exception as error:
        reason = SAFE_REFUSALS.get(str(error))
        if reason is not None:
            raise CanaryStageFailure(stage, reason=reason) from None
        raise CanaryStageFailure(stage, error_type=safe_error_type(error)) from None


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


def npm_policy(folder: str) -> dict:
    values = {
        "npm-group": {"version": 1, "updates": {"groups": {"tools": {
            "ecosystem": "npm", "packages": ["ms", "picocolors"], "manifests": ["package.json"]}}}},
        "npm-range": {"version": 1, "updates": {}},
        "npm-major": {"version": 1, "updates": {"npm": {"is-number": {"major": "propose"}}}},
    }
    return values[folder]


def verify_npm_entries(folder: str, entries: list[dict]) -> None:
    if folder == "npm-group":
        require(len(entries) == 2, "grouped npm candidate count mismatch")
        require(all("tools" in item.get("matched_groups", []) for item in entries),
                "grouped npm candidate scope mismatch")
        return
    if folder == "npm-range":
        require(any(item.get("footprint") == "lockfile_only" for item in entries),
                "lockfile-only candidate missing")
        return
    require(any(item.get("category") == "major" and item.get("policy") == "propose" for item in entries),
            "opt-in major candidate missing")


def preview_npm_case(cli: str, root: Path, repo_id: int, folder: str) -> dict:
    config = root.parent / (folder + "-policy.json")
    write_json(config, npm_policy(folder))
    args = [cli, "monitor", "--path", str(root / folder), "--target", str(repo_id),
            "--minimum-days", "7", "--config", str(config)]
    proc = subprocess.run(args, text=True, capture_output=True, timeout=300, check=False)
    report = json.loads(proc.stdout) if proc.stdout else {}
    require(proc.returncode == 0 and report.get("plan", {}).get("complete") is True,
            "npm fixture monitor did not complete")
    entries = report.get("plan", {}).get("entries", [])
    verify_npm_entries(folder, entries)
    return {"fixture": folder, "status": report.get("status"),
            "candidates": len(entries), "checks": "passed"}


def preview(case: str, cli: str, root: Path, repo_id: int) -> tuple[int, str]:
    if case == "npm":
        scenarios = [preview_npm_case(cli, root, repo_id, folder)
                     for folder in ("npm-group", "npm-range", "npm-major")]
        return 0, json.dumps(scenarios, sort_keys=True)
    args_by_case = {
        "pnpm": [cli, "pnpm-inventory", "--path", str(root / "web")],
        "cargo": [cli, "cargo-inventory", "--path", str(root / "rust-pin")],
    }
    proc = subprocess.run(args_by_case[case], text=True, capture_output=True, timeout=300, check=False)
    return proc.returncode, (proc.stdout + proc.stderr)[:8000]


def lockfile_config(workspace: Path) -> Path:
    config = workspace / "npm-lockfile-policy.json"
    write_json(config, {"version": 1, "managers": ["npm"],
                        "exclude_paths": ["npm-group", "npm-major", "package.json", "pyproject.toml",
                                          "uv-group", "uv-range", "uv.lock", "web", "web-range",
                                          "web-group", "rust-pin", "rust-range", ".github", "registry"]})
    return config


def verified_lockfile_plan(runner: Runner, root: Path, workspace: Path, config: Path) -> Path:
    status, monitor = command_json([runner.upkeep, "monitor", "--path", str(root), "--config", str(config),
                                    "--target", str(REPO_ID), "--minimum-days", "7"])
    if status != 0:
        raise CanaryStageFailure("preview_preparation", reason="rc3_exit", exit_code=status)
    plan_data = monitor.get("plan", {})
    require(plan_data.get("complete") is True, "lockfile candidate plan is incomplete")
    require(plan_data.get("base_revision") == BASE_SHA, "lockfile plan has a different base")
    entries = plan_data.get("entries", [])
    require(len(entries) == 1, "unexpected lockfile candidate count")
    item = entries[0]
    require(item.get("declaration", {}).get("manifest") == "npm-range/package.json"
            and item.get("declaration", {}).get("name") == "picocolors",
            "lockfile candidate identity mismatch")
    require(item.get("footprint") == "lockfile_only" and item.get("target") == "1.1.1",
            "lockfile candidate target mismatch")
    plan = workspace / "plan.json"
    write_json(plan, plan_data)
    return plan


def validate_resolver_metadata(local: dict, manifest: dict) -> str:
    manifest_digest = NODE_IMAGE.split("@", 1)[1]
    require(local.get("Id") in {manifest_digest, NODE_CONFIG_ID},
            "local resolver image ID matches neither pinned manifest nor verified config digest")
    require(local.get("Os") == "linux" and local.get("Architecture") == "amd64",
            "resolver image platform is not linux/amd64")
    require(NODE_IMAGE in local.get("RepoDigests", []), "local resolver RepoDigest differs from the pinned manifest")
    require(manifest.get("mediaType") == "application/vnd.oci.image.manifest.v1+json",
            "resolver reference is not a platform image manifest")
    require(manifest.get("config", {}).get("digest") == NODE_CONFIG_ID,
            "resolver image config digest differs from the reviewed config")
    return local["Id"]


def resolver_identity() -> str:
    raw_local = subprocess.check_output(["docker", "image", "inspect", NODE_IMAGE],
                                        text=True, stderr=subprocess.DEVNULL, timeout=30)
    raw_manifest = subprocess.check_output(["docker", "buildx", "imagetools", "inspect", NODE_IMAGE, "--raw"],
                                           text=True, stderr=subprocess.DEVNULL, timeout=60)
    local_values = json.loads(raw_local)
    require(isinstance(local_values, list) and len(local_values) == 1, "resolver image inspect is ambiguous")
    local = local_values[0]
    manifest = json.loads(raw_manifest)
    return validate_resolver_metadata(local, manifest)


def seed_npm_cache(workspace: Path) -> Path:
    cache = workspace / "npm-cache"
    proc = subprocess.run(["npm", "cache", "add", "--cache", str(cache), "--ignore-scripts", "--no-audit",
                           "--no-fund", "--registry=https://registry.npmjs.org", "picocolors@1.1.1"],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=300, check=False)
    require(proc.returncode == 0, "could not seed the bounded npm resolver cache")
    return cache


def verify_preparation(report: dict, patch: Path) -> str:
    require(report.get("base_revision") == BASE_SHA and report.get("schema_version") == 1,
            "RC3 preparation did not bind the approved base")
    require(sorted(report.get("files", {})) == ["npm-range/package-lock.json", "npm-range/package.json"],
            "prepared report contains unexpected files")
    updates = report.get("updates", [])
    require(len(updates) == 1, "prepared report has an unexpected update count")
    update = updates[0]
    require(update.get("lockfile_only") is True and update.get("baseline") == "1.1.0"
            and update.get("target") == "1.1.1", "prepared patch differs from the lockfile case")
    patch_sha = hashlib.sha256(patch.read_bytes()).hexdigest()
    require(patch_sha == report.get("patch_sha256"), "patch hash differs from preparation evidence")
    return patch_sha


def prepare_lockfile_report(inputs: LockfileInputs) -> tuple[dict, Path]:
    runner, root, workspace, config, plan, cache, resolver = (inputs.runner, inputs.root, inputs.workspace,
                                                               inputs.config, inputs.plan, inputs.cache, inputs.resolver)
    patch = workspace / "candidate.patch"
    status, report = command_json([runner.upkeep, "prepare", "--path", str(root), "--config", str(config),
                                   "--plan", str(plan), "--manifest", "npm-range/package.json",
                                   "--group", "dependencies", "--package", "picocolors", "--target", "1.1.1",
                                   "--resolver-image", resolver, "--resolver-cache", str(cache),
                                   "--delivery-report", "--output", str(patch)])
    if status != 0:
        raise CanaryStageFailure("preview_preparation", reason="rc3_exit", exit_code=status)
    require(report.get("resolver_image") == resolver, "RC3 resolver input differs from local image identity")
    verify_preparation(report, patch)
    report_path = workspace / "report.json"
    write_json(report_path, report)
    return report, patch


def verify_native_preview(status: int, preview: dict, patch_sha: str) -> None:
    if status != 0:
        raise CanaryStageFailure("preview_preparation", reason="rc3_exit", exit_code=status)
    require(preview.get("publication") == "eligible" and preview.get("expected_base") == BASE_SHA,
            "native GitHub preview rejected the baseline")
    require(preview.get("patch_sha256") == patch_sha, "native preview patch digest mismatch")
    require(preview.get("pull_request", {}).get("base") == "main", "native preview base is not main")


def prepare_lockfile(context: RunContext) -> PreparedLockfile:
    runner, repo, root, workspace = context.runner, context.repo, context.root, context.workspace
    config = lockfile_config(workspace)
    plan = verified_lockfile_plan(runner, root, workspace, config)
    resolver = resolver_identity()
    cache = seed_npm_cache(workspace)
    inputs = LockfileInputs(runner, root, workspace, config, plan, cache, resolver)
    report, patch = prepare_lockfile_report(inputs)
    patch_sha = verify_preparation(report, patch)
    report_path = workspace / "report.json"
    target = workspace / "target.json"
    write_json(target, target_descriptor(repo, runner.app_id, runner.bot_id))
    status, rendered = command_json([runner.upkeep, "render-pr", "--report", str(report_path), "--patch", str(patch)])
    require(status == 0, "native PR rendering failed")
    require(rendered.get("title") == "chore(deps): Update picocolors from 1.1.0 to 1.1.1",
            "native PR title differs from fixed candidate")
    delivery = ["--path", str(root), "--target", str(target), "--report", str(report_path), "--patch", str(patch)]
    status, native_preview = command_json([runner.upkeep, "github-preview", *delivery])
    verify_native_preview(status, native_preview, patch_sha)
    return PreparedLockfile(native_preview, rendered, patch, report_path, resolver)


def pr_query(token: str, branch: str) -> dict:
    query = urlencode({"state": "all", "head": f"{OWNER}:{branch}", "base": "main", "per_page": 100})
    matches = api(f"/repos/{REPO}/pulls?{query}", token)
    require(isinstance(matches, list) and len(matches) == 1, "native App PR history is missing or ambiguous")
    return api(f"/repos/{REPO}/pulls/{matches[0]['number']}", token)


def verify_pr_identity(pr: dict, branch: str) -> None:
    require(pr.get("state") == "open" and pr.get("draft") is True, "native App PR is not an open draft")
    require(pr.get("user", {}).get("id") == BOT_ID, "native PR author is not the Upkeep App")
    require(pr.get("head", {}).get("repo", {}).get("id") == REPO_ID, "native PR head repository mismatch")
    require(pr.get("head", {}).get("ref") == branch, "native PR branch differs from preview")
    require(pr.get("base", {}).get("ref") == "main", "native PR base ref is not main")
    require(pr.get("base", {}).get("sha") == BASE_SHA, "native PR base SHA differs from approved baseline")


def verify_pr_content(pr: dict, rendered: dict, patch_sha: str) -> None:
    require(pr.get("title") == rendered.get("title"), "native PR title mismatch")
    require(pr.get("body") == rendered.get("body"), "native PR body mismatch")
    require(patch_sha in pr.get("body", ""), "native PR body omits the approved patch digest")


def verify_pr_files(token: str, number: int) -> None:
    files = api(f"/repos/{REPO}/pulls/{number}/files?per_page=100", token)
    require(isinstance(files, list) and [x.get("filename") for x in files] == ["npm-range/package-lock.json"],
            "native App PR changed files outside the lockfile-only scope")


def verify_app_pr(runner: Runner, preview_data: dict, rendered: dict, patch_sha: str) -> dict:
    token = runner.token(REPO_ID, {"contents": "read", "pull_requests": "read"})
    try:
        branch = preview_data["pull_request"]["head"]
        pr = pr_query(token, branch)
        verify_pr_identity(pr, branch)
        verify_pr_content(pr, rendered, patch_sha)
        verify_pr_files(token, pr["number"])
        return {"number": pr["number"], "url": pr["html_url"], "author": pr["user"]["login"],
                "head": pr["head"]["sha"], "title": pr["title"], "patch_sha256": patch_sha}
    finally:
        revoke(token)


def publish_lockfile(context: RunContext, prepared: PreparedLockfile) -> dict:
    runner, repo = context.runner, context.repo
    patch_sha = prepared.preview["patch_sha256"]
    with diagnostic_stage("patch_digest"):
        require(context.approved_patch == patch_sha, "approved patch digest does not match prepared bytes")
    target = prepared.report.parent / "target.json"
    write_json(target, target_descriptor(repo, runner.app_id, runner.bot_id))
    delivery = ["--path", str(context.root), "--target", str(target),
                "--report", str(prepared.report), "--patch", str(prepared.patch)]
    with diagnostic_stage("native_publish"):
        first = runner.invoke_publication(repo, [runner.upkeep, "github-publish", *delivery])
        require(first in {"created", "existing", "reconciled"}, "native App publish was deferred")
        replay = runner.invoke_publication(repo, [runner.upkeep, "github-publish", *delivery])
        require(replay in {"existing", "reconciled"}, "native App replay did not reuse the same proposal")
    with diagnostic_stage("native_readback"):
        readback = verify_app_pr(runner, prepared.preview, prepared.rendered, patch_sha)
    return {"first": first, "replay": replay, "pull_request": readback}


def run_lockfile_case(context: RunContext) -> int:
    with diagnostic_stage("preview_preparation"):
        prepared = prepare_lockfile(context)
    patch_sha = prepared.preview["patch_sha256"]
    if context.phase == "preview":
        output = {"phase": context.phase, "case": "npm-lockfile", "repository_id": REPO_ID,
                  "base": context.head, "image": IMAGE, "patch_sha256": patch_sha,
                  "resolver_manifest": NODE_IMAGE, "resolver_input": prepared.resolver_input,
                  "resolver_config_digest": NODE_CONFIG_ID,
                  "publication": prepared.preview["publication"], "title": prepared.rendered["title"]}
    else:
        output = {"phase": context.phase, "case": "npm-lockfile", "repository_id": REPO_ID,
                  "base": context.head, "image": IMAGE, **publish_lockfile(context, prepared)}
    print(json.dumps(output, sort_keys=True))
    return 0


def run_other_case(phase: str, case: str, cli: str, root: Path) -> int:
    status, output = preview(case, cli, root, REPO_ID)
    print(json.dumps({"phase": phase, "case": case, "repository_id": REPO_ID,
                      "base": BASE_SHA, "image": IMAGE, "exit_code": status, "output": output}, sort_keys=True))
    return 0 if status == 0 and phase == "preview" else 2


def verify_manifest(root: Path, case: str) -> None:
    manifest = json.loads((root / "registry-cases.json").read_text(encoding="utf-8"))
    require(manifest.get("target_repository_id") == REPO_ID and manifest.get("image") == IMAGE,
            "manifest target or image mismatch")
    entry_id = MANIFEST_CASES.get(case)
    require(entry_id is not None, "case not in fixed manifest")
    entry = next((x for x in manifest.get("cases", []) if x.get("id") == entry_id), None)
    require(entry is not None, "case not in fixed manifest")
    require(all((root / path).is_file() for path in CASES[case]), "fixture file missing")


def load_runner(cli: str) -> Runner:
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    app_id, bot_id = int(os.environ.get("UPKEEP_APP_ID", "0")), int(os.environ.get("UPKEEP_BOT_ID", "0"))
    require(bool(key) and app_id == APP_ID and bot_id == BOT_ID and bool(cli),
            "missing trusted runner configuration")
    installation = api(f"/users/{OWNER}/installation", jwt(app_id, key))
    require(installation.get("app_id") == APP_ID and installation.get("account", {}).get("id") == 168067651
            and installation.get("suspended_at") is None and type(installation.get("id")) is int,
            "unexpected App installation")
    return Runner(app_id, bot_id, installation["id"], key, cli)


def run() -> int:
    case = os.environ.get("UPKEEP_REGISTRY_CASE", "")
    phase = os.environ.get("UPKEEP_REGISTRY_PHASE", "preview")
    approved_patch = os.environ.get("UPKEEP_APPROVED_PATCH_SHA256", "")
    cli = os.environ.get("UPKEEP_BINARY", "")
    with diagnostic_stage("target_base_rules"):
        require(phase in {"preview", "publish"}, "unsupported phase")
        require(case in CASES, "unsupported fixed canary case")
        require(phase == "preview" or case == "npm-lockfile", "publish is limited to lockfile-only case")
        if phase == "publish":
            require(re.fullmatch(r"[0-9a-f]{64}", approved_patch) is not None,
                    "publish phase requires exact approved patch SHA-256")
    with diagnostic_stage("app_installation"):
        runner = load_runner(cli)
    with diagnostic_stage("mint_scoped_token"):
        token = runner.token(REPO_ID, {"contents": "read"})
    try:
        with diagnostic_stage("target_base_rules"):
            repo = api(f"/repositories/{REPO_ID}", token)
            require(repo.get("id") == REPO_ID and repo.get("full_name") == REPO and repo.get("private") is True,
                    "unexpected private canary")
            require(repo.get("default_branch") == "main" and not repo.get("archived"),
                    "unexpected canary default branch state")
            head = api(f"/repos/{REPO}/git/ref/heads/main", token).get("object", {}).get("sha", "")
            require(head == BASE_SHA, "canary main differs from the reviewed fixed baseline")
            with tempfile.TemporaryDirectory(prefix="upkeep-registry-preview-") as temp:
                workspace = Path(temp)
                root = workspace / "checkout"
                checkout(repo, token, root, head)
                verify_manifest(root, case)
                if case == "npm-lockfile":
                    context = RunContext(phase, approved_patch, runner, repo, root, workspace, head)
                    return run_lockfile_case(context)
                return run_other_case(phase, case, cli, root)
    finally:
        with diagnostic_stage("mint_scoped_token"):
            revoke(token)


def self_test() -> None:
    validate("npm", REPO_ID, IMAGE, CASES["npm"])
    local = {"Id": NODE_IMAGE.split("@", 1)[1], "Os": "linux", "Architecture": "amd64",
             "RepoDigests": [NODE_IMAGE]}
    manifest = {"mediaType": "application/vnd.oci.image.manifest.v1+json",
                "config": {"digest": NODE_CONFIG_ID}}
    require(validate_resolver_metadata(local, manifest) == local["Id"], "resolver manifest-ID positive control failed")
    config_id_local = {**local, "Id": NODE_CONFIG_ID}
    require(validate_resolver_metadata(config_id_local, manifest) == NODE_CONFIG_ID,
            "resolver config-ID positive control failed")
    for invalid_local, invalid_manifest in [
        ({**local, "Id": "sha256:" + "0" * 64}, manifest),
        (local, {**manifest, "config": {"digest": "sha256:" + "0" * 64}}),
    ]:
        try:
            validate_resolver_metadata(invalid_local, invalid_manifest)
        except SchedulerError:
            continue
        raise AssertionError("resolver identity negative control passed")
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
    print("5 negative controls rejected")


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--self-test"]:
            self_test()
        else:
            raise SystemExit(run())
    except CanaryStageFailure as error:
        print(safe_failure_message(error), file=sys.stderr)
        raise SystemExit(1)
    except Exception as error:
        safe = CanaryStageFailure("preflight", error_type=safe_error_type(error))
        print(safe_failure_message(safe), file=sys.stderr)
        raise SystemExit(1)
