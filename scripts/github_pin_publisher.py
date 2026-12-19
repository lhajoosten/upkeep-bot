#!/usr/bin/env python3
"""Schedule draft-only publication of explicitly approved reusable workflow pins."""
from __future__ import annotations

import base64
import collections
from contextlib import contextmanager
import hashlib
import json
import os
import re
import subprocess
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

from github_scheduler import (
    MAX_RESPONSE, REPOSITORY, GitHubRequestError, SchedulerError, api, checkout, discover_installation,
    installation_repositories, jwt, list_items, mint, revoke,
)

VERSION = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")
SHA = re.compile(r"[0-9a-f]{40}")
DIGEST = re.compile(r"[0-9a-f]{64}")
WORKFLOW = re.compile(r"\.github/workflows/[A-Za-z0-9_.-]+\.ya?ml")


class PublicationFailure(SchedulerError):
    """An aggregate diagnostic composed exclusively of controlled categories."""

    def __init__(self, category: str):
        super().__init__("Publication stage failed.")
        self.category = category


@contextmanager
def stage(category: str):
    try:
        yield
    except PublicationFailure:
        raise
    except GitHubRequestError as error:
        raise PublicationFailure(f"{category}_http_{error.status}") from error
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError) as error:
        raise PublicationFailure(category) from error


NATIVE_ERRORS = {
    "GitHub receipt state requires active creation, update, deletion and history rules": "receipt_rules",
    "GitHub installation token must be scoped to the target repository": "token_scope",
    "runner must authorize the GitHub repository, base ref, App and bot identity": "runner_identity",
    "GitHub repository identity differs from target": "repository_identity",
    "invalid or unverified GitHub publication state": "receipt_state",
    "GitHub publication state has an interrupted candidate; replay its exact inputs": "interrupted_candidate",
    "GitHub publication state update did not converge": "receipt_readback",
    "GitHub publication state moved; retry from current state": "receipt_moved",
    "prior GitHub pull request identity changed": "prior_identity",
    "prior GitHub pull request state requires review": "prior_state",
    "GitHub write was rejected or outcome is ambiguous": "github_write",
    "GitHub write outcome is ambiguous": "github_write_ambiguous",
    "GitHub base advanced; regenerate the plan and patch": "base_advanced",
    "workflow evidence is invalid, stale, unverified or ambiguous": "workflow_evidence",
}


def native_failure(stderr: bytes) -> str:
    # Never echo stderr: it can contain paths, source names, or untrusted data.
    raw = stderr.decode("utf-8", errors="replace").strip()
    if raw.startswith("error: "):
        raw = raw.removeprefix("error: ")
    if raw in NATIVE_ERRORS:
        return NATIVE_ERRORS[raw]
    match = re.fullmatch(r"GitHub write rejected \((blob|tree|commit|ref|pull|other), HTTP ([1-5][0-9]{2})\)", raw)
    if match:
        return f"github_write_{match[1]}_{match[2]}"
    status = re.fullmatch(r"GitHub request returned HTTP ([1-5][0-9]{2})", raw)
    if status:
        return f"github_read_{status[1]}"
    return "native_command"


@dataclass(frozen=True)
class PinPolicy:
    repository_id: int
    consumer_file: str
    source_repository: str
    source_path: str
    current_version: str
    current_commit: str
    target_version: str
    target_commit: str
    target_tree: str

    def validate(self) -> None:
        if type(self.repository_id) is not int or self.repository_id <= 0:
            raise SchedulerError("Invalid publication repository identity.")
        if not REPOSITORY.fullmatch(self.source_repository):
            raise SchedulerError("Invalid approved source repository.")
        if not all(WORKFLOW.fullmatch(path) for path in (self.consumer_file, self.source_path)):
            raise SchedulerError("Invalid approved workflow path.")
        if not all(VERSION.fullmatch(version) for version in (self.current_version, self.target_version)):
            raise SchedulerError("Invalid approved release version.")
        if not all(SHA.fullmatch(value) for value in (self.current_commit, self.target_commit, self.target_tree)):
            raise SchedulerError("Invalid approved release tree or commit.")
        if self.current_commit == self.target_commit:
            raise SchedulerError("Approved update must change the pinned commit.")


