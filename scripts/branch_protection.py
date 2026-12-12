#!/usr/bin/env python3
"""Preview or reconcile GitHub default-branch protections with the gh CLI."""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

DEFAULT_CONFIG = Path(__file__).with_name("branch_protection.json")
REPOSITORY = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")


class PolicyError(Exception):
    """An actionable policy or GitHub CLI error."""


def gh_api(endpoint: str, *, method: str = "GET", data: dict[str, Any] | None = None) -> Any:
    command = ["gh", "api", endpoint]
    if method != "GET":
        command.extend(["--method", method])
    if data is not None:
        command.extend(["--input", "-"])
    try:
        result = subprocess.run(
            command,
            input=json.dumps(data) if data is not None else None,
            capture_output=True,
            check=False,
            text=True,
        )
    except OSError as error:
        raise PolicyError(f"Could not run gh: {error}") from error
    if result.returncode:
        detail = (result.stderr or result.stdout).strip()
        missing = ("Branch not protected (HTTP 404)", "Not Found (HTTP 404)", "Could not resolve")
        if any(message in detail for message in missing):
            return None
        raise PolicyError(f"GitHub request failed for {endpoint}: {detail}")
    if not result.stdout.strip():
        return None
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise PolicyError(f"GitHub returned invalid JSON for {endpoint}.") from error


def resolve_repository(repository: str, aliases: list[str]) -> tuple[str, int, dict[str, Any]]:
    """Resolve a canonical name or an explicit alias to one repository identity."""
    candidates = [repository, *aliases]
    found: list[tuple[str, int, dict[str, Any]]] = []
    for name in candidates:
        if not REPOSITORY.fullmatch(name):
            raise PolicyError(f"Invalid repository name: {name}")
        info = gh_api(f"repos/{name}")
        if info is not None:
            found.append((info["full_name"], info["id"], info))
    identities = {repo_id for _, repo_id, _ in found}
    if len(identities) > 1:
        raise PolicyError(f"Canonical name and aliases resolve to different repositories: {repository}")
    if not found:
        raise PolicyError(f"Repository not found through configured name or aliases: {repository}")
    return found[0]


def validate_checks(checks: list[dict[str, Any]]) -> list[dict[str, Any]]:
    normalized = []
    for check in checks:
        context = check.get("context")
        app_id = check.get("app_id")
        if not isinstance(context, str) or not context.strip():
            raise PolicyError("Each required check needs a non-empty context name.")
        if app_id is not None and (not isinstance(app_id, int) or isinstance(app_id, bool)):
            raise PolicyError(f"The app_id for check {context!r} must be an integer or null.")
        normalized.append({"context": context, "app_id": app_id})
    if len({item["context"] for item in normalized}) != len(normalized):
        raise PolicyError("Required check context names must be unique.")
    return normalized


def is_link(key: str) -> bool:
    return key in {"url", "links"} or key.endswith("_url")


def restriction_identity(member: Any, identity_key: str, label: str) -> str:
    identity = member.get(identity_key) if isinstance(member, dict) else member
    if not isinstance(identity, str) or not identity.strip() or identity != identity.strip():
        raise PolicyError(f"Invalid identity in {label}; expected {identity_key}.")
    return identity


def normalize_restrictions(value: Any, label: str) -> dict[str, list[str]] | None:
    """Convert GitHub GET identity objects to the string lists accepted by PUT."""
    if value is None:
        return None
    if not isinstance(value, dict):
        raise PolicyError(f"Invalid {label}: expected an object or null.")
    identity_keys = {"users": "login", "teams": "slug", "apps": "slug"}
    result: dict[str, list[str]] = {}
    for key, members in value.items():
        if is_link(key):
            continue
        identity_key = identity_keys.get(key)
        if identity_key is None:
            raise PolicyError(f"Unsupported field {key!r} in {label}; refusing to drop it.")
        if not isinstance(members, list):
            raise PolicyError(f"Invalid {label}.{key}: expected an array.")
        result[key] = [
            restriction_identity(member, identity_key, f"{label}.{key}") for member in members
        ]
    return result


def normalize_review_restrictions(reviews: dict[str, Any]) -> dict[str, Any]:
    """Strip GET links and normalize nested dismissal/bypass identity arrays."""
    normalized = {
        key: value
        for key, value in reviews.items()
        if not is_link(key)
    }
    for key in ("dismissal_restrictions", "bypass_pull_request_allowances"):
        if key in normalized:
            normalized[key] = normalize_restrictions(normalized[key], f"required_pull_request_reviews.{key}")
    return normalized


