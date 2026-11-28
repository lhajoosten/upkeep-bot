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

    def git_hash(kind, payload):
        return hashlib.sha1(f"{kind} {len(payload)}\0".encode() + payload).hexdigest()

    def tree(entries):
        entries.sort(key=lambda e: (e["relativePath"] + ("/" if e["gitObjectType"] == "tree" else "")).encode())
        raw = b"".join(
            f'{entry["mode"]} {entry["relativePath"]}\0'.encode() + bytes.fromhex(entry["objectId"])
            for entry in entries
        )
        oid = git_hash("tree", raw)
        return oid, {"objectId": oid, "treeEntries": entries}

    def entry(name, mode, kind, oid):
        return {"relativePath": name, "mode": mode, "gitObjectType": kind, "objectId": oid}

    def fixture_trees(case):
        before_leaf = entry("package-lock.json", "100755" if case == "executable_preserved" else "100644", "blob", git_hash("blob", lock_before.encode()))
        after_leaf = entry("package-lock.json", "100755" if case == "executable" else "120000" if case == "symlink" else "100755" if case == "executable_preserved" else "100644", "blob", git_hash("blob", lock_after.encode()))
        if case == "wrong_base_blob":
            before_leaf["objectId"] = "f" * 40
        if case == "wrong_blob":
            after_leaf["objectId"] = "f" * 40
        manifest_entry = entry("package.json", "100644", "blob", git_hash("blob", manifest.encode()))
        before_nested, before_nested_body = tree([before_leaf, manifest_entry])
        after_nested, after_nested_body = tree([after_leaf, manifest_entry])
        untouched = entry("unrelated", "100644", "blob", "a" * 40)
        after_untouched = entry("unrelated", "100755" if case == "unrelated_mode" else "100644", "blob", "b" * 40 if case == "unrelated_change" else "a" * 40)
        prefix = entry("nested.foo", "100644", "blob", "c" * 40)
        before_root, before_root_body = tree([entry("nested", "40000", "tree", before_nested), untouched, prefix])
        after_root, after_root_body = tree([entry("nested", "40000", "tree", after_nested), after_untouched, prefix])
        if case == "omitted_tree_entry":
            after_root_body["treeEntries"].pop()
        return before_root, after_root, {before_root: before_root_body, after_root: after_root_body,
                                         before_nested: before_nested_body, after_nested: after_nested_body}

    # Git independently checks ordering where a file name prefixes a tree name.
    git_dir = root / "git-fixture"
    subprocess.run(["git", "init", "-q", str(git_dir)], check=True)
    root_id, _, bodies = fixture_trees("ok")
    git_input = "".join(
        f'{e["mode"]} {e["gitObjectType"]} {e["objectId"]}\t{e["relativePath"]}\n'
        for e in bodies[root_id]["treeEntries"]
    )
    git_tree = subprocess.run(["git", "mktree", "--missing"], cwd=git_dir,
                              input=git_input, capture_output=True, text=True, check=True).stdout.strip()
    assert git_tree == root_id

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
            before_root, after_root, trees = fixture_trees(case)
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
                        "treeId": after_root,
                        "parents": ["5" * 40 if case == "parent" else base],
                        "comment": marker,
                        "commentTruncated": case == "truncated",
                    }
                )
            if url.path.endswith("/commits/" + base):
                return self.reply({"commitId": base, "treeId": before_root})
            if "/trees/" in url.path:
                return self.reply(trees[url.path.rsplit("/", 1)[1]])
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
                "executable_preserved",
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
                "executable",
                "symlink",
                "wrong_blob",
                "wrong_base_blob",
                "unrelated_mode",
                "unrelated_change",
                "omitted_tree_entry",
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
                assert (result.returncode == 0) == (case in ("ok", "executable_preserved")), (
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
                        and receipt["base_tree"] == fixture_trees(case)[0]
                        and receipt["source_tree"] == fixture_trees(case)[1]
                    )
            assert state["writes"] == 0
        finally:
            server.shutdown()
            thread.join()
print("Azure active receipt replay passed")
