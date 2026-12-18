"""Bounded selection of ordinary and native workspace candidates within approved scope."""
from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

from github_cargo import group as cargo_group
from github_dependency_publisher import select_plan
from github_pin_publisher import Runner
from github_pnpm import matching_react_pins, react_partner
from github_recurring_policy import MINIMUM_DAYS, Scope
from github_scheduler import SchedulerError
from github_uv_cache import manifest_path, project_config, project_directory, validate_inputs
from github_workspace_inputs import VERSION, native, relative

MAX_CANDIDATES = 10
MAX_REGISTRY_PACKAGES = 64


@dataclass(frozen=True)
class Search:
    candidates: list[dict]
    complete: bool


def ordinary_candidates(runner: Runner, repo: dict, scope: Scope, checkout: Path, workspace: Path) -> Search:
    manifest = scope.manifests[0]
    path = manifest_path(manifest)
    project = project_directory(checkout, path)
    validate_inputs(project, path.name)
    config = project_config(runner, checkout, workspace, manifest)
    result = select_plan(runner, repo, None, workspace, checkout, ["--config", str(config)], [], minimum_days=MINIMUM_DAYS)
    if result is None:
        return Search([], False)
    return Search([candidate for candidate in result[1]
                   if candidate["kind"] == "individual" and candidate["manifest"] == manifest], True)


def workspace_inventory(cli: str, scope: Scope, checkout: Path) -> dict:
    if scope.ecosystem == "pnpm":
        root = checkout.joinpath(*relative(scope.workspace, root_allowed=True).parts)
        if root.resolve(strict=True) != root:
            raise SchedulerError("Recurring pnpm workspace must not follow symlinks.")
        report = json.loads(native([cli, "pnpm-inventory", "--path", str(root), "--preparation"]))
        prefix = relative(scope.workspace, root_allowed=True)
        report["manifests"] = [(prefix / relative(manifest)).as_posix() for manifest in report["manifests"]]
        for dep in report["dependencies"]:
            dep["manifest"] = (prefix / relative(dep["manifest"])).as_posix()
        return report
    return json.loads(native([cli, "cargo-inventory", "--path", str(checkout), "--workspace", scope.workspace or ".", "--preparation"]))


def compatible_versions(rows: list[dict], baseline: str) -> list[str]:
    if not VERSION.fullmatch(baseline):
        return []
    old = tuple(map(int, baseline.split(".")))
    versions = []
    for row in rows:
        version = row["version"]
        if row["age"] != "eligible" or row["availability"] != "available" or row["feed"] != "public" or not VERSION.fullmatch(version):
            continue
        target = tuple(map(int, version.split(".")))
        if target > old and target[0] == old[0] and (old[0] != 0 or target[1] == old[1]):
            versions.append((target, version))
    return [version for _, version in sorted(versions, reverse=True)]


def eligible_declaration(dep: dict, ecosystem: str) -> bool:
    if not VERSION.fullmatch(dep["version"]):
        return False
    return ecosystem != "pnpm" or (dep["workspace"] is None and (dep["constraint"] == dep["version"] or dep["catalog"] is None))


def workspace_declarations(report: dict, ecosystem: str) -> list[dict]:
    result = []
    seen_catalogs = set()
    for dep in report["dependencies"]:
        if not eligible_declaration(dep, ecosystem):
            continue
        if ecosystem == "pnpm" and dep.get("catalog") is not None:
            identity = (dep["catalog"], dep["name"])
            if identity in seen_catalogs:
                continue
            seen_catalogs.add(identity)
        result.append(dep)
    return result


def npm_lookup_args(cli: str, checkout: Path, workspace: Path) -> list[str]:
    # Use the same explicit public feed routing as the exact pnpm pilot.
    config, feed = workspace / "recurring-config.json", workspace / "recurring-feed.json"
    config.write_text('{"version":1,"managers":["npm"]}')
    feed.write_text('{"feeds":{}}')
    return [cli, "--config", str(config), "inspect", "npm", "--path", str(checkout), "--feed-policy", str(feed),
            "--minimum-days", str(MINIMUM_DAYS)]


