#!/usr/bin/env python3
"""Synchronize verified App-owned proposal branches using the protected receipt ledger."""
from __future__ import annotations

import collections
import os
import subprocess
import tempfile
from pathlib import Path

from github_pin_publisher import PublicationFailure, Runner, command_json, open_proposals, stage, target_descriptor, write_json
from github_receipts import read_receipts, synchronization_id
from github_scheduler import REPOSITORY, SchedulerError, discover_installation, installation_repositories, revoke

OUTCOMES = {"synchronized", "reconciled", "current"}
DEFERRALS = {"untracked", "publication_pending", "sync_pending", "no_pending", "report_only", "group_excluded",
             "ecosystem_excluded", "scope_unverified", "closed_review", "review_changed", "conflicting_base", "base_advanced"}


def proposals(runner: Runner, repo: dict) -> list[int]:
    with stage("sync_read_token"):
        token = runner.token(repo["id"], {"contents": "read", "pull_requests": "read"})
    try:
        with stage("sync_discovery"):
            pending = synchronization_id(read_receipts(repo, token))
            active = [pr["number"] for pr in open_proposals(repo, token) if pr["user"]["id"] == runner.bot_id]
        # Recover an outstanding intent even if its PR is now closed. Deduplicate
        # the pending review when it is also on the open-proposal list.
        return list(dict.fromkeys(([pending] if pending is not None else []) + active))
    finally:
        revoke(token)


def synchronize(runner: Runner, repo: dict, reviews: list[int], target: Path) -> list[str]:
    with stage("sync_token"):
        token = runner.token(repo["id"], {"contents": "write", "pull_requests": "read", "workflows": "write"})
    try:
        env = runner.authorized_environment(repo, token)
        outcomes = []
        for number in reviews:
            with stage("sync_native"):
                status, result = command_json([runner.upkeep, "github-sync", "--target", str(target),
                                               "--pull-request", str(number)], env)
                outcomes.append(outcome(status, result))
        return outcomes
    finally:
        revoke(token)


def outcome(status: int, result: dict) -> str:
    if status != 0:
        raise SchedulerError("Synchronization did not complete successfully.")
    observed = result["outcome"]
    if observed in OUTCOMES:
        return observed
    if observed == "deferred" and result.get("reason") in DEFERRALS:
        return result["reason"]
    raise SchedulerError("Unexpected synchronization outcome.")


def run_consumer(runner: Runner, repo: dict) -> list[str]:
    if not REPOSITORY.fullmatch(repo["full_name"]) or repo["default_branch"] != "main":
        return ["unsupported_target"]
    reviews = proposals(runner, repo)
    if not reviews:
        return ["no_proposal"]
    with tempfile.TemporaryDirectory(prefix="upkeep-sync-") as directory:
        target = Path(directory) / "target.json"
        write_json(target, target_descriptor(repo, runner.app_id, runner.bot_id))
        return synchronize(runner, repo, reviews, target)


def collect(active: list[dict], runner: Runner) -> collections.Counter:
    summary = collections.Counter()
    for repo in active:
        try:
            summary.update(run_consumer(runner, repo))
        except PublicationFailure as error:
            summary["failed"] += 1
            summary[f"failure_{error.category}"] += 1
        except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
            summary["failed"] += 1
    return summary


def run() -> int:
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    try:
        app_id = int(os.environ["UPKEEP_APP_ID"])
        bot_id = int(os.environ["UPKEEP_BOT_ID"])
        owner, binary = os.environ["UPKEEP_OWNER"], os.environ["UPKEEP_BINARY"]
        if not key or app_id <= 0 or bot_id <= 0:
            raise SchedulerError("Missing synchronization identity.")
        installation = discover_installation(app_id, owner, key)
        repos = installation_repositories(installation, app_id, key)
        active = [repo for repo in repos if not repo["archived"] and repo["owner"]["login"] == owner]
        if not active:
            raise SchedulerError("No active installed repositories.")
        summary = collect(active, Runner(app_id, bot_id, installation, key, binary))
        print(f"Active repositories evaluated: {len(active)}")
        for key_name, count in sorted(summary.items()):
            print(f"branch synchronization {key_name}: {count}")
        return int(summary["failed"] > 0)
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        print("Upkeep branch synchronization could not establish a verified configuration or installation.")
        return 1


if __name__ == "__main__":
    raise SystemExit(run())
