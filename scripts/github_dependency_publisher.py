#!/usr/bin/env python3
"""Publish one policy-approved dependency draft per eligible consumer."""
from __future__ import annotations

import collections
import json
import os
import re
import stat
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

from github_workspace_inputs import WorkspaceSelection, relative
from github_scheduler import SchedulerError, checkout, discover_installation, installation_repositories, revoke
from github_cargo import CargoProject, validate_policy as validate_cargo_policy
from github_pnpm import Project, cache_version, validate_policy as validate_pnpm_policy
from github_pnpm_tools import NODE_BASE, build_resolver
from github_pin_publisher import (PublicationFailure, Runner, SHA, command_json, open_proposals,
                                  target_descriptor, write_json)

IMAGE = re.compile(r"ghcr\.io/lhajoosten/[a-z0-9][a-z0-9._/-]*@sha256:[0-9a-f]{64}")
RESOLVER_IMAGE = re.compile(r"(?:ghcr\.io/(?:lhajoosten/[a-z0-9][a-z0-9._/-]*|astral-sh/uv)|docker\.io/library/(?:node|rust))@sha256:[0-9a-f]{64}")
IMAGE_ID = re.compile(r"sha256:[0-9a-f]{64}")


@dataclass(frozen=True)
class Policy:
    repository_id: int
    resolver_image: str
    cache_image: str
    feed_policy: dict | None = None
    configuration: dict | None = None
    allow_public_registry: bool = False
    candidate: dict | None = None
    approved_base: str | None = None
    approved_manifests: list[str] | None = None
    pnpm_workspace: str | None = None
    cargo_workspace: str | None = None

    def validate(self) -> None:
        if type(self.repository_id) is not int or self.repository_id <= 0:
            raise SchedulerError("Invalid consumer identity.")
        if not RESOLVER_IMAGE.fullmatch(self.resolver_image) or not IMAGE.fullmatch(self.cache_image):
            raise SchedulerError("Resolver and cache must be approved immutable GHCR images.")
        self.validate_approval()

    def validate_approval(self) -> None:
        if self.feed_policy is not None and not isinstance(self.feed_policy, dict):
            raise SchedulerError("Invalid approved feed routing.")
        if self.configuration is not None and not isinstance(self.configuration, dict):
            raise SchedulerError("Invalid approved consumer configuration.")
        if type(self.allow_public_registry) is not bool:
            raise SchedulerError("Invalid private registry authorization.")
        self.validate_candidate()
        if self.approved_base is not None and not SHA.fullmatch(self.approved_base):
            raise SchedulerError("Invalid approved consumer revision.")
        self.validate_manifest_scope()
        self.validate_workspace_scope()

    def validate_candidate(self) -> None:
        if self.candidate is None:
            return
        if self.candidate.get("kind") == "python_group":
            raise SchedulerError("Recurring Python groups require an approved recurring project scope.")
        if self.pnpm_workspace is None or self.candidate.get("kind") != "pnpm_group":
            selection_args(self.candidate)

    def validate_workspace_scope(self) -> None:
        if self.pnpm_workspace is not None and self.cargo_workspace is not None:
            raise SchedulerError("Select one workspace ecosystem per policy.")
        if self.pnpm_workspace is not None:
            validate_pnpm_policy(self.pnpm_workspace, self.candidate)
        elif self.cargo_workspace is not None:
            validate_cargo_policy(self.cargo_workspace, self.candidate)
        else:
            return
        if self.approved_base is None or self.approved_manifests is None:
            raise SchedulerError("Workspace publication requires a reviewed base and manifest scope.")

    def validate_manifest_scope(self) -> None:
        if self.approved_manifests is not None:
            if not isinstance(self.approved_manifests, list) or not all(isinstance(path, str) and path for path in self.approved_manifests):
                raise SchedulerError("Invalid approved manifest scope.")


def policies(raw: str) -> dict[int, Policy]:
    if len(raw.encode()) > 64 * 1024:
        raise SchedulerError("Dependency policy exceeds its limit.")
    config = json.loads(raw)
    if set(config) != {"version", "consumers"} or config["version"] != 1:
        raise SchedulerError("Unsupported dependency policy.")
    entries = config["consumers"]
    if not isinstance(entries, list) or not entries or len(entries) > 64:
        raise SchedulerError("Invalid consumer policy count.")
    result = {}
    for entry in entries:
        policy = Policy(**entry)
        policy.validate()
        if policy.repository_id in result:
            raise SchedulerError("Duplicate consumer policy.")
        result[policy.repository_id] = policy
    return result


def docker(*args: str, secret: str | None = None) -> str:
    result = subprocess.run(["docker", *args], input=secret, text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, check=False, timeout=300)
    if result.returncode:
        raise SchedulerError("Approved OCI image operation failed.")
    return result.stdout.strip()