class MetadataCache:
    def __init__(self, lookup: list[str]):
        self.lookup = lookup
        self.values = {}
        self.complete = True

    def full(self, name: str) -> bool:
        return name not in self.values and len(self.values) >= MAX_REGISTRY_PACKAGES

    def versions(self, name: str, baseline: str) -> list[str]:
        if name not in self.values:
            try:
                self.values[name] = json.loads(native([*self.lookup, name]))
            except SchedulerError:
                self.values[name] = []
                self.complete = False
        return compatible_versions(self.values[name], baseline)


def compatible_pnpm_target(cli: str, checkout: Path, scope: Scope, dep: dict, versions: list[str]) -> str | None:
    if dep["constraint"] == dep["version"]:
        return versions[0] if versions else None
    workspace = relative(scope.workspace, root_allowed=True)
    project = checkout.joinpath(*workspace.parts)
    manifest = relative(dep["manifest"]).relative_to(workspace).as_posix()
    for target in versions:
        try:
            native([cli, "pnpm-edit", "--path", str(project), "--manifest", manifest, "--group", dep["group"],
                    "--package", dep["name"], "--from", dep["version"], "--to", target, "--lockfile-only"], 1024 * 1024)
        except SchedulerError:
            continue
        return target
    return None


def workspace_candidate(cli: str, scope: Scope, checkout: Path, dep: dict, versions: list[str]) -> dict | None:
    if not versions:
        return None
    if scope.ecosystem == "pnpm":
        target = compatible_pnpm_target(cli, checkout, scope, dep, versions)
        group = dep["group"]
    else:
        target, group = versions[0], cargo_group(dep)
    if target is None:
        return None
    return {"kind": "individual", "manifest": dep["manifest"], "group": group,
            "package": dep["name"], "target": target}


def recurring_workspace_candidate(runner: Runner, scope: Scope, checkout: Path, dep: dict, metadata: MetadataCache, dependencies: list[dict]) -> dict | None:
    if scope.ecosystem == "pnpm":
        partners = react_partner(dependencies, dep)
        if partners:
            return react_group_candidate(dep, partners, metadata)
    versions = metadata.versions(dep["name"], dep["version"])
    return workspace_candidate(runner.upkeep, scope, checkout, dep, versions)


def react_group_candidate(dep: dict, partners: list[dict], metadata: MetadataCache) -> dict | None:
    if not matching_react_pins(dep, partners) or metadata.full("react-dom"):
        return None
    versions = metadata.versions("react", dep["version"])
    if metadata.full("react-dom"):
        return None
    other = set(metadata.versions("react-dom", dep["version"]))
    target = next((version for version in versions if version in other), None)
    if target is None:
        return None
    return {"kind": "pnpm_group", "manifest": dep["manifest"], "group": dep["group"],
            "package": "react", "target": target}


def workspace_candidates(runner: Runner, scope: Scope, checkout: Path, workspace: Path) -> Search:
    report = workspace_inventory(runner.upkeep, scope, checkout)
    if sorted(report["manifests"]) != sorted(scope.manifests):
        return Search([], False)
    lookup = npm_lookup_args(runner.upkeep, checkout, workspace) if scope.ecosystem == "pnpm" else [runner.upkeep, "inspect", "crates-io", "--minimum-days", str(MINIMUM_DAYS)]
    metadata = MetadataCache(lookup)
    candidates = []
    for dep in workspace_declarations(report, scope.ecosystem):
        name = dep["name"]
        if metadata.full(name):
            return Search(candidates, False)
        candidate = recurring_workspace_candidate(runner, scope, checkout, dep, metadata, report["dependencies"])
        if candidate is None:
            continue
        candidates.append(candidate)
        if len(candidates) >= MAX_CANDIDATES:
            break
    return Search(candidates, metadata.complete)


def candidates(runner: Runner, repo: dict, scope: Scope, checkout: Path, workspace: Path) -> Search:
    if scope.ecosystem in {"pnpm", "cargo"}:
        return workspace_candidates(runner, scope, checkout, workspace)
    return ordinary_candidates(runner, repo, scope, checkout, workspace)
