#!/usr/bin/env python3
"""Write deterministic registry-free evidence for the private Azure refresh fixture."""

import argparse
import difflib
import hashlib
import json
from pathlib import Path

BASE_FILES = {
    "fixtures/azure-refresh/package.json": '{"dependencies":{"widget":"1.0.0"}}\n',
    "fixtures/azure-refresh/package-lock.json": (
        '{"lockfileVersion":3,"packages":{"":{"dependencies":{"widget":"1.0.0"}},'
        '"node_modules/widget":{"version":"1.0.0"}}}\n'
    ),
}
IMAGE = "synthetic-fixture-no-resolver-image"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def prepare(version, base):
    files = {name: content.replace("1.0.0", version) for name, content in BASE_FILES.items()}
    patch = "".join(
        part
        for name in sorted(BASE_FILES)
        for part in difflib.unified_diff(
            BASE_FILES[name].splitlines(keepends=True),
            files[name].splitlines(keepends=True),
            f"a/{name}",
            f"b/{name}",
        )
    ).encode()
    report = {
        "schema_version": 1,
        "base_revision": base,
        "patch_sha256": digest(patch),
        "resolver_image": IMAGE,
        "update_group": "fixture-tools",
        "files": {
            name: {
                "before": digest(BASE_FILES[name].encode()),
                "after": digest(files[name].encode()),
                "content": files[name],
            }
            for name in sorted(files)
        },
        "updates": [
            {
                "declaration": {
                    "manifest": "fixtures/azure-refresh/package.json",
                    "group": "dependencies",
                    "name": "widget",
                    "ecosystem": "npm",
                    "requirement": "1.0.0",
                    "constraint": "1.0.0",
                },
                "baseline": "1.0.0",
                "target": version,
                "category": "patch",
                "release_notes": None,
                "lockfile": "fixtures/azure-refresh/package-lock.json",
                "lockfile_only": False,
            }
        ],
    }
    return report, patch


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--base", required=True)
    parser.add_argument("--version", choices=("1.0.1", "1.0.2", "1.0.3"), required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if len(args.base) != 40 or any(char not in "0123456789abcdef" for char in args.base):
        parser.error("--base must be a lowercase 40-character commit ID")
    args.out.mkdir(parents=True, exist_ok=True)
    report, patch = prepare(args.version, args.base)
    (args.out / "prepared.json").write_text(json.dumps(report, indent=2) + "\n")
    (args.out / "update.patch").write_bytes(patch)


if __name__ == "__main__":
    main()
