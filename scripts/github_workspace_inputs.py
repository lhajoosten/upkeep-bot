"""Bounded native workspace evidence and portable policy paths."""
import re
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

from github_scheduler import SchedulerError

VERSION = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


@dataclass(frozen=True)
class WorkspaceSelection:
    checkout: Path
    root: str
    workspace: Path
    candidate: dict
    approved_manifests: list[str] | None


def relative(raw: str, root_allowed: bool = False) -> PurePosixPath:
    if raw == "" and root_allowed:
        return PurePosixPath()
    path = PurePosixPath(raw)
    if (path.is_absolute() or path.as_posix() != raw or "\\" in raw
            or not path.parts or any(part.startswith(".") for part in path.parts)):
        raise SchedulerError("Invalid approved workspace input path.")
    return path


def native(args: list[str], limit: int = 32 * 1024 * 1024) -> bytes:
    with tempfile.TemporaryFile() as output:
        result = subprocess.run(args, stdout=output, stderr=subprocess.DEVNULL, timeout=180, check=False)
        output.seek(0)
        data = output.read(limit + 1)
    if result.returncode or len(data) > limit:
        raise SchedulerError("Approved native workspace operation failed.")
    return data
