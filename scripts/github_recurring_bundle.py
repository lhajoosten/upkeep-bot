"""Private immutable OCI recovery evidence for a recurring publication attempt."""
from __future__ import annotations

import hashlib
import json
import shutil
import stat
from dataclasses import asdict, dataclass
from pathlib import Path

from github_dependency_publisher import IMAGE, docker, validate_cache
from github_pin_publisher import SHA, stage, write_json
from github_recurring_policy import Repository, Scope, ScopeRevision
from github_scheduler import SchedulerError
from github_uv_cache import CACHE_REPOSITORY, push_image, verify_no_anonymous_pull

FILES = {"descriptor.json": 64 * 1024, "prepared.json": 8 * 1024 * 1024, "candidate.patch": 32 * 1024 * 1024}


def recovery_tag(repository_id: int) -> str:
    # The package is private. Tags do not expose repository names or package identities.
    return "recurring-" + hashlib.sha256(f"upkeep-recurring:{repository_id}".encode()).hexdigest()[:32]


def read_file(path: Path, limit: int) -> bytes:
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > limit:
        raise SchedulerError("Invalid bounded recurring recovery file.")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    if len(data) > limit:
        raise SchedulerError("Recurring recovery file exceeds its limit.")
    return data


def digest(path: Path) -> str:
    return hashlib.sha256(read_file(path, FILES[path.name])).hexdigest()


@dataclass(frozen=True)
class Descriptor:
    repository_id: int
    base: str
    scope: dict
    candidate: dict
    report_sha256: str
    patch_sha256: str

    def verify(self, repository: Repository, evidence: Path) -> None:
        if self.repository_id != repository.repository_id or not SHA.fullmatch(self.base):
            raise SchedulerError("Recovery bundle belongs to another reviewed base or repository.")
        scope = Scope(**self.scope)
        scope.validate()
        if scope not in repository.projects:
            raise SchedulerError("Recovery bundle exceeds current recurring authorization.")
        scope.seed_policy(repository, self.base, self.candidate)
        if self.report_sha256 != digest(evidence / "prepared.json") or self.patch_sha256 != digest(evidence / "candidate.patch"):
            raise SchedulerError("Recurring recovery evidence differs from its stored digests.")
        report = json.loads(read_file(evidence / "prepared.json", FILES["prepared.json"]))
        if report["base_revision"] != self.base or report["patch_sha256"] != self.patch_sha256:
            raise SchedulerError("Recurring recovery report differs from the exact patch.")


def publish_bundle(revision: ScopeRevision, candidate: dict, attempt: Path, cache: Path) -> str:
    repository, scope, base = revision.repository, revision.scope, revision.base
    # Bootstrap is established by the original approved seed workflow. Refuse all
    # consumer data writes if its package is absent or anonymously accessible.
    with stage("recurring_cache_visibility"):
        verify_no_anonymous_pull()
    context = attempt / "bundle"
    context.mkdir(mode=0o700)
    evidence = context / "evidence"
    evidence.mkdir()
    for name in ("prepared.json", "candidate.patch"):
        (evidence / name).write_bytes(read_file(attempt / name, FILES[name]))
    descriptor = Descriptor(repository.repository_id, base, asdict(scope), candidate,
                            digest(evidence / "prepared.json"), digest(evidence / "candidate.patch"))
    descriptor.verify(repository, evidence)
    write_json(evidence / "descriptor.json", asdict(descriptor))
    validate_cache(cache)
    shutil.copytree(cache, context / "seed")
    (context / "Dockerfile").write_text('FROM scratch\nLABEL org.opencontainers.image.source="https://github.com/lhajoosten/upkeep-bot"\nCOPY seed/ /seed/\nCOPY evidence/ /evidence/\n')
    with stage("recurring_cache_push"):
        identity = push_image(context, recovery_tag(repository.repository_id))
    with stage("recurring_cache_visibility"):
        verify_no_anonymous_pull()
    return f"{CACHE_REPOSITORY}@{identity}"


def recovery_bundle(repository: Repository, evidence: Path) -> Descriptor:
    verify_no_anonymous_pull()
    tagged = f"{CACHE_REPOSITORY}:{recovery_tag(repository.repository_id)}"
    docker("pull", "--platform", "linux/amd64", tagged)
    digests = json.loads(docker("image", "inspect", "--format", "{{json .RepoDigests}}", tagged))
    immutable = [item for item in digests if item.startswith(f"{CACHE_REPOSITORY}@") and IMAGE.fullmatch(item)]
    if len(immutable) != 1:
        raise SchedulerError("Cannot establish immutable recurring recovery image.")
    container = docker("create", "--network", "none", immutable[0], "/unused")
    evidence.mkdir(mode=0o700)
    try:
        docker("cp", f"{container}:/evidence/.", str(evidence))
    finally:
        docker("rm", "-f", container)
    if {entry.name for entry in evidence.iterdir()} != set(FILES):
        raise SchedulerError("Unexpected files in recurring recovery bundle.")
    descriptor = Descriptor(**json.loads(read_file(evidence / "descriptor.json", FILES["descriptor.json"])))
    descriptor.verify(repository, evidence)
    return descriptor
