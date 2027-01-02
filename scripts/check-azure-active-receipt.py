"""Exercise active receipt verification through the CLI against a loopback Azure replay."""

import copy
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
    peers = [f"related-package-{i}" for i in range(120)]
    dependencies = dict.fromkeys(["tool", *peers], "^1.0.0")
    manifest = json.dumps({"dependencies": dependencies}) + "\n"
    lock_before = (
        json.dumps(
            {
                "lockfileVersion": 3,
                "packages": {
                    "": {"dependencies": dependencies},
                    **{f"node_modules/{name}": {"version": "1.0.0"} for name in dependencies},
                },
            },
            indent=2,
        )
        + "\n"
    )
    lock_after = lock_before.replace('"version": "1.0.0"', '"version": "1.0.1"', 1)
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
        "update_group": "tools",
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
                "rollout": {"mode": "publish"},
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
    state = {"case": "ok", "details": 0, "writes": 0, "promoted": False,
             "post_cas_list_reads": 0, "post_cas_detail_reads": 0, "stale_responses": 0}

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

    def fixture_trees(case, content=lock_after, candidate_manifest=manifest):
        before_leaf = entry("package-lock.json", "100755" if case == "executable_preserved" else "100644", "blob", git_hash("blob", lock_before.encode()))
        after_leaf = entry("package-lock.json", "100755" if case == "executable" else "120000" if case == "symlink" else "100755" if case == "executable_preserved" else "100644", "blob", git_hash("blob", content.encode()))
        if case == "wrong_base_blob":
            before_leaf["objectId"] = "f" * 40
        if case == "wrong_blob":
            after_leaf["objectId"] = "f" * 40
        manifest_entry = entry("package.json", "100644", "blob", git_hash("blob", manifest.encode()))
        before_nested, before_nested_body = tree([before_leaf, manifest_entry])
        changed = entry("package.json", "100644", "blob", git_hash("blob", candidate_manifest.encode()))
        after_nested, after_nested_body = tree([after_leaf, changed])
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
            if url.path.endswith("/connectionData"):
                return self.reply({"authenticatedUser": {"id": bot}})
            assert q["api-version"] == ["7.1"]
            assert "Authorization" not in self.headers
            case = state["case"]
            before_root, after_root, trees = fixture_trees(case)
            if url.path.endswith("/refs"):
                return self.get_ref(q, case)
            if url.path.endswith(("/pullrequests/17", "/pullrequests")):
                return self.get_pull_requests(url.path, q, case)
            if url.path.endswith("/pushes"):
                ref = q["searchCriteria.refName"][0]
                return self.reply(
                    {
                        "value": [
                            {
                                "pushedBy": {"id": bot},
                                "refUpdates": [{"name": ref, "newObjectId": state.get("refs", {}).get(ref, head),
                                                "oldObjectId": state.get("previous", base)}],
                            }
                        ]
                    }
                )
            if url.path.endswith("/commits/" + head + "/changes"):
                return self.get_changes(q, case)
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
                return self.get_item(q, case)
            self.send_error(404)

        def get_ref(self, q, case):
            name = "refs/" + q["filter"][0]
            if "refs" in state:
                if name not in state["refs"]:
                    return self.reply({"value": []})
                return self.reply({"value": [{"name": name, "objectId": state["refs"][name],
                                             "creator": {"id": bot}}]})
            oid = target_head if name == "refs/heads/main" else head
            if case == "moved_base" and name == "refs/heads/main" and state["details"] >= 2:
                oid = "5" * 40
            if case == "moved" and name == source and state["details"] >= 2:
                oid = "4" * 40
            return self.reply({"value": [{"name": name, "objectId": oid}]})

        def get_pull_requests(self, path, q, case):
            pr = {
                "pullRequestId": 17,
                "sourceRefName": source,
                "targetRefName": "refs/heads/main",
                "status": "active",
                "isDraft": True,
                "createdBy": {"id": bot},
                "lastMergeSourceCommit": {"commitId": state.get("refs", {}).get(source, head)},
                "mergeStatus": "succeeded",
                "lastMergeTargetCommit": {"commitId": base},
                **state.get("text", preview["pull_request"]),
            }
            self.simulate_initial_pr(pr, case)
            is_detail = path.endswith("/pullrequests/17")
            if state.get("promoted"):
                read_kind = "detail" if is_detail else "list"
                state[f"post_cas_{read_kind}_reads"] += 1
                self.simulate_post_cas_metadata(pr, case, read_kind)
                self.simulate_post_cas_refs(pr, case, read_kind)
                self.simulate_post_cas_readback(pr, case, read_kind)
            if is_detail:
                self.simulate_detail_read(pr, case)
                return self.reply(pr)
            assert q["$top"] == ["101"]
            # Azure may truncate the description in list results.
            pr["description"] = "truncated"
            rows = {"missing": [], "duplicate": [pr, pr]}.get(case, [pr])
            return self.reply({"value": rows})

        def simulate_initial_pr(self, pr, case):
            if case == "abandoned":
                pr["status"] = case
            if case == "conflicts":
                pr["mergeStatus"] = case
            if case == "edited":
                pr["description"] = "manual edit"
            if case == "foreign":
                pr["createdBy"]["id"] = "foreign"
            if case == "fork":
                pr["forkSource"] = {"repository": {}}

        def simulate_post_cas_metadata(self, pr, case, read_kind):
            if case == "post_cas_queued" and read_kind == "list" and state["post_cas_list_reads"] == 1:
                pr["mergeStatus"] = "queued"
                state["stale_responses"] += 1
            if case == "post_cas_conflict":
                pr["mergeStatus"] = "conflicts"
            if case == "post_cas_body":
                pr["description"] = "body changed after promotion"
            if case == "post_cas_owner":
                pr["createdBy"]["id"] = "foreign"
            if case == "post_cas_not_draft":
                pr["isDraft"] = False
            if case == "post_cas_base":
                pr["lastMergeTargetCommit"]["commitId"] = target_head

        def simulate_post_cas_refs(self, pr, case, read_kind):
            if case == "post_cas_source_moved" and read_kind == "list" and state["post_cas_list_reads"] == 1:
                state["refs"][source] = "7" * 40
                pr["lastMergeSourceCommit"]["commitId"] = state["refs"][source]
            if case == "post_cas_base_ref_moved" and read_kind == "list" and state["post_cas_list_reads"] == 1:
                state["refs"][main] = target_head

        def simulate_post_cas_readback(self, pr, case, read_kind):
            if case in ("post_cas_stale_list", "post_cas_stale_detail", "post_cas_stale_forever"):
                stale = case == "post_cas_stale_forever"
                stale = stale or (case == "post_cas_stale_list" and read_kind == "list" and state["post_cas_list_reads"] == 1)
                stale = stale or (case == "post_cas_stale_detail" and read_kind == "detail" and state["post_cas_detail_reads"] == 1)
                if stale:
                    state["stale_responses"] += 1
                    pr["lastMergeSourceCommit"]["commitId"] = state["previous"]
            if case == "post_cas_unrelated_head":
                pr["lastMergeSourceCommit"]["commitId"] = "9" * 40

        def simulate_detail_read(self, pr, case):
            state["details"] += 1
            if case == "edited_title" or (case == "late_title" and state["details"] == 2):
                pr["title"] = "[synthetic human edit] " + pr["title"]
            if case == "missing_title":
                del pr["title"]
            if case == "malformed_description":
                pr["description"] = ["unexpected"]
            if case == "changed_pr" and state["details"] == 2:
                pr["isDraft"] = False

        def get_changes(self, q, case):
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
            if case == "both":
                rows.append({"changeType": "edit", "item": {"gitObjectType": "blob", "path": "/nested/package.json"}})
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

        def get_item(self, q, case):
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
                "moved_base",
                "edited_title",
                "edited",
                "missing_title",
                "malformed_description",
                "late_title",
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
                if case in {"edited_title", "edited", "missing_title", "malformed_description", "late_title"}:
                    assert result.returncode == 5 and not result.stdout and state["writes"] == 0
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

    # Add then remove a large family. Both proposals share one draft but each
    # replacement must be the full, verified delta against the target base.
    both = lock_after.replace('"version": "1.0.0"', '"version": "1.0.1"')
    expanded = copy.deepcopy(report)
    for name in peers:
        peer = copy.deepcopy(expanded["updates"][0])
        peer["declaration"]["name"] = name
        expanded["updates"].append(peer)
    patch2 = "".join(difflib.unified_diff(
        lock_before.splitlines(keepends=True), both.splitlines(keepends=True),
        "a/nested/package-lock.json", "b/nested/package-lock.json",
    )).encode()
    expanded["files"]["nested/package-lock.json"].update(after=digest(both.encode()), content=both)
    expanded["patch_sha256"] = digest(patch2)
    (root / "expanded").write_text(json.dumps(expanded))
    (root / "patch2").write_bytes(patch2)
    # This prior report needs a custom template for publication. The reverse
    # transition must work without having to reconstruct that template.
    expanded_cmd = [cli, "azure-preview", "--report", "expanded", "--patch", "patch2", "--target", "target"]
    oversized = subprocess.run(expanded_cmd, cwd=root, capture_output=True, text=True, check=False)
    assert oversized.returncode == 5 and "4000" in oversized.stderr, oversized.stderr
    (root / "short").write_text(json.dumps({"title": "{{summary}}", "body": "{{validation}}"}))
    second_preview = json.loads(subprocess.run(
        [*expanded_cmd, "--template", "short"],
        cwd=root, check=True, capture_output=True, text=True,
    ).stdout)
    assert source == second_preview["pull_request"]["sourceRefName"]
    second = "6" * 40
    second_marker = marker.replace(digest(patch), digest(patch2))
    _, second_tree, second_trees = fixture_trees("ok", both)
    main = "refs/heads/main"

    class Refresh(Azure):
        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            q = urllib.parse.parse_qs(url.query)
            if url.path.endswith("/iterations"):
                current = head if state["case"] == "old_ci" else state["refs"][source]
                return self.reply({"value": [{"id": 2, "sourceRefCommit": {"commitId": current}}]})
            if url.path.endswith("/iterations/2/statuses"):
                return self.reply({"value": [{"id": 9, "context": {"name": "CI"},
                                              "iterationId": 2, "state": "failed"}]})
            if url.path.endswith("/commits/" + second):
                return self.reply({"commitId": second, "parents": [base],
                                   "comment": second_marker, "treeId": second_tree})
            if url.path.endswith("/commits/" + second + "/changes"):
                return self.get_changes(q, "ok")
            if "/trees/" in url.path and url.path.split("/")[-1] in second_trees:
                return self.reply(second_trees[url.path.split("/")[-1]])
            if url.path.endswith("/items") and q["versionDescriptor.version"] == [second]:
                return self.get_replacement_item(q["path"][0])
            return super().do_GET()

        def get_replacement_item(self, path):
            content = manifest if path.endswith("package.json") else both
            if state["case"] in ("broken_stage", "pause"):
                content = "broken"
            return self.reply({"path": path, "gitObjectType": "blob", "content": content})

        def do_POST(self):
            assert "Authorization" not in self.headers
            url = urllib.parse.urlsplit(self.path)
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            state["writes"] += 1
            if url.path.endswith("/pushes"):
                return self.stage(request)
            assert url.path.endswith("/refs") and len(request) == 1
            update = request[0]
            ref = update["name"]
            if ref == source:
                return self.promote(update)
            assert ref.startswith("refs/heads/upkeep/staging/") and ref not in state["refs"]
            assert update["oldObjectId"] == "0" * 40 and update["newObjectId"] == base
            state["refs"][ref] = base
            return self.reply({"count": 1, "value": [{**update, "success": True, "updateStatus": "succeeded"}]})

        def stage(self, request):
            ref = request["refUpdates"][0]["name"]
            assert ref.startswith("refs/heads/upkeep/staging/")
            assert request["refUpdates"] == [{"name": ref, "oldObjectId": base}]
            assert state["refs"][ref] == base
            commit, = request["commits"]
            assert commit["comment"] == (second_marker if state["next"] == second else marker)
            edit, = commit["changes"]
            assert edit["item"]["path"] == "/nested/package-lock.json"
            assert edit["newContent"]["content"] == (both if state["next"] == second else lock_after)
            state["refs"][ref] = state["next"]
            if state["case"] == "interrupted":
                return self.send_error(500)
            return self.reply({})

        def promote(self, update):
            if state["case"] == "race":
                state["refs"][source] = "7" * 40
            if update["oldObjectId"] != state["refs"][source]:
                return self.send_error(409)
            assert update["newObjectId"] == state["next"]
            state["previous"] = update["oldObjectId"]
            state["refs"][source] = state["next"]
            state["promoted"] = True
            state["post_cas_list_reads"] = 0
            state["post_cas_detail_reads"] = 0
            if state["case"] == "lost_response":
                return self.send_error(500)
            return self.reply({"count": 1, "value": [{**update, "success": True, "updateStatus": "succeeded"}]})

    def run_refresh(reverse=False, expected=None):
        previous, new = ("report", "patch"), ("expanded", "patch2")
        if reverse:
            previous, new = new, previous
        return subprocess.run(
            [cli, "azure-refresh", "--target", "target", "--pull-request-id", "17",
             "--expected-head", expected or (second if reverse else head),
             "--prior-report", previous[0], "--prior-patch", previous[1],
             *([] if reverse else ["--template", "short"]),
             "--report", new[0], "--patch", new[1], "--replay-port", str(server.server_port)],
            cwd=root, env={**os.environ, "UPKEEP_AZURE_BOT_ID": bot,
                           "UPKEEP_AZURE_REPOSITORY_ID": preview["target"]["repository_id"],
                           "UPKEEP_AZURE_TARGET_REF": main},
            capture_output=True, text=True, timeout=15, check=False,
        )

    def reset(case):
        draft = second_preview["pull_request"]
        state.update(case=case, writes=0, details=0, refs={source: head, main: base}, next=second,
                     promoted=False, post_cas_list_reads=0, post_cas_detail_reads=0, stale_responses=0,
                     text={k: draft[k] for k in ("title", "description")})

    def check_replacement(case, reverse=False):
        result = run_refresh(reverse)
        assert result.returncode == 0, (case, result.stderr)
        receipt = json.loads(result.stdout)
        assert receipt["result"] == "refreshed" and receipt["pull_request_id"] == 17
        assert receipt["source_head"] == state["refs"][source] == state["next"]
        ci = receipt["iteration_statuses"]
        if case == "old_ci":
            assert ci is None
        else:
            assert ci["source_commit"] == state["next"] and ci["statuses"][0]["state"] == "failed"
        writes = state["writes"]
        retry = run_refresh(reverse)
        assert retry.returncode == 0 and json.loads(retry.stdout)["result"] == "unchanged"
        assert state["writes"] == writes

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Refresh) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            reset("invalid")
            for invalid in [dict(expanded, update_group="different"),
                            dict(expanded, patch_sha256="0" * 64),
                            dict(expanded, updates=[])]:
                (root / "expanded").write_text(json.dumps(invalid))
                assert run_refresh().returncode != 0 and state["writes"] == 0
            (root / "expanded").write_text(json.dumps(expanded))
            for case in ["foreign", "fork", "abandoned", "edited", "conflicts", "stale_base",
                         "wrong_head", "extra", "digest", "broken_stage", "race"]:
                reset(case)
                if case == "stale_base":
                    state["refs"][main] = target_head
                failure = run_refresh(expected="9" * 40 if case == "wrong_head" else None)
                assert failure.returncode != 0, case
                assert state["refs"][source] == ("7" * 40 if case == "race" else head)
                if case not in ("broken_stage", "race"):
                    assert state["writes"] == 0, case
            reset("pause")
            assert run_refresh().returncode != 0 and state["writes"] == 2
            assert state["refs"][source] == head
            state["case"] = "resume"
            check_replacement("resume")
            assert state["writes"] == 3
            state["previous"] = "8" * 40
            assert run_refresh().returncode != 0 and state["writes"] == 3
            for case in ["ok", "lost_response", "interrupted", "old_ci"]:
                reset(case)
                check_replacement(case)
                assert state["writes"] == 3
            for case in ["post_cas_stale_list", "post_cas_stale_detail", "post_cas_queued"]:
                reset(case)
                check_replacement(case)
                assert state["stale_responses"] == 1, case
                assert state["writes"] == 3, case
            reset("post_cas_stale_forever")
            exhausted = run_refresh()
            assert exhausted.returncode == 5 and "readback remained stale" in exhausted.stderr
            assert state["post_cas_list_reads"] == 5 and state["writes"] == 3
            for case in ["post_cas_conflict", "post_cas_unrelated_head", "post_cas_body", "post_cas_owner",
                         "post_cas_not_draft", "post_cas_base", "post_cas_source_moved",
                         "post_cas_base_ref_moved"]:
                reset(case)
                failed = run_refresh()
                assert failed.returncode == 5, (case, failed.stderr)
                assert state["writes"] == 3, case
                assert state["post_cas_list_reads"] == 1, case
            reset("remove")
            state["refs"][source] = second
            state["next"] = head
            state["text"] = {k: preview["pull_request"][k] for k in ("title", "description")}
            check_replacement("remove", reverse=True)
        finally:
            server.shutdown()
            thread.join()

    # Stable draft metadata, target-relative candidate trees, parent-relative
    # pushes. Each stage extends the current PR head rather than replacing it.
    # Large candidates edit an additional manifest. Shrinking the group must
    # restore its committed bytes, even though the next patch omits the path.
    changed_manifest = manifest.replace("^1.0.0", "^1.0.1")
    both = both.replace("^1.0.0", "^1.0.1")
    patch2 = b"".join("".join(difflib.unified_diff(
        old.splitlines(True), new.splitlines(True), f"a/nested/{name}", f"b/nested/{name}"
    )).encode() for name, old, new in [("package.json", manifest, changed_manifest),
                                      ("package-lock.json", lock_before, both)])
    expanded["files"]["nested/package.json"].update(after=digest(changed_manifest.encode()), content=changed_manifest)
    expanded["files"]["nested/package-lock.json"].update(after=digest(both.encode()), content=both)
    for member in expanded["updates"]:
        member["lockfile_only"] = False
    expanded["patch_sha256"] = digest(patch2)
    (root / "expanded").write_text(json.dumps(expanded))
    (root / "patch2").write_bytes(patch2)
    _, second_tree, second_trees = fixture_trees("ok", both, changed_manifest)
    target = json.loads((root / "target").read_text())
    target["refreshable_groups"] = True
    (root / "target").write_text(json.dumps(target))
    small, large = [json.loads(subprocess.check_output(args, cwd=root)) for args in (cmd, expanded_cmd)]
    assert small["pull_request"] == large["pull_request"]
    assert small["pull_request"]["sourceRefName"] == source
    assert "latest source commit" in small["pull_request"]["description"]
    assert "121 updates" in large["commit_message"] and digest(patch2) in large["commit_message"]
    assert digest(patch) in small["commit_message"]
    assert subprocess.run([*expanded_cmd, "--template", "short"], cwd=root, capture_output=True).returncode == 5
    third, fourth = "7" * 40, "8" * 40
    versions = {head: small, second: large, third: small, fourth: large}
    parents = {head: base, second: head, third: second, fourth: third}

    class Append(Refresh):
        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            q = urllib.parse.parse_qs(url.query)
            tip = url.path.rsplit("/", 1)[-1]
            if url.path.endswith("/pushes"):
                return self.history(q)
            if "/commits/" in url.path and tip in versions:
                return self.group_commit(tip)
            if url.path.endswith("/items") and q["versionDescriptor.version"][0] in versions:
                return self.group_item(q["versionDescriptor.version"][0], q["path"][0])
            if url.path.endswith("/changes"):
                return self.get_changes(q, "ok" if url.path.endswith(f"/{head}/changes") else "both")
            return super().do_GET()

        def get_pull_requests(self, path, q, case):
            q.setdefault("$top", ["101"])
            return super().get_pull_requests(path, q, case)

        def group_item(self, tip, path):
            body = lock_after if versions[tip] is small else both
            if path.endswith("package.json"):
                body = manifest if versions[tip] is small else changed_manifest
            if state["case"] == "paused" and tip == second:
                body = "unexpected"
            return self.reply({"path": path, "gitObjectType": "blob", "content": body})

        def group_commit(self, tip):
            tree_id = fixture_trees("ok")[1] if versions[tip] is small else second_tree
            prior = parents[tip]
            if state["case"] == "non_fast_forward" and tip == second:
                prior = base
            text = versions[tip]["commit_message"]
            if state["case"] == "foreign_parent" and tip == head:
                text = marker
            self.reply({"commitId": tip, "parents": [prior], "treeId": tree_id, "comment": text,
                        "push": {"pushedBy": {"id": bot}}})

        def history(self, query):
            ref = query["searchCriteria.refName"][0]
            current = state["refs"][ref]
            rows = []
            while current in parents:
                owner = "foreign" if state["case"] == "manual" and current == head else bot
                rows.append({"pushedBy": {"id": owner},
                             "refUpdates": [{"name": ref, "oldObjectId": parents[current], "newObjectId": current}]})
                current = parents[current]
            self.reply({"value": rows[:int(query["$top"][0])]})

        def do_POST(self):
            assert "Authorization" not in self.headers
            url = urllib.parse.urlsplit(self.path)
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            state["writes"] += 1
            if url.path.endswith("/pushes"):
                return self.stage(request)
            assert url.path.endswith("/refs") and len(request) == 1
            update, = request
            ref = update["name"]
            if ref == source:
                assert update["oldObjectId"] == parents[update["newObjectId"]]
                return self.promote(update)
            assert ref.startswith("refs/heads/upkeep/staging/") and ref not in state["refs"]
            assert update["oldObjectId"] == "0" * 40 and update["newObjectId"] == state["refs"][source]
            state["refs"][ref] = update["newObjectId"]
            return self.reply({"count": 1, "value": [{**update, "success": True, "updateStatus": "succeeded"}]})

        def stage(self, request):
            current = state["next"]
            ref = request["refUpdates"][0]["name"]
            assert ref.startswith("refs/heads/upkeep/staging/")
            assert request["refUpdates"] == [{"name": ref, "oldObjectId": parents[current]}]
            assert state["refs"][ref] == parents[current]
            commit, = request["commits"]
            assert commit["comment"] == versions[current]["commit_message"]
            narrow = versions[current] is small
            assert {edit["item"]["path"]: edit["newContent"]["content"] for edit in commit["changes"]} == {
                "/nested/package-lock.json": lock_after if narrow else both,
                "/nested/package.json": manifest if narrow else changed_manifest,
            }
            state["refs"][ref] = current
            if state["case"] == "edited_after_stage":
                state["text"]["title"] = "Reviewer's new title"
            if state["case"] == "lost_push":
                return self.send_error(500)
            return self.reply({})

    def append_command(expected, reverse=False, publish=False):
        prior, new = ("report", "patch"), ("expanded", "patch2")
        if reverse:
            prior, new = new, prior
        operation = ["azure-refresh", "--pull-request-id", "17", "--expected-head", expected,
                     "--prior-report", prior[0], "--prior-patch", prior[1]]
        if publish:
            operation = ["azure-publish"]
        return subprocess.run(
            [cli, *operation, "--target", "target", "--report", new[0], "--patch", new[1],
             "--replay-port", str(server.server_port)],
            cwd=root, env={**os.environ, "UPKEEP_AZURE_BOT_ID": bot,
                           "UPKEEP_AZURE_REPOSITORY_ID": preview["target"]["repository_id"],
                           "UPKEEP_AZURE_TARGET_REF": main},
            capture_output=True, text=True, timeout=30, check=False,
        )

    def fresh(case):
        reset(case)
        state["text"] = {key: small["pull_request"][key] for key in ("title", "description")}

    def append_and_retry(tip, reverse=False):
        prior = parents[tip]
        state["next"] = tip
        added = append_command(prior, reverse)
        assert added.returncode == 0, (state["case"], added.stderr)
        receipt = json.loads(added.stdout)
        assert receipt["result"] == "refreshed" and receipt["pull_request_id"] == 17
        assert receipt["source_head"] == tip and receipt["previous_head"] == prior
        assert receipt["iteration_statuses"]["source_commit"] == tip
        assert receipt["iteration_statuses"]["statuses"][0]["state"] == "failed"
        writes = state["writes"]
        for publish in (False, True):
            retry = append_command(prior, reverse, publish)
            assert retry.returncode == 0, retry.stderr
            assert json.loads(retry.stdout)["result"] == "unchanged" and state["writes"] == writes

    def append_failures():
        for case in ["edited", "manual", "abandoned", "conflicts", "stale_base", "non_fast_forward",
                     "edited_after_stage", "race"]:
            fresh(case)
            if case == "stale_base":
                state["refs"][main] = target_head
            failed = append_command(head)
            assert failed.returncode != 0, case
            assert state["refs"][source] == ("7" * 40 if case == "race" else head)
            assert state["writes"] == {"race": 3, "non_fast_forward": 2, "edited_after_stage": 2}.get(case, 0)
        fresh("paused")
        assert append_command(head).returncode == 5 and state["writes"] == 2
        state["case"] = "resume"
        append_and_retry(second)
        assert state["writes"] == 3

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Append) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            append_failures()
            fresh("lost_push")
            append_and_retry(second)
            for case in ("foreign_parent", "manual"):
                state["case"] = case
                assert append_command(second, True).returncode != 0 and state["writes"] == 3
            state["case"] = "lost_response"
            append_and_retry(third, True)
            assert append_command(head).returncode != 0 and state["writes"] == 6
            state["case"] = "ok"
            append_and_retry(fourth)
            assert state["writes"] == 9
        finally:
            server.shutdown()
            thread.join()

print("Azure active receipt and draft refresh replay passed")
