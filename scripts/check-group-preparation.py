"""Rehearse atomic grouped updates with a local uv image and synthetic offline wheels."""

import argparse
import json
import http.server
import threading
import time
import urllib.parse
import os
from pathlib import Path
import subprocess
import tempfile
from zipfile import ZipFile


def run(*args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, text=True, **kwargs).stdout


def wheel(index, name, version):
    package = index / name
    package.mkdir(exist_ok=True)
    filename = f"{name}-{version}-py3-none-any.whl"
    with ZipFile(package / filename, "w") as archive:
        metadata = f"{name}-{version}.dist-info"
        archive.writestr(f"{metadata}/METADATA", f"Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n")
        archive.writestr(f"{metadata}/WHEEL", "Wheel-Version: 1.0\nGenerator: upkeep-test\nRoot-Is-Purelib: true\nTag: py3-none-any\n")
        archive.writestr(f"{metadata}/RECORD", "")
    with (package / "index.html").open("a") as page:
        page.write(f'<a href="{filename}">{filename}</a>\n')


def check_read_retries(command, repo, env, requests, errors):
    requests.clear()
    errors.extend([(429, ["1"]), (502, [])])
    start = time.monotonic()
    observed = json.loads(run(*command, cwd=repo, env=env))["observation"]
    assert time.monotonic() - start >= 1
    assert observed["active_pull_request"] == 17
    assert requests[0] == requests[1] == requests[2] and requests[0][2] is None
    for status, headers, attempts in [
        (503, [], 3), (504, ["0"], 3), (429, ["60"], 1), (429, ["invalid"], 1),
        (429, ["0", "60"], 1), (401, [], 1), (403, [], 1),
    ]:
        requests.clear()
        errors.extend([(status, headers)] * attempts)
        failed = subprocess.run(command, cwd=repo, env=env, capture_output=True, text=True, timeout=10)
        assert failed.returncode == 5 and f"HTTP {status}" in failed.stderr, failed.stderr
        assert not errors and len(requests) == attempts, requests


