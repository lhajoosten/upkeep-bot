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

from github_receipts import read_receipts, synchronization_id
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
    "GitHub synchronization is interrupted; reconcile it first": "sync_pending",
    "GitHub synchronization head did not converge": "sync_head",
    "GitHub synchronization requires receipt readback": "sync_readback",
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
    call_count: int = 1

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


@dataclass(frozen=True)
class PinGroup:
    pins: tuple[PinPolicy, ...]

    @property
    def repository_id(self) -> int:
        return self.pins[0].repository_id

    @property
    def source_repository(self) -> str:
        return self.pins[0].source_repository

    @classmethod
    def from_items(cls, items: list[dict]) -> PinGroup:
        if not isinstance(items, list) or not 1 <= len(items) <= 64:
            raise SchedulerError("Invalid workflow group membership.")
        if any("call_count" not in item for item in items):
            raise SchedulerError("Grouped policy requires explicit call counts.")
        pins = tuple(PinPolicy(**item) for item in items)
        for pin in pins:
            pin.validate()
            if type(pin.call_count) is not int or not 1 <= pin.call_count <= 256:
                raise SchedulerError("Invalid approved workflow call count.")
        group = cls(pins)
        group.validate()
        return group

    def validate(self) -> None:
        first = self.pins[0]
        identity = lambda pin: (pin.repository_id, pin.source_repository, pin.current_version,
                                pin.current_commit, pin.target_version, pin.target_commit, pin.target_tree)
        if any(identity(pin) != identity(first) for pin in self.pins):
            raise SchedulerError("Workflow group must share one approved release transition.")
        if len({(pin.consumer_file, pin.source_path) for pin in self.pins}) != len(self.pins):
            raise SchedulerError("Workflow group repeats a call-site mapping.")
        if not 2 <= sum(pin.call_count for pin in self.pins) <= 256:
            raise SchedulerError("Workflow group call count is outside its limit.")


Policy = PinPolicy | PinGroup


def grouped_policies(raw: str) -> dict[int, list[Policy]]:
    if len(raw.encode()) > 64 * 1024:
        raise SchedulerError("Publication policy exceeds its limit.")
    config = json.loads(raw)
    if set(config) != {"version", "groups"} or config["version"] != 2:
        raise SchedulerError("Unsupported grouped publication policy.")
    groups = config["groups"]
    if not isinstance(groups, list) or not 1 <= len(groups) <= 64:
        raise SchedulerError("Invalid publication group count.")
    result: dict[int, list[Policy]] = {}
    for items in groups:
        group = PinGroup.from_items(items)
        result.setdefault(group.repository_id, []).append(group)
    return result


def configured_policies(single: str, grouped: str) -> dict[int, list[Policy]]:
    result = policies(single) if single else {}
    for repo_id, groups in (grouped_policies(grouped) if grouped else {}).items():
        result.setdefault(repo_id, []).extend(groups)
    if not result:
        raise SchedulerError("Missing publication policies.")
    for candidates in result.values():
        if len({policy.source_repository.lower() for policy in candidates}) != len(candidates):
            raise SchedulerError("Multiple policies share a native workflow publication identity.")
    return result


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
        if "call_count" in item:
            raise SchedulerError("Legacy policy must select exactly one call.")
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


def workflow_bytes(policy: PinPolicy, commit: str) -> bytes:
    content = api(f"/repos/{policy.source_repository}/contents/{policy.source_path}?ref={commit}", None)
    if content["type"] != "file" or content["path"] != policy.source_path or content["encoding"] != "base64":
        raise SchedulerError("Approved workflow is not a regular GitHub file.")
    raw = base64.b64decode(content["content"].replace("\n", ""), validate=True)
    if len(raw) != content["size"] or len(raw) > 1024 * 1024:
        raise SchedulerError("Approved workflow size differs or exceeds its limit.")
    blob = hashlib.sha1(f"blob {len(raw)}\0".encode() + raw, usedforsecurity=False).hexdigest()
    if content["sha"] != blob:
        raise SchedulerError("Approved workflow blob content differs.")
    return raw


def target_workflow_hash(policy: PinPolicy) -> str:
    return hashlib.sha256(workflow_bytes(policy, policy.target_commit)).hexdigest()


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
    if len(matches) != policy.call_count or any(pin["commit"] != policy.current_commit for pin in matches):
        return None
    if not DIGEST.fullmatch(file["input_sha256"]) or not SHA.fullmatch(inventory["base_revision"]):
        raise SchedulerError("Invalid consumer workflow evidence.")
    return {"source": source, "input_sha256": file["input_sha256"]}


def evidence(repo: dict, inventory: dict, policy: PinPolicy, pin: dict, target_hash: str | None = None) -> dict:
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
        "target_file_sha256": target_hash or target_workflow_hash(policy),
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


def source_call_count(inventory: dict, source_repository: str) -> int:
    return sum(1 for file in inventory["files"].values() for pin in file["pins"]
               if pin.get("source") and pin["source"]["host"] == "github"
               and pin["source"]["repository"].lower() == source_repository.lower())


