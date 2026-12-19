"""Read bounded, verified GitHub publication receipt state for runner coordination."""
from __future__ import annotations

import base64
import hashlib
import json
import re

from github_scheduler import GitHubRequestError, SchedulerError, api

SHA = re.compile(r"[0-9a-f]{40}")
FINGERPRINT = re.compile(r"[0-9a-f]{64}")


class SyncPending(SchedulerError):
    """The native synchronization workflow owns the outstanding intent."""


def read_receipts(repo: dict, token: str) -> dict:
    root = f"/repos/{repo['full_name']}"
    try:
        ref = api(root + "/git/ref/heads/upkeep/state", token)
    except GitHubRequestError as error:
        if error.status == 404:
            return {"version": 1, "entries": {}}
        raise
    head = ref["object"]["sha"]
    if ref["ref"] != "refs/heads/upkeep/state" or ref["object"]["type"] != "commit" or not SHA.fullmatch(head):
        raise SchedulerError("Invalid durable receipt ref.")
    blob = api(root + f"/contents/state.json?ref={head}", token)
    body = base64.b64decode(blob["content"].replace("\n", ""), validate=True)
    if blob["encoding"] != "base64" or len(body) > 1024 * 1024 or len(body) != blob["size"]:
        raise SchedulerError("Invalid durable receipt input.")
    blob_hash = hashlib.sha1(f"blob {len(body)}\0".encode() + body, usedforsecurity=False).hexdigest()
    if blob_hash != blob["sha"]:
        raise SchedulerError("Durable receipt blob identity differs.")
    document = json.loads(body)
    entries(document)
    return document


def entries(document: dict) -> list[dict]:
    if set(document) != {"version", "entries"} or document["version"] != 1 or not isinstance(document["entries"], dict) or len(document["entries"]) > 1024:
        raise SchedulerError("Invalid durable receipt document.")
    for scope, entry in document["entries"].items():
        validate_entry(scope, entry)
    return list(document["entries"].values())


def validate_entry(scope: str, entry: dict) -> None:
    if not FINGERPRINT.fullmatch(scope) or not {"prior", "pending"} <= set(entry) <= {"prior", "pending", "sync"}:
        raise SchedulerError("Invalid durable receipt entry.")
    fingerprint = entry["pending"]
    if fingerprint is not None and (not isinstance(fingerprint, str) or not FINGERPRINT.fullmatch(fingerprint)):
        raise SchedulerError("Invalid pending receipt fingerprint.")
    if entry["prior"] is None and fingerprint is None:
        raise SchedulerError("Empty durable receipt entry.")
    if entry.get("sync") is not None:
        validate_sync(entry)


def validate_sync(entry: dict) -> None:
    intent, prior = entry["sync"], entry["prior"]
    if entry["pending"] is not None or not isinstance(prior, dict) or not isinstance(intent, dict) or set(intent) != {"base", "head"}:
        raise SchedulerError("Invalid durable synchronization intent.")
    if not all(SHA.fullmatch(intent[key]) for key in ("base", "head")) or type(prior.get("id")) is not int or prior["id"] <= 0:
        raise SchedulerError("Invalid durable synchronization identity.")


def synchronization_id(document: dict) -> int | None:
    pending = [entry["prior"]["id"] for entry in entries(document) if entry.get("sync") is not None]
    if len(pending) > 1:
        raise SchedulerError("Ambiguous durable synchronization intents.")
    return pending[0] if pending else None


def count_pending(document: dict) -> int:
    if synchronization_id(document) is not None:
        raise SyncPending("Synchronization requires reconciliation.")
    return sum(entry["pending"] is not None for entry in entries(document))


def pending_intents(repo: dict, token: str) -> int:
    return count_pending(read_receipts(repo, token))