def required_status_checks(
    live_status: dict[str, Any] | None, configured_checks: list[dict[str, Any]]
) -> dict[str, Any] | None:
    """Validate the configuration, but preserve existing names and app IDs."""
    checks = validate_checks(configured_checks)
    if live_status is not None:
        live_checks = live_status.get("checks")
        if live_checks is None:
            live_checks = [
                {"context": context, "app_id": None} for context in live_status.get("contexts", [])
            ]
        checks = validate_checks(live_checks)
    return {"strict": True, "checks": checks} if checks else None


def build_protection_payload(
    live: dict[str, Any] | None, configured_checks: list[dict[str, Any]]
) -> dict[str, Any]:
    """Build a full branch-protection PUT body while retaining live restrictions."""
    current = live or {}
    status_checks = required_status_checks(current.get("required_status_checks"), configured_checks)
    reviews = normalize_review_restrictions(current.get("required_pull_request_reviews") or {})
    for key in ("dismissal_restrictions", "bypass_pull_request_allowances"):
        if key in reviews and reviews[key] is None:
            del reviews[key]
    # Keep stricter review gates when they already exist.
    reviews["required_approving_review_count"] = max(
        int(reviews.get("required_approving_review_count", 0)), 0
    )
    reviews["require_code_owner_reviews"] = bool(reviews.get("require_code_owner_reviews", False))
    reviews["dismiss_stale_reviews"] = bool(reviews.get("dismiss_stale_reviews", False))
    reviews["require_last_push_approval"] = bool(reviews.get("require_last_push_approval", False))

    restrictions = normalize_restrictions(current.get("restrictions"), "restrictions")

    return {
        "required_status_checks": status_checks,
        "enforce_admins": True,
        "required_pull_request_reviews": reviews,
        "required_conversation_resolution": True,
        "allow_force_pushes": False,
        "allow_deletions": False,
        "block_creations": bool((current.get("block_creations") or {}).get("enabled", False)),
        "required_linear_history": bool((current.get("required_linear_history") or {}).get("enabled", False)),
        "lock_branch": bool((current.get("lock_branch") or {}).get("enabled", False)),
        "allow_fork_syncing": bool((current.get("allow_fork_syncing") or {}).get("enabled", False)),
        "restrictions": restrictions,
    }


def load_policy(path: Path) -> dict[str, Any]:
    try:
        policy = json.loads(path.read_text())
    except (OSError, json.JSONDecodeError) as error:
        raise PolicyError(f"Could not read policy {path}: {error}") from error
    if not isinstance(policy.get("repositories"), list):
        raise PolicyError("Policy must contain a repositories array.")
    return policy


def parse_check(value: str) -> dict[str, Any]:
    context, separator, raw_app_id = value.rpartition("=")
    if not separator or not context.strip():
        raise PolicyError(f"Invalid --check {value!r}; expected CONTEXT=APP_ID or CONTEXT=null.")
    try:
        app_id = None if raw_app_id == "null" else int(raw_app_id)
    except ValueError as error:
        raise PolicyError(f"Invalid app ID in --check {value!r}.") from error
    return {"context": context, "app_id": app_id}


def explicit_repository(args: argparse.Namespace, policy: dict[str, Any]) -> list[dict[str, Any]]:
    if not args.repo:
        return policy["repositories"]
    if not REPOSITORY.fullmatch(args.repo):
        raise PolicyError("--repo must use owner/name form.")
    if args.no_checks and args.check:
        raise PolicyError("Use --no-checks or --check, not both.")
    if not args.no_checks and not args.check:
        raise PolicyError("An explicit --repo requires one or more --check CONTEXT=APP_ID entries or --no-checks.")
    checks = [parse_check(value) for value in args.check]
    return [{"repository": args.repo, "checks": checks, "aliases": []}]


def without_links(value: Any) -> Any:
    if isinstance(value, dict):
        return {key: without_links(item) for key, item in value.items() if not is_link(key)}
    if isinstance(value, list):
        return [without_links(item) for item in value]
    return value


def readback_value(key: str, value: Any, expected: Any) -> Any:
    """Convert GitHub's response to the corresponding field in the PUT payload."""
    wrapped_booleans = {
        "enforce_admins",
        "required_conversation_resolution",
        "allow_force_pushes",
        "allow_deletions",
        "block_creations",
        "required_linear_history",
        "lock_branch",
        "allow_fork_syncing",
    }

    if key == "restrictions":
        return normalize_restrictions(value, "readback restrictions")
    if not isinstance(value, dict):
        return value
    if key in wrapped_booleans:
        return value.get("enabled")
    if key == "required_status_checks":
        return {name: value.get(name) for name in expected}
    if key == "required_pull_request_reviews":
        return normalize_review_restrictions(value)
    return value


