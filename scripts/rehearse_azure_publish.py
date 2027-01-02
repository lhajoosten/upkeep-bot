"""Exercise Azure publication against an in-memory service using the actual delivery image."""

from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
import hashlib
import http.server
import json
import os
import subprocess
import threading
import urllib.parse


@dataclass(frozen=True)
class RehearsalRuntime:
    image: str | None
    runtime_cli: str | None = None
    native_cli: str | None = None


@dataclass(frozen=True)
class RehearsalDelivery:
    target: Path
    draft: dict
    patch: Path


def publish(runtime, directory, repo, delivery, focused_ordinary=False):
    image, runtime_cli, native_cli = runtime.image, runtime.runtime_cli, runtime.native_cli
    target, draft, patch = delivery.target, delivery.draft, delivery.patch
    bot = "2b311f22-6cf8-409a-8668-680d1e81d3cd"
    base = draft["expected_base"]
    source = draft["pull_request"]["sourceRefName"]
    head = "3" * 40
    merged = "9" * 40
    target_head = base
    corrupt_merge = False
    overflow = False
    extra_pr = None
    extra_pr_first = False
    extra_commit = None
    merge_after_history = False
    state = {"branch": None, "pr": None, "marker": None, "actor": bot, "writes": []}
    requests = []
    uncertain_writes = False
    competing_marker = None
    pr_creator = bot
    creation_barrier = None
    creation_lock = threading.Lock()
    detail_override = None
    detail_requests = []
    launches = 0
    report = json.loads((directory / "prepared.json").read_text())

    if runtime_cli:
        report["files"] = {"Dockerfile": {"after": report["after"]["dockerfile_sha256"]}}

    class Azure(http.server.BaseHTTPRequestHandler):
        def reply(self, data, status=200):
            body = json.dumps(data).encode()
            self.send_response(status)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            requests.append("GET")
            url = urllib.parse.urlsplit(self.path)
            q = urllib.parse.parse_qs(url.query)
            assert "Authorization" not in self.headers
            if url.path.endswith("/connectionData"):
                if q.get("api-version") != ["7.1-preview.1"]:
                    return self.reply({}, 400)
                return self.reply({"authenticatedUser": {"id": bot}})
            assert q.get("api-version") == ["7.1"]
            if url.path.endswith("/items"):
                return self.item(q)
            if url.path.endswith("/refs"):
                return self.refs(q)
            if url.path.endswith("/pullrequests/17"):
                return self.pull_request_detail(url.path)
            if url.path.endswith("/pullrequests"):
                return self.pull_requests(q)
            if url.path.endswith("/pushes"):
                return self.collection([{
                    "pushedBy": {"id": state["actor"]},
                    "refUpdates": [{"name": source, "newObjectId": state["branch"]}],
                }])
            return self.commit(url.path)

        def commit(self, path):
            if extra_commit and path.endswith("/commits/" + extra_commit["commitId"]):
                return self.reply(extra_commit)
            if path.endswith("/commits/" + head):
                return self.reply({
                    "commitId": head,
                    "parents": [base],
                    "comment": state["marker"],
                    "push": {"pushedBy": {"id": state["actor"]}},
                })
            self.reply({}, 404)

        def item(self, q):
            revision, = q["versionDescriptor.version"]
            assert revision in (base, merged)
            name = q["path"][0]
            if revision == merged:
                content = "conflict resolution" if corrupt_merge else report["files"][name[1:]]["content"]
            else:
                content = (repo / name[1:]).read_text()
            self.reply({"path": name, "gitObjectType": "blob", "content": content})

        def collection(self, rows):
            self.reply({"count": len(rows), "value": rows})

        def refs(self, q):
            name = "refs/" + q["filter"][0]
            oid = target_head if name == "refs/heads/main" else state["branch"]
            self.collection([{"name": name, "objectId": oid, "creator": {"id": bot}}] if oid else [])

        def pull_request_detail(self, path):
            detail_requests.append(path)
            detail = detail_override if detail_override is not None else state["pr"]
            self.reply(detail if detail is not None else {}, 200 if state["pr"] else 404)

        def pull_requests(self, q):
            rows = [state["pr"]] if state["pr"] else []
            if q["searchCriteria.status"] == ["active"]:
                rows = [row for row in [state["pr"], extra_pr] if row and row["status"] == "active"]
            if q["searchCriteria.status"] == ["all"]:
                assert q["$top"] == ["101"]
                rows = self.history(rows)
            # List responses can truncate descriptions. Only the detail has the full text.
            self.collection([{**row, "description": "truncated"} for row in rows])

        def history(self, rows):
            nonlocal target_head, merge_after_history
            if extra_pr:
                rows.insert(0 if extra_pr_first else len(rows), extra_pr)
            if merge_after_history:
                rows = [dict(row) for row in rows]
                merge_after_history = False
                target_head = merged
                state.update(branch=None)
                state["pr"]["status"] = "completed"
            if overflow:
                rows *= 101
            return rows

        def do_POST(self):
            requests.append("POST")
            assert "Authorization" not in self.headers
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            path = urllib.parse.urlsplit(self.path).path
            if path.endswith("/refs"):
                return self.reserve(body)
            if path.endswith("/pushes"):
                return self.push(body)
            if path.endswith("/pullrequests"):
                return self.create_pull_request(body)
            self.reply({}, 404)

        def reserve(self, body):
            assert state["branch"] is None and body == [{"name":source,"oldObjectId":"0"*40,"newObjectId":base}]
            if competing_marker:
                state.update(branch=head, marker=competing_marker)
                state["writes"].append("peer-push")
                return self.reply({}, 409)
            state["branch"]=base
            state["writes"].append("reserve")
            if uncertain_writes:
                return self.reply({}, 503)
            return self.reply({"value":[{"name":source,"newObjectId":base,"success":True}]})

        def push(self, body):
            assert state["branch"] == base and body["refUpdates"] == [{"name":source,"oldObjectId":base}]
            commit, = body["commits"]
            paths = []
            for edit in commit["changes"]:
                name = edit["item"]["path"][1:]
                contents = edit["newContent"]["content"]
                assert hashlib.sha256(contents.encode()).hexdigest() == report["files"][name]["after"]
                paths.append(name)
            assert sorted(paths) == draft["files"]
            state["branch"], state["marker"] = head, commit["comment"]
            state["writes"].append("push")
            if uncertain_writes:
                return self.reply({}, 503)
            return self.reply({"commits":[{"commitId":head}]},201)

        def create_pull_request(self, body):
            assert body == draft["pull_request"]
            if creation_barrier:
                creation_barrier.wait(timeout=10)
            with creation_lock:
                if state["pr"] is not None:
                    return self.reply({}, 409)
                if not uncertain_writes and state["writes"] == ["reserve","push"]:
                    state["writes"].append("interrupted")
                    return self.reply({}, 503)
                state["pr"] = {**body, "createdBy": {"id": pr_creator}, "pullRequestId": 17,
                               "status": "active", "lastMergeSourceCommit": {"commitId": head}}
                state["writes"].append("pr")
                if uncertain_writes:
                    return self.reply({}, 503)
                return self.reply(state["pr"], 201)

        def log_message(self, *args):
            pass

    def invoke(*extra):
        nonlocal launches
        launches += 1
        return subprocess.run([*args, *extra], env=env, capture_output=True, text=True)

    def runtime_publication():
        evidence = directory / "prepared.json"
        saved = evidence.read_bytes()
        evidence.write_bytes(saved.replace(b'"cleared"', b'"altered"', 1))
        stale = invoke()
        assert stale.returncode == 5 and "differs from replayed evidence" in stale.stderr, stale.stderr
        assert requests == [] and state["writes"] == []
        evidence.write_bytes(saved)
        interrupted = invoke()
        assert interrupted.returncode == 5 and "503" in interrupted.stderr, interrupted.stderr
        for expected in ("created", "unchanged"):
            result = invoke()
            assert result.returncode == 0, result.stderr
            assert json.loads(result.stdout)["result"] == expected
        assert state["writes"] == ["reserve", "push", "interrupted", "pr"]
        state["pr"]["description"] = "missing risk notice"
        changed = invoke()
        assert changed.returncode == 5 and "description" in changed.stderr, changed.stderr
        args[1] = "azure-preview"
        altered = invoke("--verify-active", "17")
        assert altered.returncode == 5 and "description" in altered.stderr, altered.stderr
        assert state["writes"] == ["reserve", "push", "interrupted", "pr"]

    def ordinary_publication():
        nonlocal target_head
        target.write_text(json.dumps({**settings, "rollout": {"mode": "publish"}}))
        state.update(branch=head, marker=f"Upkeep dependency update\n\nBase: {base}\nPatch-SHA256: {report['patch_sha256']}")
        state["pr"] = {**draft["pull_request"], "createdBy": {"id": bot}, "pullRequestId": 17,
                       "status": "active", "lastMergeSourceCommit": {"commitId": head}}
        for field in ("title", "description"):
            state["pr"][field] = "Edited ordinary " + field
            edited = invoke()
            assert edited.returncode == 5 and not edited.stdout and not state["writes"], edited.stderr
            state["pr"][field] = draft["pull_request"][field]
        active = invoke()
        assert active.returncode == 0 and json.loads(active.stdout)["result"] == "unchanged", active.stderr
        active_reads = len(detail_requests)
        assert active_reads >= 3
        target_head = merged
        state.update(branch=None)
        state["pr"].update(status="completed", mergeStatus="succeeded",
                           description="Edited ordinary historical description",
                           lastMergeSourceCommit={"commitId": head}, lastMergeCommit={"commitId": merged})
        completed = invoke()
        assert completed.returncode == 0 and json.loads(completed.stdout)["result"] == "completed", completed.stderr
        assert len(detail_requests) == active_reads and state["writes"] == []
        print(f"Focused ordinary publication: {launches} container launches")

    def check_rollout():
        for scope, reason in [(None,"report_only"), ({"mode":"report_only"},"report_only"),
                              ({"mode":"publish","ecosystems":[]},"ecosystem_excluded"),
                              ({"mode":"publish","groups":["unmatched"]},"group_excluded")]:
            candidate = dict(settings)
            if scope is not None:
                candidate["rollout"] = scope
            target.write_text(json.dumps(candidate))
            result = invoke()
            assert result.returncode == 0, result.stderr
            deferred = json.loads(result.stdout)
            assert (deferred["result"], deferred["reason"]) == ("deferred",reason)
            assert deferred["pull_request"] == draft["pull_request"]
            assert state["writes"] == []
        for invalid in [{"mode":"unknown"}, {"mode":"publish","ecosystems":None},
                        {"mode":"publish","ecosystems":["ruby"]}, {"mode":"publish","groups":["bad group"]}]:
            target.write_text(json.dumps({**settings,"rollout":invalid}))
            result = invoke()
            assert result.returncode == 5 and "invalid Azure delivery target" in result.stderr, result.stderr
        scope = {"mode":"publish","ecosystems":sorted({m["declaration"]["ecosystem"] for m in report["updates"]})}
        if report.get("update_group"):
            scope["groups"] = [report["update_group"]]
        target.write_text(json.dumps({**settings,"rollout":scope}))
        env["UPKEEP_AZURE_TARGET_REF"] = "refs/heads/other"
        denied = invoke()
        assert denied.returncode == 5 and "authorize" in denied.stderr, denied.stderr
        env["UPKEEP_AZURE_TARGET_REF"] = "refs/heads/main"
        assert state["writes"] == []
        assert requests == [], requests

    def recover_creation():
        interrupted = invoke()
        assert interrupted.returncode == 5 and "503" in interrupted.stderr, interrupted.stderr
        for expected in ("created", "unchanged"):
            result = invoke()
            assert result.returncode == 0, result.stderr
            receipt = json.loads(result.stdout)
            assert receipt["result"] == expected
            assert receipt["pull_request_id"] == 17 and receipt["source_head"] == head
        assert state["writes"] == ["reserve", "push", "interrupted", "pr"]

    def check_creation():
        template = directory / "oversized-template.json"
        template.write_text(json.dumps({"title": "Update", "body": "😀" * 2001}))
        template.chmod(0o644)
        oversized = invoke("--template", "/evidence/oversized-template.json")
        assert oversized.returncode == 5 and "shorter --template" in oversized.stderr, oversized.stderr
        assert state["writes"] == []
        recover_creation()
        # Azure can return a trailing newline in an otherwise identical marker.
        state["marker"] += "\n"
        current = invoke()
        assert current.returncode == 0 and json.loads(current.stdout)["result"] == "unchanged", current.stderr
        state["marker"] = state["marker"].rstrip()
        return state["pr"]["description"]

    def check_active_pr(original_description):
        nonlocal detail_override
        state["pr"]["description"] = "Older ordinary update description"
        stale = invoke()
        assert stale.returncode == 5 and "description or ownership differs" in stale.stderr, stale.stderr
        assert state["writes"] == ["reserve", "push", "interrupted", "pr"]
        state["pr"]["description"] = original_description
        for field, value in [("pullRequestId", 18), ("sourceRefName", "refs/heads/wrong"),
                             ("targetRefName", "refs/heads/wrong"), ("status", "completed"),
                             ("createdBy", {"id": "other"}), ("description", None),
                             ("title", "Edited by reviewer"), ("title", None), ("isDraft", False),
                             ("lastMergeSourceCommit", {"commitId": "f" * 40})]:
            detail_override = {**state["pr"], field: value}
            refused = invoke()
            assert refused.returncode == 5 and "description or ownership differs" in refused.stderr, (field, refused.stderr)
            assert not refused.stdout and state["writes"] == ["reserve", "push", "interrupted", "pr"]
        detail_override = {}
        malformed = invoke()
        assert malformed.returncode == 5 and "description or ownership differs" in malformed.stderr, malformed.stderr
        assert state["writes"] == ["reserve", "push", "interrupted", "pr"]
        detail_override = None
        state["actor"]="44444444-4444-4444-8444-444444444444"
        foreign=invoke()
        assert foreign.returncode==5 and "outside the verified update" in foreign.stderr,foreign.stderr
        assert state["writes"]==["reserve","push","interrupted","pr"]

    def recover_uncertain_writes():
        nonlocal uncertain_writes, competing_marker
        # Each write takes effect, but the gateway reports a failure to the caller.
        uncertain_writes = True
        state.update(branch=None, pr=None, marker=None, actor=bot, writes=[])
        for _ in range(2):
            recovered = invoke()
            assert recovered.returncode == 0, recovered.stderr
            observed = json.loads(recovered.stdout)
            assert observed["pull_request_id"] == 17 and observed["source_head"] == head
            assert observed["result"] == "unchanged"
        assert state["writes"] == ["reserve", "push", "pr"]

        # A concurrent runner wins the ref reservation and pushes the same candidate.
        uncertain_writes = False
        competing_marker = state["marker"]
        state.update(branch=None, pr=None, marker=None, actor=bot, writes=[])
        concurrent = invoke()
        assert concurrent.returncode == 0, concurrent.stderr
        assert json.loads(concurrent.stdout)["result"] == "created"
        assert state["writes"] == ["peer-push", "pr"]

    def race_pr_creation():
        nonlocal uncertain_writes, pr_creator, creation_barrier
        # A competing PR authored by someone else cannot confirm this write.
        state.update(pr=None, writes=[])
        uncertain_writes = True
        pr_creator = "44444444-4444-4444-8444-444444444444"
        foreign_pr = invoke()
        assert foreign_pr.returncode == 5 and "another identity" in foreign_pr.stderr, foreign_pr.stderr
        assert state["writes"] == ["pr"]

        # Both containers observe the same verified head before either PR exists.
        state.update(pr=None, writes=[])
        pr_creator = bot
        uncertain_writes = False
        creation_barrier = threading.Barrier(2)
        with ThreadPoolExecutor(max_workers=2) as runners:
            attempts = [runners.submit(invoke) for _ in range(2)]
            results = [attempt.result() for attempt in attempts]
        assert all(result.returncode == 0 for result in results), [result.stderr for result in results]
        receipts = [json.loads(result.stdout) for result in results]
        assert sorted(r["result"] for r in receipts) == ["created", "unchanged"]
        assert all(r["pull_request_id"] == 17 and r["source_head"] == head for r in receipts)
        assert state["writes"] == ["pr"]

    def check_completed_pr(original_description):
        nonlocal target_head, detail_override
        # A subsequent run can see the recorded merge after the source ref is deleted.
        target_head = merged
        state.update(branch=None, writes=[])
        state["pr"].update(status="completed", mergeStatus="succeeded",
                           lastMergeSourceCommit={"commitId":head}, lastMergeCommit={"commitId":merged})
        result = invoke()
        assert result.returncode == 0, result.stderr
        receipt = json.loads(result.stdout)
        assert (receipt["result"], receipt["merge_commit"], receipt["pull_request_id"]) == ("completed", merged, 17)
        if report.get("security") is not None:
            for field, value in [("pullRequestId", 18), ("sourceRefName", "refs/heads/wrong"),
                                 ("targetRefName", "refs/heads/wrong"), ("status", "active"),
                                 ("createdBy", {"id": "other"}), ("description", None),
                                 ("description", "Missing advisory evidence")]:
                detail_override = {**state["pr"], field: value}
                refused = invoke()
                assert refused.returncode == 5 and "description or ownership differs" in refused.stderr, (field, refused.stderr)
                assert state["writes"] == []
            detail_override = {}
            malformed = invoke()
            assert malformed.returncode == 5 and "description or ownership differs" in malformed.stderr, malformed.stderr
            assert state["writes"] == []
            detail_override = None
        else:
            detail_count = len(detail_requests)
            state["pr"]["description"] = "Edited ordinary historical description"
            edited = invoke()
            assert edited.returncode == 0 and json.loads(edited.stdout) == receipt, edited.stderr
            assert len(detail_requests) == detail_count
            state["pr"]["description"] = original_description
        target_head = "a" * 40
        later = invoke()
        assert later.returncode == 0 and json.loads(later.stdout) == receipt, later.stderr
        return receipt

    def check_successor(receipt):
        nonlocal extra_commit, extra_pr, extra_pr_first
        import difflib

        next_patch = "".join(line for name in sorted(report["files"]) for line in difflib.unified_diff(
            report["files"][name]["content"].splitlines(True),
            report["files"][name]["content"].replace("1.0.1", "1.0.2").splitlines(True),
            "a/" + name, "b/" + name,
        ))
        successor = "7" * 40
        successor_base = target_head
        successor_marker = f"Upkeep dependency update\n\nBase: {successor_base}\nPatch-SHA256: {hashlib.sha256(next_patch.encode()).hexdigest()}"
        extra_commit = {"commitId": successor, "parents": [successor_base], "comment": successor_marker,
                        "push": {"pushedBy": {"id": bot}}}
        extra_pr = {**state["pr"], "pullRequestId": 18, "status": "active",
                    "lastMergeTargetCommit": {"commitId": successor_base},
                    "lastMergeSourceCommit": {"commitId": successor}}
        state["branch"] = successor
        for extra_pr_first in (False, True):
            newer_active = invoke()
            assert newer_active.returncode == 0 and json.loads(newer_active.stdout) == receipt, newer_active.stderr
            assert state["writes"] == []

        extra_commit["comment"] = successor_marker + "\n"
        for extra_pr_first in (False, True):
            trailing = invoke()
            assert trailing.returncode == 0 and json.loads(trailing.stdout) == receipt, trailing.stderr
            assert state["writes"] == []
        extra_commit["comment"] = successor_marker
        extra_pr["pullRequestId"] = state["pr"]["pullRequestId"]
        for extra_pr_first in (False, True):
            reused_id = invoke()
            assert reused_id.returncode == 5 and "ambiguous Azure PR history" in reused_id.stderr, reused_id.stderr
            assert state["writes"] == []
        extra_pr["pullRequestId"] = 18
        check_invalid_successors(successor, successor_base, successor_marker)

    def check_invalid_successors(successor, successor_base, successor_marker):
        # An active successor needs a matching ref, canonical marker, parent and bot push.
        for mutation in ("missing_ref", "wrong_ref", "foreign_push", "bad_marker", "same_parent", "truncated"):
            state["branch"] = successor
            state["actor"] = bot
            extra_commit.update(parents=[successor_base], comment=successor_marker, commentTruncated=False)
            if mutation == "missing_ref":
                state["branch"] = None
            elif mutation == "wrong_ref":
                state["branch"] = head
            elif mutation == "foreign_push":
                state["actor"] = "44444444-4444-4444-8444-444444444444"
            elif mutation == "bad_marker":
                extra_commit["comment"] = "not an update"
            elif mutation == "same_parent":
                extra_commit.update(parents=[base], comment=successor_marker.replace(successor_base, base))
            else:
                extra_commit["commentTruncated"] = True
            refused = invoke()
            assert refused.returncode == 5, (mutation, refused.stderr)
            assert state["writes"] == []

    def check_duplicate_history():
        nonlocal extra_pr, extra_pr_first
        state["actor"] = bot
        state["branch"] = head
        extra_pr = {**state["pr"], "pullRequestId": 18, "status": "active"}
        for extra_pr_first in (False, True):
            duplicate_active = invoke()
            print("Duplicate same-candidate active PR (active first =", extra_pr_first, "):",
                  duplicate_active.returncode, duplicate_active.stderr.strip())
            assert duplicate_active.returncode == 5 and "ambiguous Azure PR history" in duplicate_active.stderr
            assert state["writes"] == []
        state["pr"]["status"] = "active"
        for extra_pr_first in (False, True):
            duplicate_active = invoke()
            assert duplicate_active.returncode == 5 and "ambiguous Azure PR history" in duplicate_active.stderr
            assert state["writes"] == []
        state["pr"]["status"] = "completed"
        extra_pr["status"] = "completed"
        for extra_pr_first in (False, True):
            duplicate_completed = invoke()
            print("Duplicate completed PR:", duplicate_completed.returncode, duplicate_completed.stderr.strip())
            assert duplicate_completed.returncode == 5 and "ambiguous Azure PR history" in duplicate_completed.stderr
            assert state["writes"] == []

    def check_foreign_history():
        nonlocal extra_pr, extra_pr_first
        extra_pr.update(status="active", createdBy={"id": "44444444-4444-4444-8444-444444444444"})
        for extra_pr_first in (False, True):
            foreign_active = invoke()
            print("Foreign active PR (active first =", extra_pr_first, "):",
                  foreign_active.returncode, foreign_active.stderr.strip())
            assert foreign_active.returncode == 5 and "another identity" in foreign_active.stderr
            assert state["writes"] == []
        extra_pr.update(createdBy={"id": bot}, targetRefName="refs/heads/foreign")
        for extra_pr_first in (False, True):
            foreign_target = invoke()
            assert foreign_target.returncode == 5 and "another identity or target" in foreign_target.stderr
            assert state["writes"] == []
        extra_pr = None

    def check_merge_during_read(receipt):
        nonlocal target_head, merge_after_history
        state["branch"] = None
        state["pr"]["status"] = "active"
        state["branch"] = head
        target_head = base
        merge_after_history = True
        merged_during_read = invoke()
        print("Historically completed during first read:", merged_during_read.returncode,
              merged_during_read.stderr.strip())
        assert merged_during_read.returncode == 5 and "base advanced" in merged_during_read.stderr
        later = invoke()
        assert later.returncode == 0 and json.loads(later.stdout) == receipt, later.stderr
        target_head = "a" * 40

    def check_incomplete_history():
        nonlocal corrupt_merge, overflow
        state["pr"]["status"] = "abandoned"
        abandoned = invoke()
        assert abandoned.returncode == 5 and "abandoned" in abandoned.stderr, abandoned.stderr
        state["pr"]["status"] = "completed"
        original_marker = state["marker"]
        state["marker"] = "another candidate"
        other = invoke()
        assert other.returncode == 5 and "base advanced" in other.stderr, other.stderr
        state["marker"] = None
        incomplete = invoke()
        assert incomplete.returncode == 5 and "completed source evidence" in incomplete.stderr, incomplete.stderr
        state["marker"] = original_marker
        state["pr"]["lastMergeCommit"] = {}
        missing = invoke()
        assert missing.returncode == 5 and "missing Azure merge commit" in missing.stderr, missing.stderr
        state["pr"]["lastMergeCommit"] = {"commitId":merged}
        corrupt_merge = True
        mismatch = invoke()
        assert mismatch.returncode == 5 and "preparation evidence" in mismatch.stderr, mismatch.stderr
        corrupt_merge = False
        state["actor"] = "44444444-4444-4444-8444-444444444444"
        foreign = invoke()
        assert foreign.returncode == 5 and "completed PR evidence" in foreign.stderr, foreign.stderr
        overflow = True
        limited = invoke()
        assert limited.returncode == 5 and "reconciliation limit" in limited.stderr, limited.stderr
        assert state["writes"] == []

    directory.chmod(0o755)
    (directory / "prepared.json").chmod(0o644)
    patch.chmod(0o644)
    with http.server.ThreadingHTTPServer(("127.0.0.1",0),Azure) as server:
        thread=threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            args = ["docker","run","--rm","--network=host","--read-only","--cap-drop","ALL","--security-opt","no-new-privileges",
                    "--env","UPKEEP_AZURE_TOKEN","--env","UPKEEP_AZURE_REPOSITORY_ID","--env","UPKEEP_AZURE_TARGET_REF","--env","UPKEEP_AZURE_BOT_ID",
                    "--mount",f"type=bind,src={target},dst=/workspace/.upkeep/azure.json,readonly",
                    "--mount",f"type=bind,src={directory},dst=/evidence,readonly",image,"azure-publish",
                    "--report","/evidence/prepared.json","--patch","/evidence/update.patch","--replay-port",str(server.server_port)]
            env=dict(os.environ,UPKEEP_AZURE_TOKEN="fixture-token",UPKEEP_AZURE_BOT_ID=bot,
                     UPKEEP_AZURE_REPOSITORY_ID=json.loads(target.read_text())["repository_id"],
                     UPKEEP_AZURE_TARGET_REF="refs/heads/main")
            settings = json.loads(target.read_text())
            settings.pop("rollout", None)
            if runtime_cli:
                args = [runtime_cli, "azure-publish", "--path", repo, "--target", target,
                        "--runtime-evidence", directory, "--report", directory / "prepared.json",
                        "--patch", patch, "--replay-port", str(server.server_port)]
                runtime_publication()
                return
            elif native_cli is not None:
                args = [native_cli, "azure-publish", "--path", repo, "--target", target,
                        "--report", directory / "prepared.json", "--patch", patch,
                        "--replay-port", str(server.server_port)]
                check_rollout()
                recover_creation()
                return
            if focused_ordinary:
                ordinary_publication()
                return
            check_rollout()
            original_description = check_creation()
            check_active_pr(original_description)
            recover_uncertain_writes()
            race_pr_creation()
            receipt = check_completed_pr(original_description)
            check_successor(receipt)
            check_duplicate_history()
            check_foreign_history()
            check_merge_during_read(receipt)
            check_incomplete_history()
            print(f"Full advisory publication: {launches} container launches")
        finally:
            server.shutdown()
            thread.join()