def pull(image: str) -> str:
    docker("pull", "--platform", "linux/amd64", image)
    identity = docker("image", "inspect", "--format", "{{.Id}} {{.Os}}/{{.Architecture}}", image)
    local, platform = identity.split()
    if not IMAGE_ID.fullmatch(local) or platform != "linux/amd64":
        raise SchedulerError("Unexpected local image identity or platform.")
    return local


def validate_cache(cache: Path) -> None:
    total = count = 0
    for path in cache.rglob("*"):
        metadata = path.lstat()
        if not (stat.S_ISDIR(metadata.st_mode) or stat.S_ISREG(metadata.st_mode)):
            raise SchedulerError("Approved cache contains a nonregular entry.")
        if stat.S_ISREG(metadata.st_mode):
            total += metadata.st_size
        count += 1
        if count > 100_000 or total > 2 * 1024**3:
            raise SchedulerError("Approved cache exceeds its bounds.")
    if not count:
        raise SchedulerError("Approved cache is empty.")


def copy_cache(image: str, cache: Path) -> None:
    cache.mkdir(mode=0o700)
    # The cache is data only. No entrypoint or image executable is run.
    container = docker("create", "--network", "none", image, "/unused")
    try:
        docker("cp", f"{container}:/seed/.", str(cache))
        validate_cache(cache)
    finally:
        docker("rm", "-f", container)


def python_group_selection(candidate: dict) -> dict:
    if set(candidate) != {"kind", "manifest", "update_group", "members"}:
        raise SchedulerError("Invalid recurring Python group selection.")
    manifest, group = candidate["manifest"], candidate["update_group"]
    if not isinstance(manifest, str) or not isinstance(group, str) or relative(manifest).name != "pyproject.toml" or not re.fullmatch(r"[A-Za-z0-9_.-]{1,80}", group):
        raise SchedulerError("Invalid recurring Python group identity.")
    validate_python_group_members(candidate["members"], manifest)
    return {"kind": "group", "update_group": group}


def validate_python_group_members(members: list[dict], manifest: str) -> None:
    if not isinstance(members, list) or not 1 <= len(members) <= 32:
        raise SchedulerError("Invalid recurring Python group size.")
    packages = set()
    for member in members:
        if not isinstance(member, dict) or member.get("kind") != "individual" or member.get("manifest") != manifest:
            raise SchedulerError("Out-of-scope recurring Python group member.")
        selection_args(member)
        if member["package"] in packages:
            raise SchedulerError("Ambiguous recurring Python group member.")
        packages.add(member["package"])


def selection_args(candidate: dict) -> list[str]:
    if candidate["kind"] == "python_group":
        candidate = python_group_selection(candidate)
    if candidate["kind"] == "group":
        keys = ("update_group",)
    elif candidate["kind"] == "individual":
        keys = ("manifest", "group", "package", "target")
    else:
        raise SchedulerError("Unknown dependency selection.")
    if set(candidate) != {"kind", *keys} or not all(isinstance(candidate[key], str) and candidate[key] for key in keys):
        raise SchedulerError("Invalid dependency selection.")
    return [f"--{key.replace('_', '-')}={candidate[key]}" for key in keys]


def policy_options(policy: Policy, workspace: Path) -> tuple[list[str], list[str]]:
    options = []
    config_options = []
    if policy.configuration is not None:
        config = workspace / "config.json"
        write_json(config, policy.configuration)
        config_options = ["--config", str(config)]
    if policy.feed_policy is not None:
        feed = workspace / "feed.json"
        write_json(feed, policy.feed_policy)
        options = ["--feed-policy", str(feed)]
    return config_options, options


@dataclass(frozen=True)
class ConsumerCheckout:
    runner: Runner
    repo: dict
    workspace: Path
    consumer: Path


@dataclass(frozen=True)
class PlanOptions:
    config: list[str]
    feeds: list[str]
    seed_manifest: bool = False
    minimum_days: int = 0
    python_groups: bool = False


def scoped_python_candidates(selection: dict) -> list[dict]:
    candidates = []
    for item in selection["candidates"]:
        if item["kind"] != "group":
            candidates.append(item)
            continue
        members = selection["group_members"].get(item["update_group"], [])
        if not members:
            raise SchedulerError("Missing recurring Python group members.")
        candidate = {"kind": "python_group", "manifest": members[0]["manifest"],
                     "update_group": item["update_group"], "members": members}
        python_group_selection(candidate)
        candidates.append(candidate)
    return candidates


