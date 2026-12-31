"""Bounded selection of ordinary and native workspace candidates within approved scope."""
from __future__ import annotations

import json
from datetime import datetime, timezone
from dataclasses import dataclass
from functools import partial
from typing import Callable
from pathlib import Path

from github_cargo import group as cargo_group
from github_dependency_publisher import ConsumerCheckout, PlanOptions, select_plan
from github_pin_publisher import Runner
from github_pnpm import configured_groups, edit_args, group_members, matching_group_members, member_identity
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
    python_groups = scope.ecosystem == "python"
    config = project_config(runner, checkout, workspace, manifest, python_groups)
    result = select_plan(ConsumerCheckout(runner, repo, workspace, checkout), None,
                         PlanOptions(["--config", str(config)], [], minimum_days=MINIMUM_DAYS, python_groups=python_groups))
    if result is None:
        return Search([], False)
    return Search([candidate for candidate in result[1]
                   if candidate["kind"] in {"individual", "python_group"} and candidate["manifest"] == manifest], True)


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


def valid_versions(values: object) -> bool:
    return isinstance(values, list) and all(isinstance(v, str) and VERSION.fullmatch(v) for v in values)


class MetadataCache:
    def __init__(self, lookup: list[str], dependencies: list[dict]):
        self.lookup = [*lookup, "--as-of", datetime.now(timezone.utc).isoformat()]
        self.bases = {}
        for dep in dependencies:
            if VERSION.fullmatch(dep["version"]):
                self.bases.setdefault(dep["name"], set()).add(dep["version"])
        self.values = {}
        self.complete = True

    def full(self, name: str) -> bool:
        return name not in self.values and len(self.values) >= MAX_REGISTRY_PACKAGES

    def select(self, name: str) -> dict[str, list[str]]:
        bases = self.bases.get(name, set())
        if not 1 <= len(bases) <= 32:
            raise SchedulerError("Invalid workspace baseline count.")
        flags = [part for value in sorted(bases) for part in ("--workspace-baseline", value)]
        result = json.loads(native([*self.lookup, *flags, name]))
        if not isinstance(result, dict) or set(result) != bases:
            raise SchedulerError("Missing workspace baseline evidence.")
        for versions in result.values():
            if not valid_versions(versions):
                raise SchedulerError("Invalid workspace selection.")
        return result

    def versions(self, name: str, baseline: str) -> list[str]:
        if name not in self.values:
            try:
                self.values[name] = self.select(name)
            except (SchedulerError, ValueError):
                self.values[name] = {}
                self.complete = False
        return self.values[name].get(baseline, [])


def compatible_pnpm_target(workspace: tuple[str, Path], scope: Scope, dep: dict, versions: list[str],
                           group: tuple[str, tuple[str, ...]] | None = None) -> str | None:
    if group is None and dep["constraint"] == dep["version"]:
        return versions[0] if versions else None
    cli, checkout = workspace
    prefix = relative(scope.workspace, root_allowed=True)
    project = checkout.joinpath(*prefix.parts)
    owner = {**dep, "manifest": relative(dep["manifest"]).relative_to(prefix).as_posix()}
    for target in versions:
        try:
            args = edit_args(owner, target, *group) if group else edit_args(owner, target)
            native([cli, "pnpm-edit", "--path", str(project), *args], 1024 * 1024)
        except SchedulerError:
            continue
        return target
    return None


def workspace_candidate(cli: str, scope: Scope, checkout: Path, dep: dict, versions: list[str]) -> dict | None:
    if not versions:
        return None
    if scope.ecosystem == "pnpm":
        target = compatible_pnpm_target((cli, checkout), scope, dep, versions)
        group = dep["group"]
    else:
        target, group = versions[0], cargo_group(dep)
    if target is None:
        return None
    return {"kind": "individual", "manifest": dep["manifest"], "group": group,
            "package": dep["name"], "target": target}


def grouped_candidate(name: str, members: list[dict], dependencies: list[dict], metadata: MetadataCache,
                      compatible: Callable[[dict, list[str], tuple[str, tuple[str, ...]]], str | None]) -> dict | None:
    selected = group_members(dependencies, members)
    if not matching_group_members(selected, len(members)):
        metadata.complete = False
        return None
    packages = sorted(dep["name"] for dep in selected)
    if len(set(packages)) != len(packages):
        metadata.complete = False
        return None
    first = next(dep for dep in selected if dep["name"] == packages[0])
    versions = common_versions(metadata, packages, first["version"])
    target = compatible(first, versions, (name, tuple(packages))) if versions else None
    if target is None:
        return None
    return {"kind": "pnpm_group", "manifest": first["manifest"], "group": first["group"],
            "package": packages[0], "target": target, "update_group": name, "packages": packages}


def common_versions(metadata: MetadataCache, packages: list[str], baseline: str) -> list[str]:
    versions = []
    for name in packages:
        if metadata.full(name):
            metadata.complete = False
            return []
        versions.append(metadata.versions(name, baseline))
    first, *others = versions
    return [version for version in first if all(version in other for other in others)]


def configured_candidates(groups: dict, dependencies: list[dict], metadata: MetadataCache,
                          compatible: Callable[[dict, list[str], tuple[str, tuple[str, ...]]], str | None]) -> list[dict]:
    candidates = []
    for name, members in sorted(groups.items()):
        candidate = grouped_candidate(name, members, dependencies, metadata, compatible)
        if candidate is not None:
            candidates.append(candidate)
        if len(candidates) >= MAX_CANDIDATES:
            break
    return candidates


def workspace_candidates(runner: Runner, scope: Scope, checkout: Path, workspace: Path) -> Search:
    report = workspace_inventory(runner.upkeep, scope, checkout)
    if sorted(report["manifests"]) != sorted(scope.manifests):
        return Search([], False)
    lookup = npm_lookup_args(runner.upkeep, checkout, workspace) if scope.ecosystem == "pnpm" else [runner.upkeep, "inspect", "crates-io", "--minimum-days", str(MINIMUM_DAYS)]
    metadata = MetadataCache(lookup, report["dependencies"])
    groups = configured_groups(runner.upkeep, checkout, scope.workspace) if scope.ecosystem == "pnpm" else {}
    compatible = partial(compatible_pnpm_target, (runner.upkeep, checkout), scope)
    candidates = configured_candidates(groups, report["dependencies"], metadata, compatible)
    grouped = [member for members in groups.values() for member in members]
    declarations = [dep for dep in workspace_declarations(report, scope.ecosystem) if member_identity(dep) not in grouped]
    return individual_candidates((runner.upkeep, checkout), scope, metadata, candidates, declarations)


def individual_candidates(workspace: tuple[str, Path], scope: Scope, metadata: MetadataCache, candidates: list[dict], declarations: list[dict]) -> Search:
    cli, checkout = workspace
    for dep in declarations:
        if len(candidates) >= MAX_CANDIDATES:
            break
        name = dep["name"]
        if metadata.full(name):
            return Search(candidates, False)
        versions = metadata.versions(name, dep["version"])
        candidate = workspace_candidate(cli, scope, checkout, dep, versions)
        if candidate is not None:
            candidates.append(candidate)
    return Search(candidates, metadata.complete)


def candidates(runner: Runner, repo: dict, scope: Scope, checkout: Path, workspace: Path) -> Search:
    if scope.ecosystem in {"pnpm", "cargo"}:
        return workspace_candidates(runner, scope, checkout, workspace)
    return ordinary_candidates(runner, repo, scope, checkout, workspace)