def smoke(image, root, security=True):
    """Run the distribution's Azure entry points with a fixed, two-file receipt."""
    from pathlib import Path
    import difflib

    repo = root / "repo"
    bundle = root / "bundle"
    repo.mkdir()
    bundle.mkdir()
    target = root / "azure.json"
    target.write_text(json.dumps({"organization":"fixture","project_id":"00000000-0000-4000-8000-000000000001",
                                  "repository_id":"00000000-0000-4000-8000-000000000002","branch":"main"}))
    manifest = '{"dependencies":{"widget":"1.0.0"}}\n'
    lock = '{"lockfileVersion":3,"packages":{"":{"dependencies":{"widget":"1.0.0"}},"node_modules/widget":{"version":"1.0.0"}}}\n'
    files = {}
    diff = []
    digest = lambda data: hashlib.sha256(data.encode()).hexdigest()
    for name, before in [("package.json",manifest),("package-lock.json",lock)]:
        after = before.replace("1.0.0","1.0.1")
        (repo / name).write_text(before)
        files[name] = {"before":digest(before),"after":digest(after),"content":after}
        diff.extend(difflib.unified_diff(before.splitlines(True),after.splitlines(True),"a/"+name,"b/"+name))
    patch = bundle / "update.patch"
    patch.write_text("".join(diff))
    report = {"schema_version":1,"base_revision":"b"*40,"resolver_image":"sha256:"+"1"*64,"patch_sha256":digest(patch.read_text()),
              "update_group":None,"files":files,"updates":[{
                  "declaration":{"manifest":"package.json","ecosystem":"npm","name":"widget","group":"dependencies","requirement":"1.0.0","constraint":"1.0.0"},
                  "baseline":"1.0.0","target":"1.0.1","category":"patch","release_notes":None,"lockfile":"package-lock.json","lockfile_only":False}]}
    if security:
        report["security"] = {"scanner_image":"fixture", "planning_report_sha256":"1"*64,
                              "before_sha256":"2"*64, "after_sha256":"3"*64,
                              "checks":[{"package":"widget", "lockfile":"package-lock.json", "baseline":"1.0.0",
                                         "target":"1.0.1", "cleared":["TEST-1"], "remaining":[]}],
                              "unresolved_findings":[{"package":"inner😀", "version":"2.0.0", "lockfile":"package-lock.json",
                                                      "location":"node_modules/inner", "advisory":f"TEST-{i:02}", "severity":"HIGH"}
                                                     for i in range(21)]}
    (bundle / "prepared.json").write_text(json.dumps(report))
    draft=json.loads(subprocess.check_output(["docker","run","--rm","--network=none","--read-only","--cap-drop","ALL",
        "--mount",f"type=bind,src={bundle},dst=/evidence,readonly",
        "--mount",f"type=bind,src={target},dst=/workspace/.upkeep/azure.json,readonly",
        image,"azure-preview","--report","/evidence/prepared.json","--patch","/evidence/update.patch"],text=True))
    description = draft["pull_request"]["description"]
    assert len(description.encode("utf-16-le")) // 2 <= 4000
    if security:
        assert "Post-scan unresolved findings: 21." in description and "omitted." in description
        assert "TEST&#45;1" in description and "3" * 64 in description
    assert draft["files"]==sorted(files)
    publish(RehearsalRuntime(image), bundle, repo, RehearsalDelivery(target, draft, patch), focused_ordinary=not security)


if __name__ == "__main__":
    import argparse
    import tempfile
    from pathlib import Path
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temporary:
        advisory = Path(temporary) / "advisory"
        ordinary = Path(temporary) / "ordinary"
        advisory.mkdir()
        ordinary.mkdir()
        smoke(args.image, advisory)
        smoke(args.image, ordinary, security=False)
    print("Azure container publication and recovery passed.")
