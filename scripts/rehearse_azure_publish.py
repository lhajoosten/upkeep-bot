"""Exercise Azure publication against an in-memory service using the actual delivery image."""

from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.server
import json
import os
import subprocess
import threading
import urllib.parse


def publish(image, directory, repo, target, draft, patch):
    bot = "2b311f22-6cf8-409a-8668-680d1e81d3cd"
    base = draft["expected_base"]
    source = draft["pull_request"]["sourceRefName"]
    head = "3" * 40
    state = {"branch": None, "pr": None, "marker": None, "actor": bot, "writes": []}
    requests = []
    uncertain_writes = False
    competing_marker = None
    pr_creator = bot
    creation_barrier = None
    creation_lock = threading.Lock()
    report = json.loads((directory / "prepared.json").read_text())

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
                assert q["versionDescriptor.version"] == [base]
                name = q["path"][0]
                return self.reply({"path": name, "gitObjectType": "blob", "content": (repo / name[1:]).read_text()})
            if url.path.endswith("/refs"):
                name = "refs/" + q["filter"][0]
                oid = base if name == "refs/heads/main" else state["branch"]
                rows = [{"name": name, "objectId": oid,"creator":{"id": bot}}] if oid else []
            elif url.path.endswith("/pullrequests/17"):
                return self.reply(state["pr"] if state["pr"] else {}, 200 if state["pr"] else 404)
            elif url.path.endswith("/pullrequests"):
                # Azure list responses can truncate descriptions; only the single-PR GET is authoritative.
                rows = [{**state["pr"], "description": "truncated"}] if state["pr"] else []
            elif url.path.endswith("/pushes"):
                rows = [{"pushedBy": {"id": state["actor"]}, "refUpdates": [{"name":source,"newObjectId":head}]}]
            elif url.path.endswith("/commits/" + head):
                return self.reply({"commitId":head,"parents":[base],"comment":state["marker"]})
            else:
                return self.reply({}, 404)
            self.reply({"count":len(rows),"value":rows})

        def do_POST(self):
            requests.append("POST")
            assert "Authorization" not in self.headers
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            path = urllib.parse.urlsplit(self.path).path
            if path.endswith("/refs"):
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
            if path.endswith("/pushes"):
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
            if path.endswith("/pullrequests"):
                assert body == draft["pull_request"]
                if creation_barrier:
                    creation_barrier.wait(timeout=10)
                with creation_lock:
                    if state["pr"] is not None:
                        return self.reply({}, 409)
                    if not uncertain_writes and state["writes"] == ["reserve","push"]:
                        state["writes"].append("interrupted")
                        return self.reply({}, 503)
                    state["pr"] = {**body, "createdBy": {"id": pr_creator}, "pullRequestId": 17, "status": "active"}
                    state["writes"].append("pr")
                    if uncertain_writes:
                        return self.reply({}, 503)
                    return self.reply(state["pr"], 201)
            self.reply({},404)

        def log_message(self, *args):
            pass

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
            def invoke(*extra):
                return subprocess.run([*args, *extra], env=env, capture_output=True,text=True)
            settings = json.loads(target.read_text())
            settings.pop("rollout", None)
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
            template = directory / "oversized-template.json"
            template.write_text(json.dumps({"title": "Update", "body": "😀" * 2001}))
            template.chmod(0o644)
            oversized = invoke("--template", "/evidence/oversized-template.json")
            assert oversized.returncode == 5 and "shorter --template" in oversized.stderr, oversized.stderr
            assert state["writes"] == []
            interrupted = invoke()
            assert interrupted.returncode == 5 and "503" in interrupted.stderr, interrupted.stderr
            for expected in ("created","unchanged"):
                result=invoke()
                assert result.returncode==0,result.stderr
                assert json.loads(result.stdout)["result"]==expected
            original_description = state["pr"]["description"]
            state["pr"]["description"] = "Older ordinary update description"
            stale = invoke()
            if report.get("security") is not None:
                assert stale.returncode == 5 and "description or ownership differs" in stale.stderr, stale.stderr
            else:
                assert stale.returncode == 0, stale.stderr
                assert json.loads(stale.stdout)["result"] == "unchanged"
            assert state["writes"] == ["reserve", "push", "interrupted", "pr"]
            state["pr"]["description"] = original_description
            state["actor"]="44444444-4444-4444-8444-444444444444"
            foreign=invoke()
            assert foreign.returncode==5 and "outside the verified update" in foreign.stderr,foreign.stderr
            assert state["writes"]==["reserve","push","interrupted","pr"]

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
        finally:
            server.shutdown()
            thread.join()


def smoke(image, root):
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
    assert "Post-scan unresolved findings: 21." in description and "omitted." in description
    assert "TEST&#45;1" in description and "3" * 64 in description
    assert draft["files"]==sorted(files)
    publish(image,bundle,repo,target,draft,patch)


if __name__ == "__main__":
    import argparse
    import tempfile
    from pathlib import Path
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temporary:
        smoke(args.image, Path(temporary))
    print("Azure container publication and recovery passed.")
