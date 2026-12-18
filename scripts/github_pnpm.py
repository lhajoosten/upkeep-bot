"""Approved pnpm inputs and exact candidates for the GitHub scheduler."""
from __future__ import annotations

import hashlib
import json
import re
import stat
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

from github_scheduler import SchedulerError

TOOLCHAINS = {"11.25.0", "12.14.0", "12.29.0"}
VERSION = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def relative(raw: str, root_allowed: bool = False) -> PurePosixPath:
    if raw == "" and root_allowed:
        return PurePosixPath()
    path = PurePosixPath(raw)
    if (path.is_absolute() or path.as_posix() != raw or "\\" in raw
            or not path.parts or any(part.startswith(".") for part in path.parts)):
        raise SchedulerError("Invalid approved pnpm input path.")
    return path


def native(args: list[str], limit: int = 32 * 1024 * 1024) -> bytes:
    with tempfile.TemporaryFile() as output:
        result = subprocess.run(args, stdout=output, stderr=subprocess.DEVNULL, timeout=180, check=False)
        output.seek(0)
        data = output.read(limit + 1)
    if result.returncode or len(data) > limit:
        raise SchedulerError("Approved pnpm native operation failed.")
    return data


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
    if not candidate or candidate.get("kind") != "individual":
        raise SchedulerError("Pnpm publication requires one approved individual candidate.")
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
        result = cls(cli, checkout, root, project, inventory, report["input_sha256"], selected, candidate["target"], version)
        return result if result.eligible(workspace) else None

    def eligible(self, workspace: Path) -> bool:
        # Runner-controlled routing prevents consumer configuration from changing registry origin.
        config, feed = workspace / "pnpm-config.json", workspace / "pnpm-feed.json"
        config.write_text('{"version":1,"managers":["npm"]}')
        feed.write_text('{"feeds":{}}')
        releases = json.loads(native([self.cli, "--config", str(config), "inspect", "npm", self.dependency["name"],
                                      "--path", str(self.checkout), "--feed-policy", str(feed), "--minimum-days", "7"]))
        return any(row["version"] == self.target and row["age"] == "eligible"
                   and row["availability"] == "available" and row["feed"] == "public" for row in releases)

    def update_args(self) -> list[str]:
        return ["--manifest", self.dependency["manifest"], "--group", self.dependency["group"],
                "--package", self.dependency["name"], "--from", self.dependency["version"], "--to", self.target]

    def stage(self, project: Path) -> None:
        project.mkdir()
        for name, digest in self.inputs.items():
            path = relative(name)
            if path.name not in {"pnpm-lock.yaml", "pnpm-workspace.yaml", "package.json"}:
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
    if dep["constraint"] != dep["version"] or not VERSION.fullmatch(dep["version"]):
        return None
    old = tuple(map(int, dep["version"].split(".")))
    new = tuple(map(int, candidate["target"].split(".")))
    return dep if old[0] == new[0] and old < new else None