def inspect_azure(delivery, target, source, base, repo):
    errors = []
    requests = []
    prefix = "/{organization}/{project_id}/_apis/git/repositories/{repository_id}/".format(**target)

    class Azure(http.server.BaseHTTPRequestHandler):
        head = base
        source_head = "a" * 40
        iteration_head = "a" * 40
        continuation = False
        move_on_status = False
        status_iteration = 2
        fork = False

        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            query = urllib.parse.parse_qs(url.query)
            requests.append((url.path, query, self.headers.get("Authorization")))
            if errors:
                status, delays = errors.pop(0)
                self.send_response(status)
                for delay in delays:
                    self.send_header("Retry-After", delay)
                self.end_headers()
                return
            data = self.lookup(url.path, query)
            if data is None:
                return
            body = json.dumps(data).encode()
            self.send_response(200)
            if Azure.continuation and url.path == prefix + "pullrequests/17/iterations":
                self.send_header("x-ms-continuationtoken", "more")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def lookup(self, path, query):
            if path == prefix + "refs":
                name = "refs/" + query["filter"][0]
                data = {"value": [{"name": name, "objectId": self.head if name == "refs/heads/main" else Azure.source_head}]}
            elif path == prefix + "pullrequests":
                if any(query.get(key) != [value] for key, value in (
                    ("searchCriteria.sourceRefName", source),
                    ("searchCriteria.targetRefName", "refs/heads/main"),
                    ("searchCriteria.status", "active"),
                )):
                    self.send_error(400)
                    return
                data = {"value": [self.pull_request()]}
            elif path == prefix + "pullrequests/17":
                data = self.pull_request()
            elif path == prefix + "pullrequests/17/iterations":
                data = {"value": [{"id": 1, "sourceRefCommit": {"commitId": "b" * 40}},
                                  {"id": 2, "sourceRefCommit": {"commitId": Azure.iteration_head}}]}
            elif path == prefix + "pullrequests/17/iterations/2/statuses":
                return self.statuses()
            else:
                self.send_error(404)
                return
            return data

        def pull_request(self):
            pr = {"pullRequestId": 17, "sourceRefName": source, "targetRefName": "refs/heads/main", "status": "active"}
            if Azure.fork:
                pr["forkSource"] = {"repository": {"id": "foreign"}}
            return pr

        def statuses(self):
            data = {"value": [{"id": 3, "context": {"name": "future"}, "state": "newState"},
                              {"id": 1, "context": {"name": "build", "genre": "CI"}, "state": "failed"},
                              {"id": 2, "context": {"name": "test"}, "state": "pending"}]}
            for status in data["value"]:
                if Azure.status_iteration is not None:
                    status["iterationId"] = Azure.status_iteration
            if Azure.move_on_status:
                Azure.source_head = "c" * 40
            return data

        def log_message(self, *args):
            pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Azure) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            command = [*delivery, "--inspect", "--replay-port", str(server.server_port)]
            env = dict(os.environ, UPKEEP_AZURE_TOKEN="fixture-must-stay-local")
            observed = json.loads(run(*command, cwd=repo, env=env))["observation"]
            assert observed["base_head"] == base and observed["source_head"] == "a" * 40
            assert observed["active_pull_request"] == 17
            evidence = observed["iteration_statuses"]
            assert evidence["iteration"] == 2 and evidence["source_commit"] == "a" * 40
            assert [status["state"] for status in evidence["statuses"]] == ["failed", "pending", "unknown"]
            assert all(auth is None and query["api-version"] == ["7.1"] for _,query,auth in requests)
            check_read_retries(command, repo, env, requests, errors)
            for bad_iteration in (1, None):
                Azure.status_iteration = bad_iteration
                invalid = subprocess.run(command, cwd=repo, env=env, capture_output=True, text=True)
                assert invalid.returncode == 5 and "invalid Azure iteration status" in invalid.stderr
            Azure.status_iteration = 2
            Azure.fork = True
            assert json.loads(run(*command, cwd=repo, env=env))["observation"]["iteration_statuses"] is None
            Azure.fork = False
            Azure.iteration_head = "b" * 40
            assert json.loads(run(*command, cwd=repo, env=env))["observation"]["iteration_statuses"] is None
            Azure.iteration_head = "a" * 40
            Azure.move_on_status = True
            assert json.loads(run(*command, cwd=repo, env=env))["observation"]["iteration_statuses"] is None
            Azure.move_on_status = False
            Azure.source_head = "a" * 40
            Azure.continuation = True
            paginated = subprocess.run(command, cwd=repo, env=env, capture_output=True, text=True)
            assert paginated.returncode == 5 and "paginated" in paginated.stderr
            Azure.continuation = False
            Azure.head = "f" * 40
            requests.clear()
            changed = subprocess.run(command, cwd=repo, env=env, capture_output=True, text=True)
            assert changed.returncode == 5 and "base advanced" in changed.stderr
            assert [path for path, _, _ in requests] == [prefix + "refs"]
        finally:
            server.shutdown()
            thread.join()


def group_plan(cli, repo, config, catalog, expected=0):
    command = [cli, "plan", "--stdin", "--config", config, "--format", "json",
               "--as-of", "2025-01-01T00:00:00Z"]
    result = subprocess.run(command, cwd=repo, input=json.dumps(catalog),
                            capture_output=True, text=True, timeout=30)
    assert result.returncode == expected, result.stderr
    plan = json.loads(result.stdout)
    assert plan["complete"] == (expected == 0)
    return plan


def check_ungrouped(cli, repo, catalog, paths, prepare):
    config, plan_path, patch = paths
    disabled = "managers: []\nupdates: {groups: {tools: {ecosystem: python, packages: ['*']}}}"
    for settings, expected in [("", 3), ("updates: {groups: {}}", 3), (disabled, 0)]:
        config.write_text(f"version: 1\n{settings}\n")
        plan = group_plan(cli, repo, config, catalog)
        proposals = [e for e in plan["entries"] if e.get("policy") == "propose"]
        assert len(proposals) == expected
        assert all(not e["matched_groups"] for e in proposals)
        plan_path.write_text(json.dumps(plan))
        expect_blocked(prepare, repo, patch, "selected change missing")


