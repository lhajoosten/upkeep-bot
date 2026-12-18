#!/usr/bin/env python3
"""Select, seed and publish recurring repository-scoped draft updates.

Private preparation evidence is persisted before native publication can reserve
an intent. An interrupted intent is always reconciled with that exact evidence.
The publisher logs aggregate outcomes only.
"""
from __future__ import annotations

import base64
import collections
import hashlib
import json
import os
import re
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

from github_dependency_publisher import current_revision, docker
from github_pin_publisher import PublicationFailure, Runner, SHA, command_json, open_proposals, stage, target_descriptor, write_json
from github_recurring_bundle import publish_bundle, recovery_bundle
from github_recurring_candidates import candidates
from github_recurring_policy import Refresh, Repository, Scope, policies
from github_scheduler import GitHubRequestError, SchedulerError, api, checkout, discover_installation, installation_repositories, revoke
from github_uv_cache import prepare_checked_out_cache

FINGERPRINT = re.compile(r"[0-9a-f]{64}")
MAX_ATTEMPTS = 10


def pending_intents(repo: dict, token: str) -> int:
    root = f"/repos/{repo['full_name']}"
    try:
        ref = api(root + "/git/ref/heads/upkeep/state", token)
    except GitHubRequestError as error:
        if error.status == 404:
            return 0
        raise
    head = ref["object"]["sha"]
    if ref["ref"] != "refs/heads/upkeep/state" or ref["object"]["type"] != "commit" or not SHA.fullmatch(head):
        raise SchedulerError("Invalid durable receipt ref.")
    blob = api(root + f"/contents/state.json?ref={head}", token)
    body = base64.b64decode(blob["content"].replace("\n", ""), validate=True)
    if blob["encoding"] != "base64" or len(body) > 1024 * 1024 or len(body) != blob["size"]:
        raise SchedulerError("Invalid durable receipt input.")
    blob_hash = hashlib.sha1(f"blob {len(body)}\0".encode() + body).hexdigest()
    if blob_hash != blob["sha"]:
        raise SchedulerError("Durable receipt blob identity differs.")
    document = json.loads(body)
    return count_pending(document)


def count_pending(document: dict) -> int:
    if set(document) != {"version", "entries"} or document["version"] != 1 or not isinstance(document["entries"], dict) or len(document["entries"]) > 1024:
        raise SchedulerError("Invalid durable receipt document.")
    return sum(entry_pending(scope, entry) for scope, entry in document["entries"].items())


def entry_pending(scope: str, entry: dict) -> bool:
    if not FINGERPRINT.fullmatch(scope) or set(entry) != {"prior", "pending"}:
        raise SchedulerError("Invalid durable receipt entry.")
    fingerprint = entry["pending"]
    if fingerprint is None:
        if entry["prior"] is None:
            raise SchedulerError("Empty durable receipt entry.")
        return False
    if not isinstance(fingerprint, str) or not FINGERPRINT.fullmatch(fingerprint):
        raise SchedulerError("Invalid pending receipt fingerprint.")
    return True


def base_ref(repo: dict, token: str) -> str:
    response = api(f"/repos/{repo['full_name']}/git/ref/heads/main", token)
    base = response["object"]["sha"]
    if response["ref"] != "refs/heads/main" or not SHA.fullmatch(base):
        raise SchedulerError("Unexpected consumer target revision.")
    return base


@dataclass(frozen=True)
class Publication:
    runner: Runner
    repo: dict
    checkout: Path
    workspace: Path

    def preview(self, evidence: Path) -> list[str]:
        target = self.workspace / "target.json"
        write_json(target, target_descriptor(self.repo, self.runner.app_id, self.runner.bot_id))
        args = ["--path", str(self.checkout), "--target", str(target), "--report", str(evidence / "prepared.json"),
                "--patch", str(evidence / "candidate.patch")]
        status, preview = command_json([self.runner.upkeep, "github-preview", *args])
        if status != 0 or preview["publication"] != "eligible":
            raise SchedulerError("Verified recurring draft is no longer eligible.")
        return args

    def publish(self, args: list[str], occupied: bool = False) -> str:
        if occupied:
            args = [*args, "--reconcile-only"]
        return self.runner.invoke_publication(self.repo, [self.runner.upkeep, "github-publish", *args])


