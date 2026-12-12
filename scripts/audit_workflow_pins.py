"""Audit GitHub reusable workflow pins.

This is a small, offline helper that inspects the repository's own
`.github/workflows` definitions and extracts reusable workflow references.

The check is intentionally conservative: it only flags `uses:` entries that
reference `.github/workflows/...@<ref>` and considers a reference "pinned" when
`<ref>` is a 40-character hex SHA.
"""

from __future__ import annotations

import argparse
import json
import re
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Iterable, Iterator


_USES_REUSABLE_WORKFLOW_RE = re.compile(
    r"^\s*uses:\s+(?P<target>[^\s#]+)\s*(?:#\s*(?P<comment>.*))?$"
)


@dataclass(frozen=True)
class ReusableWorkflowUse:
    file: str
    line: int
    target: str
    owner: str
    repo: str
    workflow_path: str
    ref: str
    pinned: bool
    comment: str | None = None


def _iter_workflow_files(root: Path) -> Iterator[Path]:
    workflows = root / ".github" / "workflows"
    if not workflows.is_dir():
        return
    for path in sorted(workflows.iterdir()):
        if path.suffix.lower() in {".yml", ".yaml"} and path.is_file():
            yield path


def _is_sha(ref: str) -> bool:
    return bool(re.fullmatch(r"[0-9a-f]{40}", ref))


def _parse_reusable_target(target: str) -> tuple[str, str, str, str] | None:
    """Return (owner, repo, workflow_path, ref) for reusable workflow uses."""
    if "/.github/workflows/" not in target or "@" not in target:
        return None
    before_ref, ref = target.rsplit("@", 1)
    owner_repo, workflow_path = before_ref.split("/.github/workflows/", 1)
    if "/" not in owner_repo:
        return None
    owner, repo = owner_repo.split("/", 1)
    if not owner or not repo or not workflow_path or not ref:
        return None
    return owner, repo, workflow_path, ref


def find_reusable_workflow_uses(root: Path) -> list[ReusableWorkflowUse]:
    uses: list[ReusableWorkflowUse] = []
    for path in _iter_workflow_files(root):
        rel_path = path.relative_to(root).as_posix()
        for lineno, raw_line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            match = _USES_REUSABLE_WORKFLOW_RE.match(raw_line)
            if not match:
                continue
            target = match.group("target")
            parsed = _parse_reusable_target(target)
            if not parsed:
                continue
            owner, repo, workflow_path, ref = parsed
            uses.append(
                ReusableWorkflowUse(
                    file=rel_path,
                    line=lineno,
                    target=target,
                    owner=owner,
                    repo=repo,
                    workflow_path=workflow_path,
                    ref=ref,
                    pinned=_is_sha(ref),
                    comment=(match.group("comment") or None),
                )
            )
    uses.sort(key=lambda u: (u.file, u.line, u.target))
    return uses


def render_text(uses: Iterable[ReusableWorkflowUse]) -> str:
    lines: list[str] = []
    for entry in uses:
        status = "pinned" if entry.pinned else "floating"
        suffix = f"  # {entry.comment}" if entry.comment else ""
        lines.append(
            f"{entry.file}:{entry.line}: {status}: {entry.owner}/{entry.repo}/.github/workflows/{entry.workflow_path}@{entry.ref}{suffix}"
        )
    return "\n".join(lines)


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path.cwd(),
        help="Repository root (defaults to current working directory)",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Emit JSON to stdout",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)
    uses = find_reusable_workflow_uses(args.root)
    if args.json:
        print(json.dumps([asdict(entry) for entry in uses], sort_keys=True))
    else:
        print(render_text(uses))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