def select_plan(checkout: ConsumerCheckout, approved_candidate: dict | None,
                options: PlanOptions) -> tuple[Path, list[dict], str | None] | None:
    runner, repo, workspace, consumer = checkout.runner, checkout.repo, checkout.workspace, checkout.consumer
    status, monitor = command_json([runner.upkeep, "monitor", "--path", str(consumer), "--target", str(repo["id"]), "--minimum-days", str(options.minimum_days), *options.config, *options.feeds])
    if status != 0 or monitor["plan"]["complete"] is not True:
        return None
    plan = workspace / "plan.json"
    write_json(plan, monitor["plan"])
    args = [runner.upkeep, "prepare-select", "--path", str(consumer), "--plan", str(plan), "--limit", "10", *options.config]
    if approved_candidate is not None:
        approval = workspace / "approved-selection.json"
        if approved_candidate["kind"] == "python_group":
            if not options.python_groups:
                raise SchedulerError("Recurring Python group requires an approved project scope.")
            approved_candidate = python_group_selection(approved_candidate)
        write_json(approval, approved_candidate)
        args += ["--approved", str(approval)]
    if options.seed_manifest:
        args.append("--seed-manifest")
    if options.python_groups:
        args.extend(["--group-members", "--prefer-groups"])
    status, selection = command_json(args)
    if status != 0:
        return None
    candidates = scoped_python_candidates(selection) if options.python_groups else selection["candidates"]
    return plan, candidates, selection.get("seed_manifest")


@dataclass(frozen=True)
class Preparation:
    checkout: ConsumerCheckout
    plan: Path
    resolver: str
    cache: Path
    options: list[str]
    reconcile_only: bool

    def publish(self, workspace: Path, candidate: dict) -> str:
        workspace.mkdir()
        patch = workspace / "candidate.patch"
        args = [self.checkout.runner.upkeep, "prepare", "--path", str(self.checkout.consumer), "--plan", str(self.plan),
                "--resolver-image", self.resolver, "--resolver-cache", str(self.cache), "--delivery-report",
                "--output", str(patch), *self.options, *selection_args(candidate)]
        return publish_prepared(self.checkout, workspace, args, self.reconcile_only)


def publish_prepared(checkout: ConsumerCheckout, workspace: Path, args: list[str], reconcile_only: bool) -> str:
    runner, repo, consumer = checkout.runner, checkout.repo, checkout.consumer
    patch, report, target = (workspace / name for name in ("candidate.patch", "report.json", "target.json"))
    status, evidence = command_json(args)
    if status != 0:
        return "partial"
    write_json(report, evidence)
    write_json(target, target_descriptor(repo, runner.app_id, runner.bot_id))
    delivery = ["--path", str(consumer), "--target", str(target), "--report", str(report), "--patch", str(patch)]
    status, preview = command_json([runner.upkeep, "github-preview", *delivery])
    if status != 0 or preview["publication"] != "eligible":
        return "deferred"
    if reconcile_only:
        delivery.append("--reconcile-only")
    return runner.invoke_publication(repo, [runner.upkeep, "github-publish", *delivery])


def approved_manifest_scope(runner: Runner, consumer: Path, policy: Policy, config_options: list[str]) -> bool:
    status, inventory = command_json([runner.upkeep, "scan", "--path", str(consumer), "--format", "json", *config_options])
    return status == 0 and sorted(inventory["manifests"]) == sorted(policy.approved_manifests or [])


def workspace_resolver(policy: Policy, workspace: Path, project: Project | CargoProject) -> str:
    if isinstance(project, Project) and NODE_BASE.fullmatch(policy.resolver_image):
        return build_resolver(policy.resolver_image, project.version, workspace, docker)
    return pull(policy.resolver_image)


def prepare_workspace(checkout: ConsumerCheckout, policy: Policy, reconcile_only: bool) -> str:
    runner, workspace, consumer = checkout.runner, checkout.workspace, checkout.consumer
    cache_image = pull(policy.cache_image)
    cache = workspace / "cache"
    copy_cache(cache_image, cache)
    if policy.pnpm_workspace is not None:
        project = Project.select(runner.upkeep, WorkspaceSelection(consumer, policy.pnpm_workspace, workspace, policy.candidate, policy.approved_manifests), cache_version(cache))
    else:
        project = CargoProject.select(runner.upkeep, WorkspaceSelection(consumer, policy.cargo_workspace, workspace, policy.candidate, policy.approved_manifests))
    if project is None:
        return "capacity_deferred" if reconcile_only else "no_candidate"
    resolver = workspace_resolver(policy, workspace, project)
    patch = workspace / "candidate.patch"
    args = project.prepare_args(resolver, cache, policy.approved_base, patch)
    return publish_prepared(checkout, workspace, args, reconcile_only)


