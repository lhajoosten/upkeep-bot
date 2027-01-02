"""Check one protected operator's selection offline. Never invoke a publisher."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import stat


FILES = ("plan.json", "report.json", "update.patch")
IDENTITY = ("repository_id", "ref", "base", "producer", "workflow", "run", "attempt",
            "trust", "tool_sha256", "resolver_image")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or not 0 < info.st_size <= 32 << 20:
        raise ValueError("expected a bounded regular file")
    return path.read_bytes()


def unique(pairs):
    if len(pairs) != len(dict(pairs)):
        raise ValueError("ambiguous JSON")
    return dict(pairs)


def document(data):
    value = json.loads(data, object_pairs_hook=unique)
    if not isinstance(value, dict):
        raise ValueError("expected an object")
    return value


def verify_identity(selection, actual):
    if set(actual) != set(IDENTITY) or actual != selection["identity"]:
        raise ValueError("unexpected source run")
    validate_fields(actual)


def validate_fields(actual):
    for value in actual.values():
        if not isinstance(value, str) or not value.strip() or value != value.strip():
            raise ValueError("invalid identity field")
    if actual["trust"] != "protected" or not actual["ref"].startswith("refs/heads/"):
        raise ValueError("unprotected selection")
    for key, size in (("producer", 40), ("base", 40), ("tool_sha256", 64)):
        if not re.fullmatch("[0-9a-f]{%d}" % size, actual[key]) or actual[key] == "0" * size:
            raise ValueError("invalid identity digest")
    if not re.fullmatch(r"[1-9][0-9]*", actual["attempt"]):
        raise ValueError("invalid run attempt")


def verify(approval, observation, artifact, ledger):
    # Both records and the durable ledger belong to the operator, outside the download.
    root = artifact.resolve(strict=True)
    if artifact.is_symlink() or any(p.resolve().is_relative_to(root) for p in (approval, observation, ledger)):
        raise ValueError("invalid trust boundary")
    selection = document(read(approval))
    actual = document(read(observation))
    verify_identity(selection, actual)
    files = {name: read(root / name) for name in FILES}
    if {name: digest(data) for name, data in files.items()} != selection["sha256"]:
        raise ValueError("unapproved artifact")
    report = document(files["report.json"])
    if report["base_revision"] != actual["base"] or report["resolver_image"] != actual["resolver_image"]:
        raise ValueError("prepared inputs differ")
    if report["patch_sha256"] != digest(files["update.patch"]):
        raise ValueError("patch differs")
    key = digest(json.dumps([actual["repository_id"], actual["workflow"], actual["run"]]).encode())
    with (ledger / key).open("x") as claim:
        json.dump(selection, claim, sort_keys=True)
    return {"verified": True, "writes": False, "claim": key}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("approval", "observation", "artifact", "ledger"):
        parser.add_argument("--" + name, required=True, type=Path)
    try:
        print(json.dumps(verify(**vars(parser.parse_args()))))
    except (OSError, ValueError, TypeError, KeyError, RecursionError):
        parser.exit(5, "Invalid or replayed Source selection. Preserve evidence for review.\n")