def verify_readback(expected: dict[str, Any], actual: dict[str, Any]) -> None:
    """Check fields that the script intends to own after a GitHub PUT."""
    for key, expected_value in expected.items():
        actual_value = readback_value(key, actual.get(key), expected_value)
        if without_links(actual_value) != without_links(expected_value):
            raise PolicyError(f"Post-write verification mismatch for {key}.")


def verify_repository_settings(expected: dict[str, Any], actual: dict[str, Any] | None) -> None:
    """Check the repository-level settings this tool owns after a PATCH."""
    if actual is None:
        raise PolicyError("Repository disappeared after updating repository settings.")
    for key, value in expected.items():
        if actual.get(key) != value:
            raise PolicyError(f"Post-write verification mismatch for repository setting {key}.")


def verify_immutable_releases(actual: dict[str, Any] | None) -> None:
    """Ensure future GitHub releases are protected after an explicit enable."""
    if actual is None or actual.get("enabled") is not True:
        raise PolicyError("Post-write verification mismatch for immutable releases.")


def parser() -> argparse.ArgumentParser:
    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("--config", type=Path, default=DEFAULT_CONFIG)
    result.add_argument("--repo", help="Add or preview one repository in owner/name form.")
    result.add_argument(
        "--check",
        action="append",
        default=[],
        metavar="CONTEXT=APP_ID",
        help="Required check for --repo; use APP_ID=null if no GitHub App identity is available.",
    )
    result.add_argument("--no-checks", action="store_true", help="Explicitly configure --repo with no status checks.")
    result.add_argument("--apply", action="store_true", help="Write the previewed protections to GitHub.")
    return result


@dataclass(frozen=True)
class ProtectionPlan:
    """Preflight results for one repository. No writes occur until all plans exist."""

    requested: str
    endpoint: str
    repo_endpoint: str
    immutable_endpoint: str
    payload: dict[str, Any]
    immutable: bool


def apply_protection(
    plan: ProtectionPlan, repository_settings: dict[str, Any], immutable_enabled: bool
) -> None:
    gh_api(plan.endpoint, method="PUT", data=plan.payload)
    updated = gh_api(plan.endpoint)
    if updated is None:
        raise PolicyError(f"Protection disappeared after update: {plan.endpoint}")
    verify_readback(plan.payload, updated)
    gh_api(plan.repo_endpoint, method="PATCH", data=repository_settings)
    verify_repository_settings(repository_settings, gh_api(plan.repo_endpoint))
    if immutable_enabled:
        if not plan.immutable:
            gh_api(plan.immutable_endpoint, method="PUT")
        verify_immutable_releases(gh_api(plan.immutable_endpoint))
    print(f"Verified protection and repository setting for {plan.requested}.")


def main(argv: list[str] | None = None) -> int:
    args = parser().parse_args(argv)
    try:
        policy = load_policy(args.config)
        immutability = policy.get("release_immutability", {})
        repositories = explicit_repository(args, policy)
        branch = policy.get("branch", "main")
        repository_settings = policy.get("repository_settings", {"delete_branch_on_merge": True})
        immutable_enabled = immutability.get("enabled", False)
        planned: list[ProtectionPlan] = []
        for entry in repositories:
            canonical, repo_id, repo_info = resolve_repository(entry["repository"], entry.get("aliases", []))
            endpoint = f"repos/{canonical}/branches/{branch}/protection"
            live = gh_api(endpoint)
            payload = build_protection_payload(live, entry.get("checks", []))
            repo_endpoint = f"repos/{canonical}"
            immutable_endpoint = f"repos/{canonical}/immutable-releases"
            current_immutability = gh_api(immutable_endpoint)
            print(f"=== {entry['repository']} -> {canonical} (id {repo_id}, {branch}) ===")
            print(json.dumps(payload, indent=2, sort_keys=True))
            print(
                "Repository setting: "
                "delete_branch_on_merge "
                f"{repo_info.get('delete_branch_on_merge', False)} -> "
                f"{repository_settings.get('delete_branch_on_merge', True)}"
            )
            current_immutable = bool((current_immutability or {}).get("enabled", False))
            enforced = bool((current_immutability or {}).get("enforced_by_owner", False))
            print(
                "Release immutability: "
                f"enabled={current_immutable}, enforced_by_owner={enforced}, "
                f"target={immutable_enabled}"
            )
            planned.append(
                ProtectionPlan(
                    entry["repository"], endpoint, repo_endpoint, immutable_endpoint, payload, current_immutable
                )
            )
        if not args.apply:
            print("Dry run only; no GitHub settings changed. Add --apply to write these protections.")
            return 0
        for plan in planned:
            apply_protection(plan, repository_settings, immutable_enabled)
    except PolicyError as error:
        print(f"branch-protection: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
