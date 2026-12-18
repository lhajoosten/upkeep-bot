#!/usr/bin/env python3
"""Reconcile Upkeep's branch namespace and the protected main baseline."""
from __future__ import annotations

import argparse
import copy
import json
import sys
from typing import Any

from branch_protection import PolicyError, gh_api

MAIN = {"exclude": [], "include": ["refs/heads/main"]}
UPKEEP = {"exclude": [], "include": ["refs/heads/upkeep", "refs/heads/upkeep/*", "refs/heads/upkeep/**/*"]}
FIELDS = ("name", "target", "enforcement", "bypass_actors", "conditions", "rules")


def payload(ruleset: dict[str, Any]) -> dict[str, Any]:
    """Retain the complete writable ruleset representation."""
    return {key: copy.deepcopy(ruleset[key]) for key in FIELDS}


def upkeep_rulesets(app_id: int) -> list[dict[str, Any]]:
    base = {"target": "branch", "enforcement": "active", "conditions": {"ref_name": UPKEEP}}
    return [
        {
            **base,
            "name": "Upkeep proposal branch writes",
            "bypass_actors": [{"actor_id": app_id, "actor_type": "Integration", "bypass_mode": "always"}],
            "rules": [{"type": "creation"}, {"type": "update"}],
        },
        {
            **base,
            "name": "Upkeep proposal branch history",
            "bypass_actors": [],
            "rules": [{"type": "non_fast_forward"}],
        },
        {
            **base,
            "name": "Upkeep publication state retention",
            "conditions": {"ref_name": {"exclude": [], "include": ["refs/heads/upkeep/state"]}},
            "bypass_actors": [],
            "rules": [{"type": "deletion"}],
        },
    ]


def normalized(data: dict[str, Any]) -> dict[str, Any]:
    result = payload(data)
    result["rules"].sort(key=lambda rule: rule["type"])
    result["conditions"]["ref_name"]["include"].sort()
    return result


def is_main_squash(item: dict[str, Any]) -> bool:
    if item["target"] != "branch" or item["enforcement"] != "active":
        return False
    if item["bypass_actors"] or item["conditions"]["ref_name"] != MAIN:
        return False
    return any(
        rule["type"] == "pull_request" and rule["parameters"]["allowed_merge_methods"] == ["squash"]
        for rule in item["rules"]
    )


def main_baseline(rulesets: list[dict[str, Any]]) -> list[tuple[int, dict[str, Any]]]:
    main = [item for item in rulesets if is_main_squash(item)]
    if len(main) != 1:
        raise PolicyError("Expected exactly one active, no-bypass squash ruleset for main.")
    updated = payload(main[0])
    types = {rule["type"] for rule in updated["rules"]}
    for kind in ("deletion", "non_fast_forward"):
        if kind not in types:
            updated["rules"].append({"type": kind})
    for rule in updated["rules"]:
        if rule["type"] == "pull_request":
            rule["parameters"]["required_review_thread_resolution"] = True
    if normalized(updated) != normalized(main[0]):
        return [(main[0]["id"], updated)]
    return []


def changes(rulesets: list[dict[str, Any]], app_id: int) -> list[tuple[int | None, dict[str, Any]]]:
    """Extend existing squash policy and manage only the named Upkeep rulesets."""
    planned: list[tuple[int | None, dict[str, Any]]] = list(main_baseline(rulesets))
    for desired in upkeep_rulesets(app_id):
        matches = [item for item in rulesets if item["name"] == desired["name"]]
        if len(matches) > 1:
            raise PolicyError(f"Ambiguous ruleset {desired['name']!r}.")
        if not matches:
            planned.append((None, desired))
        elif normalized(matches[0]) != normalized(desired):
            # A different existing ruleset may have intentional restrictions.
            raise PolicyError(f"Existing {desired['name']!r} differs from policy; review it first.")
    return planned


def pages(endpoint: str) -> list[dict[str, Any]]:
    result = []
    for page in range(1, 101):
        batch = gh_api(f"{endpoint}{'&' if '?' in endpoint else '?'}per_page=100&page={page}")
        if not isinstance(batch, list):
            raise PolicyError(f"Could not list {endpoint}.")
        result.extend(batch)
        if len(batch) < 100:
            return result
    raise PolicyError(f"Pagination limit exceeded for {endpoint}.")


def read_rulesets(repository: str) -> list[dict[str, Any]]:
    base = f"repos/{repository}/rulesets"
    return [gh_api(f"{base}/{item['id']}") for item in pages(base) if item["source_type"] == "Repository"]


def plan_repositories(owner: str, app_id: int) -> dict:
    repositories = [
        repo for repo in pages("user/repos?affiliation=owner")
        if repo["owner"]["login"] == owner and not repo["archived"]
    ]
    if not repositories:
        raise PolicyError("No active repositories found.")
    plans = {}
    for repo in sorted(repositories, key=lambda item: item["full_name"]):
        if repo["default_branch"] != "main" or not repo["permissions"]["admin"]:
            raise PolicyError(f"Unexpected default branch or insufficient rights: {repo['full_name']}")
        name = repo["full_name"]
        live = read_rulesets(name)
        plans[name] = (live, changes(live, app_id))
    return plans


def apply_repository(name: str, original: list, plan: list, app_id: int) -> None:
    if read_rulesets(name) != original:
        raise PolicyError(f"Rulesets changed since preflight: {name}")
    for identifier, desired in plan:
        endpoint = f"repos/{name}/rulesets"
        if identifier is None:
            result = gh_api(endpoint, method="POST", data=desired)
        else:
            result = gh_api(f"{endpoint}/{identifier}", method="PUT", data=desired)
        if not result:
            raise PolicyError(f"Could not apply {desired['name']} for {name}.")
        confirmed = gh_api(f"{endpoint}/{result['id']}")
        if not confirmed or normalized(confirmed) != normalized(desired):
            raise PolicyError(f"Readback differs for {name}: {desired['name']}")
    if changes(read_rulesets(name), app_id):
        raise PolicyError(f"Policy did not converge for {name}.")
    print(f"Verified {name}", file=sys.stderr)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--owner", required=True, help="Authenticated personal account")
    parser.add_argument("--app-id", required=True, type=int, help="Reviewed numeric ID of the installed Upkeep App")
    parser.add_argument("--apply", action="store_true", help="Apply the previewed policy")
    args = parser.parse_args()
    try:
        if gh_api("user")["login"] != args.owner:
            raise PolicyError("Authenticated user must be the repository owner.")
        if args.app_id <= 0:
            raise PolicyError("GitHub App ID must be positive.")
        plans = plan_repositories(args.owner, args.app_id)
        print(json.dumps({name: plan for name, (_, plan) in plans.items()}, indent=2))
        if args.apply:
            for name, (original, plan) in plans.items():
                apply_repository(name, original, plan, args.app_id)
        return 0
    except (PolicyError, KeyError, TypeError) as error:
        print(f"Ruleset policy failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