def policies(raw: str) -> dict[int, list[PinPolicy]]:
    if len(raw.encode()) > 64 * 1024:
        raise SchedulerError("Publication policy exceeds its limit.")
    config = json.loads(raw)
    if set(config) != {"version", "pins"} or config["version"] != 1:
        raise SchedulerError("Unsupported publication policy.")
    pins = config["pins"]
    if not isinstance(pins, list) or not pins or len(pins) > 64:
        raise SchedulerError("Invalid publication policy count.")
    result: dict[int, list[PinPolicy]] = {}
    seen = set()
    for item in pins:
        policy = PinPolicy(**item)
        policy.validate()
        identity = (policy.repository_id, policy.source_repository.lower())
        if identity in seen:
            raise SchedulerError("Multiple policies share a native workflow publication identity.")
        seen.add(identity)
        result.setdefault(policy.repository_id, []).append(policy)
    return result


def release(repository: str, version: str, commit: str, tree: str | None = None) -> dict:
    tag = f"v{version}"
    metadata = api(f"/repos/{repository}/releases/tags/{tag}", None)
    if (metadata["tag_name"] != tag or metadata["immutable"] is not True
            or metadata["draft"] is not False or metadata["prerelease"] is not False):
        raise SchedulerError("Approved upstream release is not immutable and stable.")
    resolved = api(f"/repos/{repository}/commits/{tag}", None)
    if resolved["sha"] != commit or (tree is not None and resolved["commit"]["tree"]["sha"] != tree):
        raise SchedulerError("Approved release commit or tree differs from GitHub.")
    return metadata


def target_workflow_hash(policy: PinPolicy) -> str:
    content = api(f"/repos/{policy.source_repository}/contents/{policy.source_path}?ref={policy.target_commit}", None)
    if content["type"] != "file" or content["path"] != policy.source_path or content["encoding"] != "base64":
        raise SchedulerError("Approved workflow is not a regular GitHub file.")
    raw = base64.b64decode(content["content"].replace("\n", ""), validate=True)
    if len(raw) != content["size"] or len(raw) > 1024 * 1024:
        raise SchedulerError("Approved workflow size differs or exceeds its limit.")
    blob = hashlib.sha1(f"blob {len(raw)}\0".encode() + raw, usedforsecurity=False).hexdigest()
    if content["sha"] != blob:
        raise SchedulerError("Approved workflow blob content differs.")
    return hashlib.sha256(raw).hexdigest()


def command_json(args: list[str], env: dict[str, str] | None = None) -> tuple[int, dict]:
    with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
        result = subprocess.run(
            args, env=env, stdout=output, stderr=errors, timeout=180, check=False
        )
        if result.returncode not in (0, 4):
            errors.seek(0)
            raise PublicationFailure(native_failure(errors.read(4096)))
        output.seek(0)
        raw = output.read(MAX_RESPONSE + 1)
        if len(raw) > MAX_RESPONSE:
            raise SchedulerError("Upkeep publication evidence exceeded its limit.")
    document = json.loads(raw)
    if not isinstance(document, dict):
        raise SchedulerError("Invalid Upkeep publication evidence.")
    return result.returncode, document


def eligible_pin(inventory: dict, policy: PinPolicy) -> dict | None:
    file = inventory["files"].get(policy.consumer_file)
    if not file:
        return None
    source = {"host": "github", "repository": policy.source_repository, "path": policy.source_path}
    matches = [
        pin for pin in file["pins"] if pin["status"] == "pinned" and pin["source"] == source
    ]
    if len(matches) != 1 or matches[0]["commit"] != policy.current_commit:
        return None
    if not DIGEST.fullmatch(file["input_sha256"]) or not SHA.fullmatch(inventory["base_revision"]):
        raise SchedulerError("Invalid consumer workflow evidence.")
    return {"source": source, "input_sha256": file["input_sha256"]}


def evidence(repo: dict, inventory: dict, policy: PinPolicy, pin: dict) -> dict:
    release(policy.source_repository, policy.current_version, policy.current_commit)
    target = release(policy.source_repository, policy.target_version, policy.target_commit, policy.target_tree)
    url = f"https://github.com/{policy.source_repository}/releases/tag/v{policy.target_version}"
    if target["html_url"] != url:
        raise SchedulerError("Approved release URL differs.")
    return {
        "schema_version": 1, "repository": repo["full_name"], "base_revision": inventory["base_revision"],
        "file": policy.consumer_file, **pin,
        "current_commit": policy.current_commit, "current_version": policy.current_version,
        "target_commit": policy.target_commit, "target_version": policy.target_version,
        "target_file_sha256": target_workflow_hash(policy),
        "release": {
            "kind": "github", "immutable": True, "draft": False, "prerelease": False,
            "tree": policy.target_tree, "tag_name": f"v{policy.target_version}",
            "resolved_commit": policy.target_commit, "html_url": url,
        },
        "repository_approval": {
            "repository_url": f"https://github.com/{policy.source_repository}",
            "commit": policy.target_commit, "tree": policy.target_tree, "approved": True,
        },
    }


