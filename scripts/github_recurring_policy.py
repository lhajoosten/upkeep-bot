"""Operator-controlled immutable resolver and manifest scope for recurring drafts."""
from __future__ import annotations

import json
from dataclasses import dataclass

from github_dependency_publisher import RESOLVER_IMAGE, selection_args
from github_pin_publisher import SHA
from github_scheduler import SchedulerError
from github_workspace_inputs import relative
from github_cargo import validate_policy as validate_cargo_policy
from github_pnpm import validate_policy as validate_pnpm_policy

MINIMUM_DAYS = 7
MAX_PROJECTS = 64
MANIFESTS = {"python": "pyproject.toml", "npm": "package.json", "pnpm": "package.json", "cargo": "Cargo.toml"}


@dataclass(frozen=True)
class Scope:
    ecosystem: str
    resolver_image: str
    manifests: list[str]
    workspace: str | None = None

    def validate(self) -> None:
        if self.ecosystem not in MANIFESTS or not RESOLVER_IMAGE.fullmatch(self.resolver_image):
            raise SchedulerError("Invalid recurring ecosystem or immutable resolver.")
        self.validate_manifests()
        self.validate_workspace()

    def validate_manifests(self) -> None:
        if not isinstance(self.manifests, list) or not 1 <= len(self.manifests) <= 512:
            raise SchedulerError("Invalid recurring manifest scope.")
        paths = {relative(manifest) for manifest in self.manifests}
        if len(paths) != len(self.manifests) or any(path.name != MANIFESTS[self.ecosystem] for path in paths):
            raise SchedulerError("Invalid or duplicated recurring manifest scope.")

    def validate_workspace(self) -> None:
        if self.ecosystem in {"pnpm", "cargo"}:
            if not isinstance(self.workspace, str):
                raise SchedulerError("Recurring native scope requires a workspace path.")
            relative(self.workspace, root_allowed=True)
        elif self.workspace is not None or len(self.manifests) != 1:
            raise SchedulerError("Ordinary registry scopes require one manifest.")

    def seed_policy(self, repository: Repository, base: str, candidate: dict) -> dict:
        if self.ecosystem == "pnpm" and candidate.get("kind") == "pnpm_group":
            validate_pnpm_policy(self.workspace, candidate)
        else:
            selection_args(candidate)
            if candidate["kind"] != "individual" and not (self.ecosystem == "python" and candidate["kind"] == "python_group"):
                raise SchedulerError("Candidate exceeds the approved recurring scope.")
        if candidate["manifest"] not in self.manifests:
            raise SchedulerError("Candidate exceeds the approved recurring scope.")
        policy = {"repository_id": repository.repository_id, "approved_base": base,
                  "resolver_image": self.resolver_image, "candidate": candidate,
                  "allow_public_registry": repository.allow_public_registry, "minimum_days": MINIMUM_DAYS}
        if self.ecosystem == "python":
            policy["python_groups"] = True
        if self.ecosystem in {"pnpm", "cargo"}:
            validator = validate_pnpm_policy if self.ecosystem == "pnpm" else validate_cargo_policy
            validator(self.workspace, candidate)
            policy[f"{self.ecosystem}_workspace"] = self.workspace
            policy["approved_manifests"] = self.manifests
        return policy


@dataclass(frozen=True)
class Repository:
    repository_id: int
    allow_public_registry: bool
    projects: tuple[Scope, ...]

    def validate(self) -> None:
        if type(self.repository_id) is not int or self.repository_id <= 0 or type(self.allow_public_registry) is not bool:
            raise SchedulerError("Invalid recurring repository identity or registry authorization.")
        if len(self.projects) > MAX_PROJECTS:
            raise SchedulerError("Recurring workspace count exceeds its limit.")
        seen = set()
        for scope in self.projects:
            scope.validate()
            identity = (scope.ecosystem, scope.workspace, tuple(sorted(scope.manifests)))
            if identity in seen:
                raise SchedulerError("Duplicated recurring project scope.")
            seen.add(identity)


@dataclass(frozen=True)
class ScopeRevision:
    repository: Repository
    scope: Scope
    base: str


def repository_policy(entry: dict) -> Repository:
    if set(entry) != {"repository_id", "allow_public_registry", "projects"} or not isinstance(entry["projects"], list):
        raise SchedulerError("Invalid recurring repository policy.")
    repository = Repository(entry["repository_id"], entry["allow_public_registry"], tuple(Scope(**p) for p in entry["projects"]))
    repository.validate()
    return repository


def policies(raw: str) -> dict[int, Repository]:
    if len(raw.encode()) > 48 * 1024:
        raise SchedulerError("Recurring policy exceeds its limit.")
    config = json.loads(raw)
    if set(config) != {"version", "consumers"} or config["version"] != 1:
        raise SchedulerError("Unsupported recurring policy version.")
    if not isinstance(config["consumers"], list) or not 1 <= len(config["consumers"]) <= 64:
        raise SchedulerError("Invalid recurring consumer count.")
    result = {}
    for entry in config["consumers"]:
        repository = repository_policy(entry)
        if repository.repository_id in result:
            raise SchedulerError("Duplicated recurring repository policy.")
        result[repository.repository_id] = repository
    return result


@dataclass(frozen=True)
class Refresh:
    repository_id: int
    prior_id: int
    prior_head: str
    ecosystem: str
    workspace: str | None
    candidate: dict

    @classmethod
    def parse(cls, raw: str) -> Refresh:
        if len(raw.encode()) > 8192:
            raise SchedulerError("Stale review policy exceeds its limit.")
        refresh = cls(**json.loads(raw))
        if (type(refresh.repository_id) is not int or refresh.repository_id <= 0
                or type(refresh.prior_id) is not int or refresh.prior_id <= 0
                or not SHA.fullmatch(refresh.prior_head)):
            raise SchedulerError("Invalid stale review approval.")
        return refresh

    def project(self, policy: Repository, base: str) -> Scope:
        matches = [scope for scope in policy.projects if scope.ecosystem == self.ecosystem
                   and scope.workspace == self.workspace and self.candidate.get("manifest") in scope.manifests]
        if self.repository_id != policy.repository_id or len(matches) != 1:
            raise SchedulerError("Stale review lies outside the approved project scope.")
        matches[0].seed_policy(policy, base, self.candidate)
        return matches[0]

    def approval(self) -> dict:
        return {"id": self.prior_id, "head": self.prior_head}