def group_evidence(repo: dict, inventory: dict, group: PinGroup) -> dict | None:
    selected = [eligible_pin(inventory, policy) for policy in group.pins]
    if any(pin is None for pin in selected):
        return None
    if source_call_count(inventory, group.source_repository) != sum(policy.call_count for policy in group.pins):
        return None
    members = []
    for policy, pin in zip(group.pins, selected, strict=True):
        current = workflow_bytes(policy, policy.current_commit).decode("utf-8")
        target = workflow_bytes(policy, policy.target_commit).decode("utf-8")
        members.append({
            "evidence": evidence(repo, inventory, policy, pin, hashlib.sha256(target.encode()).hexdigest()),
            "call_count": policy.call_count, "current_workflow": current, "target_workflow": target,
        })
    return {"schema_version": 2, "members": members}


def approved_evidence(repo: dict, inventory: dict, policy: Policy) -> dict | None:
    if isinstance(policy, PinGroup):
        return group_evidence(repo, inventory, policy)
    pin = eligible_pin(inventory, policy)
    return evidence(repo, inventory, policy, pin) if pin is not None else None


def verify_group_preview(preview: dict, data: dict) -> str:
    expected = collections.Counter()
    for member in data["members"]:
        record = member["evidence"]
        expected[record["file"], record["source"]["path"], record["target_file_sha256"]] += member["call_count"]
    actual = collections.Counter((member["file"], member["source_path"], member["target_file_sha256"]) for member in preview["members"])
    if actual != expected or set(preview["files"]) != {path for path, _, _ in expected}:
        raise SchedulerError("Grouped preview differs from approved calls.")
    return data["members"][0]["evidence"]["repository_approval"]["tree"]


def verify_preview(preview: dict, data: dict) -> None:
    if data.get("schema_version") == 2:
        tree = verify_group_preview(preview, data)
    else:
        tree = data["repository_approval"]["tree"]
        if preview["file"] != data["file"]:
            raise SchedulerError("Preview differs from the approved pin.")
    if preview["approved_tree"] != tree:
        raise SchedulerError("Preview differs from the approved tree.")
    if not all(DIGEST.fullmatch(preview[key]) for key in ("evidence_sha256", "result_sha256")):
        raise SchedulerError("Invalid pin preview digests.")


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
    if commit["sha"] != head:
        raise SchedulerError("Existing proposal lacks a verified original base.")
    if len(parents) == 1 and SHA.fullmatch(parents[0]["sha"]):
        return parents[0]["sha"]
    return synchronized_base(repo, token, proposal, parents)


def synchronized_base(repo: dict, token: str, proposal: dict, parents: list[dict]) -> str | None:
    if len(parents) != 2 or not all(SHA.fullmatch(parent["sha"]) for parent in parents):
        raise SchedulerError("Existing proposal lacks a verified original base.")
    document = read_receipts(repo, token)
    matches = [entry for entry in document["entries"].values() if entry["prior"] is not None
               and entry["prior"]["id"] == proposal["number"] and entry["prior"]["source"] == proposal["head"]["ref"]]
    if len(matches) != 1:
        raise SchedulerError("Synchronized proposal lacks a verified receipt.")
    entry = matches[0]
    prior = entry["prior"]
    if entry.get("sync") is not None:
        return None
    if prior["head"] != proposal["head"]["sha"] or prior.get("synchronized_base") != parents[1]["sha"]:
        raise SchedulerError("Synchronized proposal differs from its receipt.")
    return parents[1]["sha"]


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

    def authorized_environment(self, repo: dict, token: str) -> dict[str, str]:
        return {
            **os.environ, "UPKEEP_GITHUB_TOKEN": token,
            "UPKEEP_GITHUB_REPOSITORY_ID": str(repo["id"]),
            "UPKEEP_GITHUB_TARGET_REF": "refs/heads/main",
            "UPKEEP_GITHUB_APP_ID": str(self.app_id),
            "UPKEEP_GITHUB_BOT_ID": str(self.bot_id),
        }

    def invoke_publication(self, repo: dict, args: list[str], workflow: bool = False) -> str:
        permissions = {"contents": "write", "pull_requests": "write"}
        if workflow:
            permissions["workflows"] = "write"
        with stage("publication_token"):
            token = self.token(repo["id"], permissions)
        try:
            env = self.authorized_environment(repo, token)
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

    def run_consumer(self, repo: dict, approved: list[Policy]) -> str:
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
        if synchronization_id(read_receipts(repo, token)) is not None:
            return None
        return recovery_base(repo, token, proposals[0], self.bot_id)

    def publish_approved(self, run: PinRun, approved: list[Policy], inventory: dict) -> str:
        dismissed = False
        for policy in approved:
            with stage("release_evidence"):
                data = approved_evidence(run.repo, inventory, policy)
            if data is None:
                continue
            outcome = self.publish_pin(run, data)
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
        verify_preview(preview, data)
        authorization = workspace / "authorization.json"
        write_json(authorization, {
            "target": target_descriptor(repo, self.app_id, self.bot_id),
            "evidence_sha256": preview["evidence_sha256"], "result_sha256": preview["result_sha256"],
        })
        if run.occupied:
            args = [*args, "--reconcile-only"]
        return self.publish(repo, args, authorization)


def collect_results(active: list[dict], approved: dict[int, list[Policy]], runner: Runner) -> collections.Counter:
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
    grouped = os.environ.pop("UPKEEP_PIN_GROUP_POLICIES", "")
    try:
        app_id = int(os.environ["UPKEEP_APP_ID"])
        bot_id = int(os.environ["UPKEEP_BOT_ID"])
        owner = os.environ["UPKEEP_OWNER"]
        binary = os.environ["UPKEEP_BINARY"]
        if not key or bot_id <= 0:
            raise SchedulerError("Missing publication identity.")
        approved = configured_policies(config, grouped)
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