def check_group_matrix(cli, repo, catalog, resolver, root):
    image, cache = resolver
    config = root / "matrix.yaml"
    plan_path = root / "matrix.json"
    patch = root / "matrix.patch"
    prepare = [cli, "prepare", "--config", config, "--plan", plan_path,
               "--update-group", "tools", "--resolver-image", image,
               "--resolver-cache", cache, "--output", patch, "--report"]
    check_ungrouped(cli, repo, catalog, (config, plan_path, patch), prepare)
    scoped = """version: 1
managers: [python]
updates:
  groups:
    tools:
      ecosystem: python
      packages: ['w*']
      exclude: [wrench]
      manifests: ['b/*']
"""
    config.write_text(scoped + "    overlap: {ecosystem: python, packages: [widget]}\n")
    ambiguous = group_plan(cli, repo, config, catalog, expected=4)
    assert any(e["matched_groups"] == ["overlap", "tools"] for e in ambiguous["entries"])
    plan_path.write_text(json.dumps(ambiguous))
    expect_blocked(prepare, repo, patch, "complete plan")

    config.write_text(scoped)
    selected = group_plan(cli, repo, config, catalog)
    proposals = [e for e in selected["entries"] if e.get("policy") == "propose"]
    assert [(e["declaration"]["manifest"], e["declaration"]["name"], e["matched_groups"])
            for e in proposals] == [
        ("a/pyproject.toml", "widget", []),
        ("b/pyproject.toml", "widget", ["tools"]),
        ("b/pyproject.toml", "wrench", []),
    ]
    plan_path.write_text(json.dumps(selected))
    config.write_text(scoped.replace("exclude: [wrench]", "exclude: []"))
    expect_blocked(prepare, repo, patch, "configuration changed")
    config.write_text(scoped)
    # The cache still lacks wrench 1.0.1. Only the scoped lockfile update can succeed.
    report = json.loads(run(*prepare, cwd=repo))
    assert report["update_group"] == "tools" and len(report["updates"]) == 1
    assert report["updates"][0]["lockfile_only"]
    assert set(report["files"]) == {"b/pyproject.toml", "b/uv.lock"}
    run("git", "apply", "--check", patch, cwd=repo)
    assert run("git", "apply", "--numstat", patch, cwd=repo).strip().split("\t")[2:] == ["b/uv.lock"]
    assert not run("git", "status", "--porcelain", cwd=repo)


def expect_blocked(command, repo, patch, reason):
    result = subprocess.run(command, cwd=repo, capture_output=True, text=True, timeout=30)
    assert result.returncode == 5 and reason in result.stderr, result.stderr
    assert not result.stdout and not patch.exists()


def check_group_rollout(delivery, target, repo, path, branch):
    for rollout, reason in [
        ({"mode": "report_only"}, "report_only"),
        ({"mode": "publish", "groups": []}, "group_excluded"),
        ({"mode": "publish", "groups": ["other"]}, "group_excluded"),
        ({"mode": "publish", "groups": ["tools"], "ecosystems": ["npm"]}, "ecosystem_excluded"),
        ({"mode": "publish", "groups": ["tools"], "ecosystems": ["python"]}, None),
    ]:
        path.write_text(json.dumps({**target, "rollout": rollout}))
        preview = json.loads(run(*delivery, cwd=repo))
        assert preview["pull_request"]["sourceRefName"] == branch
        assert preview["mode"] == "dry_run" and preview["reason"] == reason
        assert preview["publication"] == ("deferred" if reason else "eligible")
    path.write_text(json.dumps(target))