def recover(publication: Publication, policy: Repository, token: str, proposals: list[dict]) -> str:
    evidence = publication.workspace / "recovery"
    try:
        descriptor = recovery_bundle(policy, evidence)
    except SchedulerError:
        return "recovery_required"
    if proposals:
        observed_base = publication.runner.recovery_revision(publication.repo, token, proposals)
    else:
        observed_base = base_ref(publication.repo, token)
    if descriptor.base != observed_base:
        return "recovery_required"
    checkout(publication.repo, token, publication.checkout, descriptor.base)
    # Defer the write until the read credential has been revoked by the caller.
    return "recover"


def discover(publication: Publication, scope: Scope, workspace: Path):
    try:
        return candidates(publication.runner, publication.repo, scope, publication.checkout, workspace)
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        return None


def prepare_attempt(publication: Publication, policy: Repository, scope: Scope, base: str,
                    candidate: dict, attempt: Path) -> Path | None:
    try:
        approved = scope.seed_policy(policy, base, candidate)
        return prepare_checked_out_cache(publication.runner, publication.repo, approved, attempt, publication.checkout)
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        return None


@dataclass
class Progress:
    attempts: int = 0
    partial: bool = False
    dismissed: bool = False

    def outcome(self) -> str:
        if self.partial:
            return "partial"
        return "closed_review" if self.dismissed else "no_candidate"


def verify_idle(publication: Publication, base: str) -> str | None:
    token = publication.runner.token(publication.repo["id"], {"contents": "read", "pull_requests": "read"})
    try:
        if pending_intents(publication.repo, token):
            return "recovery_required"
        if open_proposals(publication.repo, token):
            return "capacity_deferred"
        if base_ref(publication.repo, token) != base:
            return "revision_changed"
        return None
    finally:
        with stage("recurring_read_revoke"):
            revoke(token)


def publish_attempt(publication: Publication, policy: Repository, scope: Scope, base: str, candidate: dict,
                    attempt: Path, refresh: Refresh | None = None) -> str | None:
    cache = prepare_attempt(publication, policy, scope, base, candidate, attempt)
    if cache is None:
        return None
    with stage("recurring_preview"):
        args = publication.preview(attempt)
    with stage("recurring_idle"):
        blocked = verify_idle(publication, base)
    if blocked is not None:
        return blocked
    # Persist exact evidence before reserving any native publication intent.
    # The private tag can be replaced only when the receipt state is idle.
    with stage("recurring_bundle"):
        publish_bundle(policy, scope, base, candidate, attempt, cache)
    if refresh is not None:
        approval = attempt / "refresh.json"
        write_json(approval, refresh.approval())
        args.extend(["--refresh-review", str(approval)])
    return publication.publish(args)


def publish_scope(publication: Publication, policy: Repository, scope: Scope, base: str,
                  workspace: Path, progress: Progress) -> str | None:
    search = discover(publication, scope, workspace)
    if search is None:
        progress.partial = True
        return None
    progress.partial |= not search.complete
    for candidate in search.candidates:
        if progress.attempts >= MAX_ATTEMPTS:
            return "partial"
        attempt = publication.workspace / f"attempt-{progress.attempts}"
        attempt.mkdir()
        progress.attempts += 1
        outcome = publish_attempt(publication, policy, scope, base, candidate, attempt)
        if outcome is None:
            progress.partial = True
        elif outcome == "closed_review":
            progress.dismissed = True
        else:
            return outcome
    return None


def publish_new(publication: Publication, policy: Repository) -> str:
    base = current_revision(publication.checkout)
    progress = Progress()
    for index, scope in enumerate(policy.projects):
        workspace = publication.workspace / f"scope-{index}"
        workspace.mkdir()
        outcome = publish_scope(publication, policy, scope, base, workspace, progress)
        if outcome is not None:
            return outcome
    return progress.outcome()


def publish_refresh(publication: Publication, policy: Repository, refresh: Refresh) -> str:
    base = current_revision(publication.checkout)
    scope = refresh.project(policy, base)
    attempt = publication.workspace / "refresh-attempt"
    attempt.mkdir()
    return publish_attempt(publication, policy, scope, base, refresh.candidate, attempt, refresh) or "partial"


def checkout_decision(publication: Publication, policy: Repository, token: str) -> tuple[str, bool]:
    with stage("recurring_capacity"):
        proposals = open_proposals(publication.repo, token)
    with stage("recurring_receipt"):
        pending = pending_intents(publication.repo, token)
    if pending > 1:
        return "recovery_required", False
    if pending == 1:
        return recover(publication, policy, token, proposals), bool(proposals)
    if proposals:
        return "capacity_deferred", True
    if not policy.projects:
        return "no_supported_project", False
    with stage("recurring_checkout"):
        checkout(publication.repo, token, publication.checkout)
    return "new", False


