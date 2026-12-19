"""Approved pnpm inputs and exact candidates for the GitHub scheduler."""
from __future__ import annotations

import hashlib
import json
import re
import stat
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

from github_scheduler import SchedulerError
from github_workspace_inputs import VERSION, WorkspaceSelection, native, relative
from github_pnpm_tools import latest_version, supported_version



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
    if candidate["kind"] == "pnpm_group":
        validate_group_candidate(candidate)
    manifest = relative(candidate["manifest"])
    if manifest.name != "package.json" or not manifest.is_relative_to(workspace):
        raise SchedulerError("Candidate is outside the approved pnpm workspace.")
    if not VERSION.fullmatch(candidate["target"]):
        raise SchedulerError("Pnpm publication requires an exact stable target.")


def validate_group_candidate(candidate: dict) -> None:
    if set(candidate) != {"kind", "manifest", "group", "package", "target", "update_group", "packages"}:
        raise SchedulerError("Invalid pnpm group selection.")
    packages = candidate["packages"]
    name = candidate["update_group"]
    if not isinstance(packages, list) or not 2 <= len(packages) <= 32 or packages != sorted(set(packages)):
        raise SchedulerError("Invalid pnpm group members.")
    if candidate["package"] != packages[0] or not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9_.-]{1,80}", name):
        raise SchedulerError("Invalid pnpm group name or anchor.")


def project_version(project: Path, cached_version: str | None = None) -> str:
    manifest = json.loads(read_input(project / "package.json"))
    if "packageManager" not in manifest:
        return cached_version if cached_version is not None else latest_version()
    pin = manifest["packageManager"]
    if not isinstance(pin, str) or not pin.startswith("pnpm@") or not supported_version(pin.removeprefix("pnpm@")):
        raise SchedulerError("Unsupported exact pnpm package-manager pin.")
    version = pin.removeprefix("pnpm@")
    if cached_version is not None and cached_version != version:
        raise SchedulerError("Cached pnpm tool version differs from the consumer pin.")
    return version


def cache_version(cache: Path) -> str | None:
    record = cache / "pnpm-tool-version.json"
    if not record.exists():
        return None
    version = json.loads(read_input(record))["version"]
    if not supported_version(version):
        raise SchedulerError("Invalid cached pnpm tool version.")
    return version


def configured_groups(cli: str, checkout: Path, workspace: str) -> dict:
    return json.loads(native([cli, "pnpm-inventory", "--groups", "--path", str(checkout), "--workspace", workspace or "."]))


def member_identity(dep: dict) -> dict:
    return {key: dep[key] for key in ("manifest", "group", "name")}


def group_members(dependencies: list[dict], members: list[dict]) -> list[dict]:
    return [dep for dep in dependencies if member_identity(dep) in members]


def matching_group_members(members: list[dict], expected: int) -> bool:
    if len(members) != expected or not 2 <= len(members) <= 32:
        return False
    first = members[0]
    return all(member["manifest"] == first["manifest"] and member["group"] == first["group"]
               and member["catalog"] is None and member["workspace"] is None
               and VERSION.fullmatch(member["version"]) and member["version"] == first["version"] for member in members)


def configured_members(cli: str, checkout: Path, workspace: str, candidate: dict, dependencies: list[dict]) -> list[dict] | None:
    groups = configured_groups(cli, checkout, workspace)
    prefix = relative(workspace, root_allowed=True)
    scoped = [{**dep, "manifest": (prefix / relative(dep["manifest"])).as_posix()} for dep in dependencies]
    anchor = {"manifest": candidate["manifest"], "group": candidate["group"], "name": candidate["package"]}
    if candidate["kind"] == "individual":
        if any(anchor in members for members in groups.values()):
            return None
        return group_members(scoped, [anchor])
    members = groups.get(candidate["update_group"], [])
    if anchor not in members:
        return None
    selected = group_members(scoped, members)
    if not matching_group_members(selected, len(members)) or sorted(dep["name"] for dep in selected) != candidate["packages"]:
        return None
    return selected


def edit_args(dep: dict, target: str, update_group: str | None = None, packages: tuple[str, ...] = ()) -> list[str]:
    args = ["--manifest", dep["manifest"], "--group", dep["group"],
            "--package", dep["name"], "--from", dep["version"], "--to", target]
    if update_group is not None:
        args.extend(["--update-group", update_group])
        for name in packages[1:]:
            args.extend(["--with-package", name])
    elif dep["constraint"] != dep["version"]:
        args.append("--lockfile-only")
    return args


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
    update_group: str | None = None
    packages: tuple[str, ...] = ()
    range_packages: tuple[str, ...] = ()

    @classmethod
    def select(cls, cli: str, selection: WorkspaceSelection, cached_version: str | None = None) -> Project | None:
        checkout, root, workspace = selection.checkout, selection.root, selection.workspace
        candidate, approved_manifests = selection.candidate, selection.approved_manifests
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
        version = project_version(project, cached_version)
        members = configured_members(cli, checkout, root, candidate, report["dependencies"])
        if members is None:
            return None
        ranged = tuple(sorted(dep["name"] for dep in members if dep["constraint"] != dep["version"]))
        result = cls(cli, checkout, root, project, inventory, report["input_sha256"], selected, candidate["target"], version,
                     candidate.get("update_group"), tuple(candidate.get("packages", ())), ranged)
        result.validate_edit()
        return result if result.eligible(workspace) else None

    def validate_edit(self) -> None:
        if self.range_packages or self.update_group:
            native([self.cli, "pnpm-edit", "--path", str(self.path), *self.update_args()], 1024 * 1024)

    def eligible(self, workspace: Path) -> bool:
        # Runner-controlled routing prevents consumer configuration from changing registry origin.
        config, feed = workspace / "pnpm-config.json", workspace / "pnpm-feed.json"
        config.write_text('{"version":1,"managers":["npm"]}')
        feed.write_text('{"feeds":{}}')
        packages = self.packages or (self.dependency["name"],)
        return all(self.eligible_release(config, feed, name) for name in packages)

    def eligible_release(self, config: Path, feed: Path, name: str) -> bool:
        releases = json.loads(native([self.cli, "--config", str(config), "inspect", "npm", name,
                                      "--path", str(self.checkout), "--feed-policy", str(feed), "--minimum-days", "7"]))
        return any(row["version"] == self.target and row["age"] == "eligible"
                   and row["availability"] == "available" and row["feed"] == "public" for row in releases)

    @property
    def range_selectors(self) -> tuple[str, ...]:
        return tuple(f"{name}@{self.target}" for name in self.range_packages)

    def update_args(self) -> list[str]:
        return edit_args(self.dependency, self.target, self.update_group, self.packages)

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
                "--resolver-version", self.version, "--resolver-cache", str(cache), "--output", str(patch), *self.update_args()]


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