def rehearse(cli, image, root, delivery_image=None):
    cache = root / "cache"
    index = cache / "index"
    index.mkdir(parents=True)
    packages = ("widget", "wrench")
    for name in packages:
        wheel(index, name, "1.0.0")
    wheel(index, "widget", "2.0.0")
    repo = root / "repo"
    repo.mkdir()
    (repo / "upkeep.yaml").write_text("version: 1\nupdates:\n  groups:\n    tools:\n      ecosystem: python\n      packages: ['*']\n")
    for project, requirements in [("a", ["widget==1.0.0"]), ("b", ["widget>=1,<2 ; python_version < '3.12'", "widget==2.0.0 ; python_version >= '3.12'", "wrench==1.0.0"])]:
        work = repo / project
        work.mkdir()
        (work / "pyproject.toml").write_text(
            f'[project]\nname="project-{project}"\nversion="0.1.0"\nrequires-python=">=3.11"\ndependencies={json.dumps(requirements)}\n'
        )
        run("docker", "--host", "unix:///var/run/docker.sock", "run", "--rm", "--network=none", "--pull=never",
            "--user", f"{os.getuid()}:{os.getgid()}", "--cap-drop=ALL", "--read-only", "--tmpfs", "/tmp",
            "--mount", f"type=bind,src={work},dst=/work", "--mount", f"type=bind,src={cache},dst=/seed,readonly",
            "--workdir", "/work", "--entrypoint", "uv", image,
            "lock", "--offline", "--no-build", "--no-python-downloads", "--cache-dir", "/tmp/cache",
            "--default-index", "file:///seed/index")
    run("git", "init", "-q", cwd=repo)
    run("git", "add", ".", cwd=repo)
    run("git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "-c", "commit.gpgsign=false", "commit", "-qm", "seed", cwd=repo)
    catalog = {"pypi": {name: {"info": {"name": name}, "releases": {"01.00.01": [
        {"yanked": False, "upload_time_iso_8601": "2024-01-01T00:00:00Z"}]}} for name in packages}}
    plan = root / "plan.json"
    plan.write_text(run(cli, "plan", "--stdin", "--format", "json", cwd=repo, input=json.dumps(catalog)))
    output = root / "tools.patch"
    prepare = [cli, "prepare", "--plan", plan, "--update-group", "tools", "--resolver-image", image,
               "--resolver-cache", cache, "--output", output]
    wheel(index, "widget", "1.0.1")
    check_group_matrix(cli, repo, catalog, (image, cache), root)
    failed = subprocess.run(prepare, cwd=repo, capture_output=True, text=True)
    assert failed.returncode == 5 and "isolated resolution failed" in failed.stderr, failed.stderr
    assert not output.exists() and not run("git", "status", "--porcelain", cwd=repo)
    wheel(index, "wrench", "1.0.1")
    git_colors = dict(os.environ, GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="color.ui", GIT_CONFIG_VALUE_0="always")
    report_file = root / "prepared.json"
    report_file.write_text(run(*prepare, "--report", cwd=repo, env=git_colors))
    render = [cli, "render-pr", "--patch", output, "--report", report_file]
    preview = json.loads(run(*render, cwd=repo))
    assert preview["title"] == "chore(deps): Update 2 packages in tools"
    assert preview["body"].count("No release notes link in the preparation report") == 3
    assert "The patch matches SHA-256" in preview["body"]
    azure_target = root / "azure-target.json"
    target = {"organization":"fixture","project_id":"00000000-0000-4000-8000-000000000001",
              "repository_id":"00000000-0000-4000-8000-000000000002","branch":"main"}
    azure_target.write_text(json.dumps(target))
    delivery = [cli, "azure-preview", "--report", report_file, "--patch", output, "--target", azure_target]
    request = json.loads(run(*delivery, cwd=repo))
    assert request == json.loads(run(*delivery, cwd=repo))
    assert request["files"] == ["a/pyproject.toml", "a/uv.lock", "b/pyproject.toml", "b/uv.lock"]
    evidence = json.loads(report_file.read_text())
    altered = root / "incorrect-base.json"
    evidence["files"]["b/uv.lock"]["before"] = "0"*64
    altered.write_text(json.dumps(evidence))
    bad_base = subprocess.run([cli,"azure-preview","--report",altered,"--patch",output,"--target",azure_target],
                              cwd=repo, capture_output=True, text=True)
    assert bad_base.returncode == 5 and "committed base" in bad_base.stderr
    assert request["expected_base"] == run("git","rev-parse","HEAD",cwd=repo).strip()
    assert request["pull_request"]["title"] == preview["title"]
    assert request["pull_request"]["description"] == preview["body"]
    assert request["pull_request"]["isDraft"] and request["pull_request"]["targetRefName"] == "refs/heads/main"
    branch = request["pull_request"]["sourceRefName"]
    assert branch.startswith("refs/heads/upkeep/")
    assert request["publication"] == "deferred"
    assert request["reason"] == "report_only"
    check_group_rollout(delivery, target, repo, azure_target, branch)
    inspect_azure(delivery, target, branch, request["expected_base"], repo)
    if delivery_image:
        from rehearse_azure_publish import RehearsalRuntime, RehearsalDelivery, publish
        directory = root / "delivery"
        directory.mkdir()
        patch = directory / "update.patch"
        cmd = [*prepare[:-1], patch, "--delivery-report"]
        (directory / "prepared.json").write_text(run(*cmd,cwd=repo))
        publish(RehearsalRuntime(delivery_image), directory, repo, RehearsalDelivery(azure_target, request, patch))
    target["branch"] = "release/maintenance"
    azure_target.write_text(json.dumps(target))
    assert json.loads(run(*delivery, cwd=repo))["pull_request"]["sourceRefName"] != branch
    template = root / "template.json"
    template.write_text(json.dumps({"title": "deps - {{summary}}", "body": "{{validation}}\n{{updates}}"}))
    assert json.loads(run(*render, "--template", template, cwd=repo))["title"] == "deps - Update dependency group tools"
    template.write_text(json.dumps({"title": "{{unknown}}", "body": "{{updates}}"}))
    invalid = subprocess.run([*render, "--template", template], cwd=repo, capture_output=True, text=True)
    assert invalid.returncode == 5 and "placeholder" in invalid.stderr
    tampered = root / "tampered.patch"
    tampered.write_bytes(output.read_bytes() + b"\n")
    mismatch = subprocess.run([cli, "render-pr", "--patch", tampered, "--report", report_file],
                              cwd=repo, capture_output=True, text=True)
    assert mismatch.returncode == 5 and "do not match" in mismatch.stderr
    assert not run("git", "status", "--porcelain", cwd=repo)
    applied = root / "applied"
    run("git", "clone", "-q", repo, applied)
    run("git", "apply", "--check", output, cwd=applied)
    run("git", "apply", output, cwd=applied)
    assert run("git", "diff", "--name-only", cwd=applied).splitlines() == [
        "a/pyproject.toml", "a/uv.lock", "b/pyproject.toml", "b/uv.lock"]
    assert "widget>=1,<2" in (applied / "b/pyproject.toml").read_text()
    inventory = json.loads(run(cli, "inventory", cwd=applied))
    assert inventory["complete"]
    assert sorted((r["lockfile"], r["name"], r["version"]) for r in inventory["resolved"]) == [
        ("a/uv.lock", "widget", "1.0.1"), ("b/uv.lock", "widget", "1.0.1"), ("b/uv.lock", "widget", "2.0.0"), ("b/uv.lock", "wrench", "1.0.1")]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path)
    parser.add_argument("--resolver-image", required=True, help="local sha256 image ID with uv and UV_DEFAULT_INDEX=file:///seed/index")
    parser.add_argument("--delivery-image", help="locally built Upkeep image for the Azure publication rehearsal")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temporary:
        rehearse(args.cli.resolve(), args.resolver_image, Path(temporary), args.delivery_image)
    print("Grouped resolution, rollback, and patch application passed.")