def run_consumer(runner: Runner, repo: dict, policy: Repository, refresh: Refresh | None = None) -> str:
    if repo["private"] and not policy.allow_public_registry and policy.projects:
        return "feed_review_required"
    if repo["default_branch"] != "main":
        return "unsupported_target"
    with tempfile.TemporaryDirectory(prefix="upkeep-recurring-") as directory:
        workspace = Path(directory)
        publication = Publication(runner, repo, workspace / "checkout", workspace)
        with stage("recurring_read_token"):
            token = runner.token(repo["id"], {"contents": "read", "pull_requests": "read"})
        try:
            decision, occupied = checkout_decision(publication, policy, token)
        finally:
            with stage("recurring_read_revoke"):
                revoke(token)
        if decision == "recover":
            return publication.publish(publication.preview(workspace / "recovery"), occupied)
        if decision == "new":
            return publish_new(publication, policy) if refresh is None else publish_refresh(publication, policy, refresh)
        return decision


def collect(active: list[dict], approved: dict[int, Repository], runner: Runner, refresh: Refresh | None = None) -> collections.Counter:
    summary = collections.Counter()
    for repo in active:
        policy = approved.get(repo["id"])
        if policy is None:
            summary["not_enrolled"] += 1
            continue
        try:
            outcome = run_consumer(runner, repo, policy) if refresh is None else run_consumer(runner, repo, policy, refresh)
            summary[outcome] += 1
        except PublicationFailure as error:
            summary["failed"] += 1
            summary[f"failure_{error.category}"] += 1
        except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
            summary["failed"] += 1
    return summary


def refresh_selection(active: list[dict], approved: dict[int, Repository], refresh: Refresh | None) -> list[dict]:
    if refresh is None:
        return active
    selected = [repo for repo in active if repo["id"] == refresh.repository_id]
    if len(selected) != 1 or refresh.repository_id not in approved:
        raise SchedulerError("Stale review consumer is not enrolled.")
    return selected


def installed_active(owner: str, app_id: int, key: str, approved: dict[int, Repository]) -> tuple[int, list[dict]]:
    installation = discover_installation(app_id, owner, key)
    all_repos = installation_repositories(installation, app_id, key)
    active = [repo for repo in all_repos if not repo["archived"] and repo["owner"]["login"] == owner]
    if not active or not set(approved).issubset({repo["id"] for repo in active}):
        raise SchedulerError("Recurring policies differ from the installed repositories.")
    return installation, active


def publication_status(summary: collections.Counter, refresh: Refresh | None) -> int:
    return int(summary["failed"] > 0 or summary["recovery_required"] > 0 or (refresh is not None and summary["partial"] > 0))


def run() -> int:
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    raw = os.environ.pop("UPKEEP_RECURRING_DEPENDENCY_POLICIES", "")
    token = os.environ.pop("UPKEEP_GHCR_TOKEN", "")
    raw_refresh = os.environ.pop("UPKEEP_STALE_REFRESH_POLICY", "")
    try:
        refresh = Refresh.parse(raw_refresh) if os.environ.get("UPKEEP_REFRESH_CLOSED_DRAFT") == "true" else None
        if not key or not token:
            raise SchedulerError("Missing recurring publisher identity.")
        owner, binary = os.environ["UPKEEP_OWNER"], os.environ["UPKEEP_BINARY"]
        app_id, bot_id = int(os.environ["UPKEEP_APP_ID"]), int(os.environ["UPKEEP_BOT_ID"])
        approved = policies(raw)
        installation, active = installed_active(owner, app_id, key, approved)
        active = refresh_selection(active, approved, refresh)
        with tempfile.TemporaryDirectory(prefix="upkeep-docker-") as credentials:
            os.environ["DOCKER_CONFIG"] = credentials
            docker("login", "ghcr.io", "--username", owner, "--password-stdin", secret=token)
            summary = collect(active, approved, Runner(app_id, bot_id, installation, key, binary), refresh)
        print(f"Active repositories evaluated: {len(active)}")
        for outcome, count in sorted(summary.items()):
            print(f"recurring publication {outcome}: {count}")
        return publication_status(summary, refresh)
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        print("Upkeep recurring publication could not establish a verified configuration or installation.")
        return 1


if __name__ == "__main__":
    raise SystemExit(run())
