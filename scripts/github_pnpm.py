"""Approved pnpm inputs and exact candidates for the GitHub scheduler."""
from __future__ import annotations

import hashlib
import json
import stat
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

from github_scheduler import SchedulerError
from github_workspace_inputs import VERSION, native, relative

TOOLCHAINS = {"11.25.0", "12.14.0", "12.29.0"}


def read_input(path: Path) -> bytes:
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > 1024 * 1024:
        raise SchedulerError("Expected bounded regular pnpm input.")
    with path.open("rb") as stream:
        data = stream.read(1024 * 1024 + 1)
    if len(data) > 1024 * 1024:
        raise SchedulerError("Pnpm input exceeds file limit.")
    return data


def validate_policy(root: str, candidate: dict | None) -> None:
    workspace = relative(root, root_allowed=True)
    if not candidate or candidate.get("kind") not in {"individual", "pnpm_group"}:
        raise SchedulerError("Pnpm publication requires an approved candidate.")
    if candidate["kind"] == "pnpm_group" and (set(candidate) != {"kind", "manifest", "group", "package", "target"} or candidate["package"] != "react"):
        raise SchedulerError("Invalid pnpm React group selection.")
    manifest = relative(candidate["manifest"])
    if manifest.name != "package.json" or not manifest.is_relative_to(workspace):
        raise SchedulerError("Candidate is outside the approved pnpm workspace.")
    if not VERSION.fullmatch(candidate["target"]):
        raise SchedulerError("Pnpm publication requires an exact stable target.")


@dataclass(frozen=True)
class Project:
    cli: str
    checkout: Path
    root: str
    path: Path
    inventory: Path
    inputs: dict
    dependency: dict
    target: str
    version: str
    react_group: bool = False

    @classmethod
    def select(cls, cli: str, checkout: Path, root: str, workspace: Path, candidate: dict,
               approved_manifests: list[str] | None) -> Project | None:
        validate_policy(root, candidate)
        project = checkout.joinpath(*relative(root, root_allowed=True).parts)
        if project.resolve(strict=True) != project:
            raise SchedulerError("Pnpm project must not follow symlinks.")
        inventory = workspace / "pnpm-inventory.json"
        inventory.write_bytes(native([cli, "pnpm-inventory", "--path", str(project), "--preparation"]))
        report = json.loads(inventory.read_bytes())
        manifests = sorted((relative(root, root_allowed=True) / relative(manifest)).as_posix() for manifest in report["manifests"])
        if approved_manifests is not None and manifests != sorted(approved_manifests):
            return None
        name = relative(candidate["manifest"]).relative_to(relative(root, root_allowed=True)).as_posix()
        selected = select_dependency(report["dependencies"], name, candidate)
        if selected is None:
            return None
        pin = json.loads(read_input(project / "package.json"))["packageManager"]
        version = pin.removeprefix("pnpm@")
        if version not in TOOLCHAINS or pin != f"pnpm@{version}":
            raise SchedulerError("Unsupported pnpm package-manager pin.")
        grouped = candidate["kind"] == "pnpm_group"
        if not valid_react_selection(report["dependencies"], selected, grouped):
            return None
        result = cls(cli, checkout, root, project, inventory, report["input_sha256"], selected, candidate["target"], version, grouped)
        result.validate_edit()
        return result if result.eligible(workspace) else None

    def validate_edit(self) -> None:
        if self.lock_only or self.react_group:
            native([self.cli, "pnpm-edit", "--path", str(self.path), *self.update_args()], 1024 * 1024)

    def eligible(self, workspace: Path) -> bool:
        # Runner-controlled routing prevents consumer configuration from changing registry origin.
        config, feed = workspace / "pnpm-config.json", workspace / "pnpm-feed.json"
        config.write_text('{"version":1,"managers":["npm"]}')
        feed.write_text('{"feeds":{}}')
        packages = ["react", "react-dom"] if self.react_group else [self.dependency["name"]]
        return all(self.eligible_release(config, feed, name) for name in packages)

    def eligible_release(self, config: Path, feed: Path, name: str) -> bool:
        releases = json.loads(native([self.cli, "--config", str(config), "inspect", "npm", name,
                                      "--path", str(self.checkout), "--feed-policy", str(feed), "--minimum-days", "7"]))
        return any(row["version"] == self.target and row["age"] == "eligible"
                   and row["availability"] == "available" and row["feed"] == "public" for row in releases)

    @property
    def lock_only(self) -> bool:
        return self.dependency["constraint"] != self.dependency["version"]

    def update_args(self) -> list[str]:
        args = ["--manifest", self.dependency["manifest"], "--group", self.dependency["group"],
                "--package", self.dependency["name"], "--from", self.dependency["version"], "--to", self.target]
        if self.lock_only:
            args.append("--lockfile-only")
        if self.react_group:
            args.append("--react-group")
        return args

    def stage(self, project: Path) -> None:
        project.mkdir()
        for name, digest in self.inputs.items():
            path = PurePosixPath(".npmrc") if name == ".npmrc" else relative(name)
            if path.name not in {"pnpm-lock.yaml", "pnpm-workspace.yaml", "package.json", ".npmrc"}:
                raise SchedulerError("Unexpected pnpm preparation input.")
            source = self.path.joinpath(*path.parts)
            if source.resolve(strict=True) != source:
                raise SchedulerError("Pnpm input must not follow symlinks.")
            data = read_input(source)
            if hashlib.sha256(data).hexdigest() != digest:
                raise SchedulerError("Pnpm input changed during staging.")
            destination = project.joinpath(*path.parts)
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(data)

    def apply_edit(self, project: Path) -> None:
        owner = "pnpm-workspace.yaml" if self.dependency["catalog"] is not None else self.dependency["manifest"]
        updated = native([self.cli, "pnpm-edit", "--path", str(self.path), *self.update_args()], 1024 * 1024)
        project.joinpath(*relative(owner).parts).write_bytes(updated)

    def prepare_args(self, resolver: str, cache: Path, base: str, patch: Path) -> list[str]:
        return [self.cli, "pnpm-prepare", "--path", str(self.checkout), "--workspace", self.root or ".",
                "--inventory", str(self.inventory), "--base", base, "--resolver-image", resolver,
                "--resolver-cache", str(cache), "--output", str(patch), *self.update_args()]