def scoped_token(installation: int, app_id: int, key: str, repo_id: int, permissions: dict) -> str:
    token = mint(installation, jwt(app_id, key), permissions, repo_id)
    try:
        if [item["id"] for item in list_items("/installation/repositories", token, "repositories")] != [repo_id]:
            raise SchedulerError("Unexpected publication token repository scope.")
    except (SchedulerError, KeyError, TypeError, ValueError):
        revoke(token)
        raise
    return token


def open_proposals(repo: dict, token: str) -> list[dict]:
    pulls = api(f"/repos/{repo['full_name']}/pulls?state=open&base=main&per_page=100", token)
    if not isinstance(pulls, list) or len(pulls) >= 100:
        raise SchedulerError("Could not establish repository publication capacity.")
    return [pr for pr in pulls if pr["head"]["repo"] is not None
            and pr["head"]["repo"]["id"] == repo["id"] and pr["head"]["ref"].startswith("upkeep/")]


def recovery_base(repo: dict, token: str, proposal: dict, bot_id: int) -> str | None:
    if proposal["draft"] is not True or proposal["user"]["id"] != bot_id:
        return None
    head = proposal["head"]["sha"]
    if not SHA.fullmatch(head):
        raise SchedulerError("Invalid existing proposal head.")
    commit = api(f"/repos/{repo['full_name']}/git/commits/{head}", token)
    parents = commit["parents"]
    if commit["sha"] != head or len(parents) != 1 or not SHA.fullmatch(parents[0]["sha"]):
        raise SchedulerError("Existing proposal lacks a verified original base.")
    return parents[0]["sha"]


def target_descriptor(repo: dict, app_id: int, bot_id: int) -> dict:
    owner, name = repo["full_name"].split("/")
    return {"owner": owner, "repository": name, "repository_id": repo["id"],
            "app_id": app_id, "bot_id": bot_id, "branch": "main", "rollout": {"mode": "publish"}}


def write_json(path: Path, data: dict) -> None:
    path.write_text(json.dumps(data, sort_keys=True), encoding="utf-8")


@dataclass(frozen=True)
class PinRun:
    repo: dict
    workspace: Path
    args: list[str]
    occupied: bool