def prepare(checkout: ConsumerCheckout, policy: Policy, reconcile_only: bool = False) -> str:
    runner, repo, workspace, consumer = checkout.runner, checkout.repo, checkout.workspace, checkout.consumer
    if policy.pnpm_workspace is not None or policy.cargo_workspace is not None:
        return prepare_workspace(checkout, policy, reconcile_only)
    config_options, options = policy_options(policy, workspace)
    if repo.get("private") and not approved_manifest_scope(runner, consumer, policy, config_options):
        return "feed_review_required"
    result = select_plan(checkout, policy.candidate, PlanOptions(config_options, options))
    if result is None:
        return "partial"
    plan, candidates, _ = result
    if not candidates:
        return "capacity_deferred" if reconcile_only else "no_candidate"
    resolver = pull(policy.resolver_image)
    cache_image = pull(policy.cache_image)
    cache = workspace / "cache"
    copy_cache(cache_image, cache)
    preparation = Preparation(checkout, plan, resolver, cache, [*config_options, *options], reconcile_only)
    for index, candidate in enumerate(candidates):
        outcome = preparation.publish(workspace / f"candidate-{index}", candidate)
        if outcome not in {"closed_review", "capacity"}:
            return outcome
    return "capacity_deferred" if reconcile_only else "closed_review"


def current_revision(consumer: Path) -> str:
    revision = subprocess.check_output(["git", "-C", str(consumer), "rev-parse", "--verify", "HEAD"],
                                       stderr=subprocess.DEVNULL, timeout=30, text=True).strip()
    if not SHA.fullmatch(revision):
        raise SchedulerError("Invalid consumer checkout revision.")
    return revision


def run_consumer(runner: Runner, repo: dict, policy: Policy) -> str:
    if repo["private"] and (not policy.allow_public_registry or policy.configuration is None or policy.feed_policy is None or policy.approved_manifests is None):
        return "feed_review_required"
    with tempfile.TemporaryDirectory(prefix="upkeep-dependency-") as directory:
        workspace = Path(directory)
        consumer = workspace / "checkout"
        token = runner.token(repo["id"], {"contents": "read", "pull_requests": "read"})
        try:
            proposals = open_proposals(repo, token)
            original = runner.recovery_revision(repo, token, proposals)
            if proposals and original is None:
                return "capacity_deferred"
            checkout(repo, token, consumer, original)
        finally:
            revoke(token)
        if policy.approved_base is not None and current_revision(consumer) != policy.approved_base:
            return "policy_revision_changed"
        return prepare(ConsumerCheckout(runner, repo, workspace, consumer), policy, bool(proposals))


def collect_results(active: list[dict], approved: dict[int, Policy], runner: Runner) -> collections.Counter:
    summary = collections.Counter()
    for repo in active:
        if repo["id"] not in approved:
            summary["not_enrolled"] += 1
            continue
        try:
            summary[run_consumer(runner, repo, approved[repo["id"]])] += 1
        except PublicationFailure as error:
            summary["failed"] += 1
            summary[f"failure_{error.category}"] += 1
        except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
            summary["failed"] += 1
    return summary


def run() -> int:
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    config = os.environ.pop("UPKEEP_DEPENDENCY_POLICIES", "")
    registry_token = os.environ.pop("UPKEEP_GHCR_TOKEN", "")
    try:
        app_id, bot_id = int(os.environ["UPKEEP_APP_ID"]), int(os.environ["UPKEEP_BOT_ID"])
        owner, binary = os.environ["UPKEEP_OWNER"], os.environ["UPKEEP_BINARY"]
        if not key or not registry_token or bot_id <= 0:
            raise SchedulerError("Missing publication or registry identity.")
        approved = policies(config)
        installation = discover_installation(app_id, owner, key)
        repositories = installation_repositories(installation, app_id, key)
        active = [repo for repo in repositories if not repo["archived"] and repo["owner"]["login"] == owner]
        if not active or not set(approved).issubset({repo["id"] for repo in active}):
            raise SchedulerError("Approved consumers differ from the installed repositories.")
        with tempfile.TemporaryDirectory(prefix="upkeep-docker-") as credentials:
            os.environ["DOCKER_CONFIG"] = credentials
            docker("login", "ghcr.io", "--username", owner, "--password-stdin", secret=registry_token)
            summary = collect_results(active, approved, Runner(app_id, bot_id, installation, key, binary))
        print(f"Active repositories evaluated: {len(active)}")
        for outcome, count in sorted(summary.items()):
            print(f"dependency publication {outcome}: {count}")
        return int(summary["failed"] > 0)
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        print("Upkeep dependency publication could not establish a verified configuration or installation.")
        return 1


if __name__ == "__main__":
    raise SystemExit(run())
