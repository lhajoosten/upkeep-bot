"""Exact approved Cargo workspace preparation for the GitHub scheduler."""
from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

from github_scheduler import SchedulerError
from github_workspace_inputs import VERSION, WorkspaceSelection, native, relative


def validate_policy(root: str, candidate: dict | None) -> None:
    relative(root, root_allowed=True)
    if not candidate or candidate.get("kind") != "individual":
        raise SchedulerError("Cargo publication requires one approved individual candidate.")
    if relative(candidate["manifest"]).name != "Cargo.toml" or not VERSION.fullmatch(candidate["target"]):
        raise SchedulerError("Cargo publication requires an exact stable target and manifest owner.")


def group(dependency: dict) -> str:
    return "/".join([*dependency["group"], dependency["alias"]])


def select_dependency(dependencies: list[dict], candidate: dict) -> dict | None:
    selected = [dep for dep in dependencies if dep["manifest"] == candidate["manifest"]
                and group(dep) == candidate["group"] and dep["name"] == candidate["package"]]
    if len(selected) != 1 or not VERSION.fullmatch(selected[0]["version"]):
        return None
    old = tuple(map(int, selected[0]["version"].split(".")))
    new = tuple(map(int, candidate["target"].split(".")))
    return selected[0] if old[0] == new[0] and old < new else None


@dataclass(frozen=True)
class CargoProject:
    cli: str
    checkout: Path
    root: str
    inventory: Path
    dependency: dict
    target: str
    toolchain: str | None

    @classmethod
    def select(cls, cli: str, selection: WorkspaceSelection) -> CargoProject | None:
        checkout, root, workspace = selection.checkout, selection.root, selection.workspace
        candidate, approved_manifests = selection.candidate, selection.approved_manifests
        validate_policy(root, candidate)
        project = checkout.joinpath(*relative(root, root_allowed=True).parts)
        if project.resolve(strict=True) != project:
            raise SchedulerError("Cargo workspace must not follow symlinks.")
        inventory = workspace / "cargo-inventory.json"
        inventory.write_bytes(native([cli, "cargo-inventory", "--path", str(checkout), "--workspace", root or ".", "--preparation"]))
        report = json.loads(inventory.read_bytes())
        if approved_manifests is not None and sorted(report["manifests"]) != sorted(approved_manifests):
            return None
        selected = select_dependency(report["dependencies"], candidate)
        if selected is None:
            return None
        project = cls(cli, checkout, root, inventory, selected, candidate["target"], report["toolchain"])
        return project if project.eligible() else None

    def eligible(self) -> bool:
        releases = json.loads(native([self.cli, "inspect", "crates-io", self.dependency["name"], "--minimum-days", "7"]))
        return any(row["version"] == self.target and row["age"] == "eligible"
                   and row["availability"] == "available" and row["feed"] == "public" for row in releases)

    def selection_args(self, base: str) -> list[str]:
        dep = self.dependency
        return ["--path", str(self.checkout), "--workspace", self.root or ".", "--inventory", str(self.inventory),
                "--base", base, "--manifest", dep["manifest"], "--group", group(dep), "--package", dep["name"],
                "--from", dep["version"], "--to", self.target]

    def stage(self, base: str, destination: Path) -> None:
        native([self.cli, "cargo-stage", *self.selection_args(base), "--output", str(destination)])

    def prepare_args(self, resolver: str, cache: Path, base: str, patch: Path) -> list[str]:
        return [self.cli, "cargo-prepare", *self.selection_args(base), "--resolver-image", resolver,
                "--resolver-cache", str(cache), "--output", str(patch)]