@dataclass(frozen=True)
class Runner:
    app_id: int
    bot_id: int
    installation: int
    key: str = field(repr=False)
    upkeep: str

    def token(self, repo_id: int, permissions: dict) -> str:
        return scoped_token(self.installation, self.app_id, self.key, repo_id, permissions)

    def publish(self, repo: dict, args: list[str], authorization: Path) -> str:
        return self.invoke_publication(repo, args + ["--publish-github", str(authorization)], workflow=True)

    def invoke_publication(self, repo: dict, args: list[str], workflow: bool = False) -> str:
        permissions = {"contents": "write", "pull_requests": "write"}
        if workflow:
            permissions["workflows"] = "write"
        with stage("publication_token"):
            token = self.token(repo["id"], permissions)
        try:
            env = {
                **os.environ, "UPKEEP_GITHUB_TOKEN": token,
                "UPKEEP_GITHUB_REPOSITORY_ID": str(repo["id"]),
                "UPKEEP_GITHUB_TARGET_REF": "refs/heads/main",
                "UPKEEP_GITHUB_APP_ID": str(self.app_id),
                "UPKEEP_GITHUB_BOT_ID": str(self.bot_id),
            }
            with stage("native_publication"):
                _, report = command_json(args + ["--persist-state"], env)
            observation = report["observation"]
            outcome = observation["outcome"]
            if outcome == "deferred" and observation.get("reason") in {"closed_review", "capacity"}:
                return observation["reason"]
            if outcome not in {"created", "existing", "reconciled", "deferred"}:
                raise SchedulerError("Unexpected GitHub draft publication outcome.")
            return outcome
        finally:
            revoke(token)

    def run_consumer(self, repo: dict, approved: list[PinPolicy]) -> str:
        if not REPOSITORY.fullmatch(repo["full_name"]) or repo["default_branch"] != "main":
            raise SchedulerError("Unexpected publication repository or target branch.")
        with tempfile.TemporaryDirectory(prefix="upkeep-pin-") as directory:
            workspace = Path(directory)
            consumer = workspace / "checkout"
            with stage("checkout_token"):
                token = self.token(repo["id"], {"contents": "read", "pull_requests": "read"})
            try:
                with stage("capacity"):
                    proposals = open_proposals(repo, token)
                    original = self.recovery_revision(repo, token, proposals)
                if proposals and original is None:
                    return "capacity_deferred"
                with stage("checkout"):
                    checkout(repo, token, consumer, original)
            finally:
                revoke(token)
            args = [self.upkeep, "workflow-pins", "--path", str(consumer)]
            status, inventory = command_json(args)
            if status == 4 or inventory["complete"] is not True:
                return "partial"
            return self.publish_approved(PinRun(repo, workspace, args, bool(proposals)), approved, inventory)

    def recovery_revision(self, repo: dict, token: str, proposals: list[dict]) -> str | None:
        if len(proposals) != 1:
            return None
        return recovery_base(repo, token, proposals[0], self.bot_id)

    def publish_approved(self, run: PinRun, approved: list[PinPolicy], inventory: dict) -> str:
        dismissed = False
        for policy in approved:
            pin = eligible_pin(inventory, policy)
            if pin is None:
                continue
            with stage("release_evidence"):
                approved_evidence = evidence(run.repo, inventory, policy, pin)
            outcome = self.publish_pin(run, approved_evidence)
            if outcome == "closed_review":
                dismissed = True
                continue
            if outcome != "capacity":
                return outcome
        if run.occupied:
            return "capacity_deferred"
        return "closed_review" if dismissed else "no_candidate"

    def publish_pin(self, run: PinRun, data: dict) -> str:
        repo, workspace = run.repo, run.workspace
        evidence_path = workspace / "evidence.json"
        write_json(evidence_path, data)
        args = run.args + ["--repository", repo["full_name"], "--evidence", str(evidence_path)]
        with stage("preview"):
            status, preview_report = command_json(args)
        if status != 0:
            return "partial"
        preview = preview_report["preview"]
        if preview["approved_tree"] != data["repository_approval"]["tree"] or preview["file"] != data["file"]:
            raise SchedulerError("Preview differs from the approved pin.")
        if not all(DIGEST.fullmatch(preview[key]) for key in ("evidence_sha256", "result_sha256")):
            raise SchedulerError("Invalid pin preview digests.")
        authorization = workspace / "authorization.json"
        write_json(authorization, {
            "target": target_descriptor(repo, self.app_id, self.bot_id),
            "evidence_sha256": preview["evidence_sha256"], "result_sha256": preview["result_sha256"],
        })
        if run.occupied:
            args = [*args, "--reconcile-only"]
        return self.publish(repo, args, authorization)


def collect_results(active: list[dict], approved: dict[int, list[PinPolicy]], runner: Runner) -> collections.Counter:
    summary = collections.Counter()
    for repo in active:
        if repo["id"] not in approved:
            summary["not_enrolled"] += 1
            continue
        try:
            summary[runner.run_consumer(repo, approved[repo["id"]])] += 1
        except PublicationFailure as error:
            summary["failed"] += 1
            summary[f"failure_{error.category}"] += 1
        except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
            summary["failed"] += 1
    return summary


def run() -> int:
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    config = os.environ.pop("UPKEEP_PIN_POLICIES", "")
    try:
        app_id = int(os.environ["UPKEEP_APP_ID"])
        bot_id = int(os.environ["UPKEEP_BOT_ID"])
        owner = os.environ["UPKEEP_OWNER"]
        binary = os.environ["UPKEEP_BINARY"]
        if not key or bot_id <= 0:
            raise SchedulerError("Missing publication identity.")
        approved = policies(config)
        installation = discover_installation(app_id, owner, key)
        repositories = installation_repositories(installation, app_id, key)
        active = [repo for repo in repositories if not repo["archived"] and repo["owner"]["login"] == owner]
        if not active or not set(approved).issubset({repo["id"] for repo in active}):
            raise SchedulerError("The approved consumer set differs from the installed repositories.")
        runner = Runner(app_id, bot_id, installation, key, binary)
        summary = collect_results(active, approved, runner)
        print(f"Active repositories evaluated: {len(active)}")
        for outcome, count in sorted(summary.items()):
            print(f"workflow publication {outcome}: {count}")
        return int(summary["failed"] > 0)
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        print("Upkeep workflow publication could not establish a verified configuration or installation.")
        return 1


if __name__ == "__main__":
    raise SystemExit(run())
