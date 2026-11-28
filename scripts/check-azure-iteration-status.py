"""Replay Azure iteration inspection through the public CLI without a tenant or Docker."""
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

cli = str(Path(sys.argv[1]).resolve())
inspect_azure = runpy.run_path(str(Path(__file__).with_name("check-group-preparation.py")))["inspect_azure"]
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    patch = b"fixture patch\n"
    (root / "patch").write_bytes(patch)
    digest = lambda b: hashlib.sha256(b).hexdigest()
    content = "updated"
    report = {
        "schema_version": 1, "base_revision": "1" * 40, "patch_sha256": digest(patch),
        "resolver_image": "fixture", "update_group": None,
        "files": {"package.json": {"before": "2" * 64, "after": digest(content.encode()), "content": content},
                  "package-lock.json": {"before": "3" * 64, "after": "3" * 64}},
        "updates": [{"declaration": {"ecosystem": "npm", "manifest": "package.json", "name": "tool",
                                      "group": "dependencies", "requirement": "1", "constraint": "1"},
                     "baseline": "1", "target": "2", "category": "major", "release_notes": None,
                     "lockfile": "package-lock.json", "lockfile_only": False}],
    }
    (root / "report").write_text(json.dumps(report))
    target = {"organization": "fixture", "project_id": "00000000-0000-4000-8000-000000000001",
              "repository_id": "00000000-0000-4000-8000-000000000002", "branch": "main"}
    (root / "target").write_text(json.dumps(target))
    delivery = [cli, "azure-preview", "--report", str(root / "report"), "--patch", str(root / "patch"),
                "--target", str(root / "target")]
    preview = json.loads(subprocess.run(delivery, cwd=root, check=True, capture_output=True, text=True).stdout)
    inspect_azure(delivery, target, preview["pull_request"]["sourceRefName"], report["base_revision"], root)
print("Azure iteration status replay passed")