def select_dependency(dependencies: list[dict], manifest: str, candidate: dict) -> dict | None:
    selected = [dep for dep in dependencies if dep["manifest"] == manifest and dep["group"] == candidate["group"]
                and dep["name"] == candidate["package"] and dep["workspace"] is None]
    if len(selected) != 1:
        return None
    dep = selected[0]
    if (dep["constraint"] != dep["version"] and dep["catalog"] is not None) or not VERSION.fullmatch(dep["version"]):
        return None
    old = tuple(map(int, dep["version"].split(".")))
    new = tuple(map(int, candidate["target"].split(".")))
    return dep if old[0] == new[0] and old < new else None


def react_partner(dependencies: list[dict], dep: dict) -> list[dict]:
    partner = {"react": "react-dom", "react-dom": "react"}.get(dep["name"])
    owners = {dep["manifest"]}
    if dep["catalog"] is not None:
        owners.update(other["manifest"] for other in dependencies if other["name"] == dep["name"] and other["catalog"] == dep["catalog"])
    return [other for other in dependencies if other["name"] == partner and other["manifest"] in owners]


def matching_react_pins(dep: dict, partners: list[dict]) -> bool:
    if dep["name"] != "react" or len(partners) != 1:
        return False
    partner = partners[0]
    return (dep["group"] == partner["group"] and dep["catalog"] is None and partner["catalog"] is None
            and dep["workspace"] is None and partner["workspace"] is None
            and dep["constraint"] == dep["version"] == partner["constraint"] == partner["version"])


def valid_react_selection(dependencies: list[dict], dep: dict, grouped: bool) -> bool:
    paired = react_partner(dependencies, dep)
    return grouped == bool(paired) and (not grouped or matching_react_pins(dep, paired))
