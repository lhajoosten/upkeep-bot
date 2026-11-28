"""Exercise active receipt verification through the CLI against a loopback Azure replay."""

import difflib
import hashlib
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import urllib.parse
from pathlib import Path

cli = str(Path(sys.argv[1]).resolve())
bot = "2b311f22-6cf8-409a-8668-680d1e81d3cd"
base, head, target_head = "1" * 40, "2" * 40, "3" * 40


def digest(value):
    return hashlib.sha256(value).hexdigest()


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    manifest = '{"dependencies":{"tool":"^1.0.0"}}\n'
    lock_before = (
        json.dumps(
            {
                "lockfileVersion": 3,
                "packages": {
                    "": {"dependencies": {"tool": "^1.0.0"}},
                    "node_modules/tool": {"version": "1.0.0"},
                },
            },
            indent=2,
        )
        + "\n"
    )
    lock_after = lock_before.replace('"version": "1.0.0"', '"version": "1.0.1"')
    patch = "".join(
        difflib.unified_diff(
            lock_before.splitlines(keepends=True),
            lock_after.splitlines(keepends=True),
            "a/nested/package-lock.json",
            "b/nested/package-lock.json",
        )
    ).encode()
    (root / "patch").write_bytes(patch)
    report = {
        "schema_version": 1,
        "base_revision": base,
        "patch_sha256": digest(patch),
        "resolver_image": "fixture",
        "update_group": None,
        "files": {
            "nested/package.json": {
                "before": digest(manifest.encode()),
                "after": digest(manifest.encode()),
            },
            "nested/package-lock.json": {
                "before": digest(lock_before.encode()),
                "after": digest(lock_after.encode()),
                "content": lock_after,
            },
        },
        "updates": [
            {
                "declaration": {
                    "ecosystem": "npm",
                    "manifest": "nested/package.json",
                    "name": "tool",
                    "group": "dependencies",
                    "requirement": "^1.0.0",
                    "constraint": "^1.0.0",
                },
                "baseline": "1.0.0",
                "target": "1.0.1",
                "category": "patch",
                "release_notes": None,
                "lockfile": "nested/package-lock.json",
                "lockfile_only": True,
            }
        ],
    }
    (root / "report").write_text(json.dumps(report))
    (root / "target").write_text(
        json.dumps(
            {
                "organization": "fixture",
                "project_id": "00000000-0000-4000-8000-000000000001",
                "repository_id": "00000000-0000-4000-8000-000000000002",
                "branch": "main",
            }
        )
    )
    cmd = [
        cli,
        "azure-preview",
        "--report",
        str(root / "report"),
        "--patch",
        str(root / "patch"),
        "--target",
        str(root / "target"),
    ]
    preview = json.loads(
        subprocess.run(cmd, cwd=root, check=True, capture_output=True, text=True).stdout
    )
    source = preview["pull_request"]["sourceRefName"]
    marker = f"Upkeep dependency update\n\nBase: {base}\nPatch-SHA256: {digest(patch)}"
    state = {"case": "ok", "details": 0, "writes": 0}

    class Azure(http.server.BaseHTTPRequestHandler):
        def reply(self, value):
            data = json.dumps(value).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            state["writes"] += 1
            self.send_error(405)

        do_PATCH = do_PUT = do_DELETE = do_POST

        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            q = urllib.parse.parse_qs(url.query)
            assert q["api-version"] == ["7.1"]
            assert "Authorization" not in self.headers
            case = state["case"]
            pr = {
                "pullRequestId": 17,
                "sourceRefName": source,
                "targetRefName": "refs/heads/main",
                "status": "active",
                "isDraft": True,
                "createdBy": {"id": bot},
                "lastMergeSourceCommit": {"commitId": head},
            }
            if case == "foreign":
                pr["createdBy"]["id"] = "foreign"
            if case == "fork":
                pr["forkSource"] = {"repository": {}}
            if url.path.endswith("/refs"):
                name = "refs/" + q["filter"][0]
                oid = target_head if name == "refs/heads/main" else head
                if case == "moved" and name == source and state["details"] >= 2:
                    oid = "4" * 40
                return self.reply({"value": [{"name": name, "objectId": oid}]})
            if url.path.endswith("/pullrequests/17"):
                state["details"] += 1
                if case == "changed_pr" and state["details"] == 2:
                    pr["isDraft"] = False
                return self.reply(pr)
            if url.path.endswith("/pullrequests"):
                assert q["$top"] == ["101"]
                return self.reply(
                    {
                        "value": []
                        if case == "missing"
                        else [pr, pr]
                        if case == "duplicate"
                        else [pr]
                    }
                )
            if url.path.endswith("/pushes"):
                return self.reply(
                    {
                        "value": [
                            {
                                "pushedBy": {"id": bot},
                                "refUpdates": [{"name": source, "newObjectId": head}],
                            }
                        ]
                    }
                )
            if url.path.endswith("/commits/" + head + "/changes"):
                assert q["top"] == ["1001"] and q["skip"] == ["0"]
                rows = [
                    {
                        "changeType": "edit",
                        "item": {"gitObjectType": "tree", "path": "/nested"},
                    },
                    {
                        "changeType": "edit",
                        "item": {
                            "gitObjectType": "blob",
                            "path": "/nested/package-lock.json",
                        },
                    },
                ]
                if case == "extra":
                    rows.append(
                        {
                            "changeType": "edit",
                            "item": {"gitObjectType": "blob", "path": "/other"},
                        }
                    )
                if case == "missing_leaf":
                    rows.pop()
                if case == "tree":
                    rows[0]["item"]["path"] = "/unrelated"
                if case == "delete":
                    rows[1]["changeType"] = "delete"
                return self.reply(
                    {
                        "changeCounts": {"Edit": len(rows) + (case == "counts")},
                        "changes": rows,
                    }
                )
            if url.path.endswith("/commits/" + head):
                return self.reply(
                    {
                        "commitId": head,
                        "parents": ["5" * 40 if case == "parent" else base],
                        "comment": marker,
                        "commentTruncated": case == "truncated",
                    }
                )
            if url.path.endswith("/items"):
                path = q["path"][0]
                version = q["versionDescriptor.version"][0]
                if path == "/nested/package.json":
                    content = manifest
                else:
                    assert path == "/nested/package-lock.json"
                    assert version in (head, base)
                    content = lock_after if version == head else lock_before
                if (case == "digest" and version == head) or (
                    case == "base_digest" and version == base
                ):
                    content = "wrong"
                return self.reply(
                    {"path": path, "gitObjectType": "blob", "content": content}
                )
            self.send_error(404)

        def log_message(self, *args):
            pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Azure) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            for case in [
                "ok",
                "foreign",
                "fork",
                "missing",
                "duplicate",
                "moved",
                "changed_pr",
                "extra",
                "missing_leaf",
                "tree",
                "delete",
                "counts",
                "parent",
                "truncated",
                "digest",
                "base_digest",
            ]:
                state.update(case=case, details=0)
                result = subprocess.run(
                    [
                        *cmd,
                        "--verify-active",
                        "17",
                        "--replay-port",
                        str(server.server_port),
                    ],
                    cwd=root,
                    env={**os.environ, "UPKEEP_AZURE_BOT_ID": bot},
                    capture_output=True,
                    text=True,
                    check=False,
                    timeout=10,
                )
                assert (result.returncode == 0) == (case == "ok"), (
                    case,
                    result.stdout,
                    result.stderr,
                )
                if case == "ok":
                    receipt = json.loads(result.stdout)
                    assert (
                        receipt["source_head"] == head
                        and receipt["target_head"] == target_head
                        and receipt["pull_request_id"] == 17
                        and receipt["bot_id"] == bot
                    )
            assert state["writes"] == 0
        finally:
            server.shutdown()
            thread.join()
print("Azure active receipt replay passed")
