"""Resolve two independent npm groups against one interleaved manifest.

Run python3 scripts/check-mixed-groups.py /path/to/upkeep "$(docker image inspect -f '{{.Id}}' node:24-bookworm-slim)".
Requires Python 3, Git, npm and a local Docker daemon with a Node 24 image.
All packages are synthetic and served on loopback. npm lifecycle scripts are off.
"""

import base64
import gzip
import hashlib
import http.server
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading


FRONTEND = [f"component-{i:02}" for i in range(0, 60, 2)]
BACKEND = [f"component-{i:02}" for i in range(1, 60, 2)]
NAMES = sorted(FRONTEND + BACKEND)
GROUPS = {"frontend": FRONTEND, "backend": BACKEND}


def plan(cli, root, names, grouping, expected_code):
    groups, exclude = grouping
    manifest = {"dependencies": dict.fromkeys(names, "1.0.0")}
    (root / "package.json").write_text(json.dumps(manifest), encoding="utf-8")
    config = ["version: 1"]
    if groups:
        config.append("updates:\n  groups:")
    for group, members in groups.items():
        config.append(f"    {group}:\n      ecosystem: npm\n      packages: {json.dumps(members)}")
        if group in exclude:
            config.append(f"      exclude: {json.dumps(exclude[group])}")
    (root / "upkeep.yaml").write_text("\n".join(config) + "\n", encoding="utf-8")
    catalog = {name: {"name": name, "versions": {"1.0.1": {}},
                      "time": {"1.0.1": "2024-01-01T00:00:00Z"}} for name in names}
    result = subprocess.run(
        [cli, "plan", "--stdin", "--format", "json", "--as-of", "2026-01-01T00:00:00Z"],
        input=json.dumps({"npm": catalog}), text=True, capture_output=True, cwd=root, timeout=30,
    )
    assert result.returncode == expected_code, (result.returncode, result.stderr)
    report = json.loads(result.stdout)
    assert report["complete"] == (expected_code == 0)
    entries = report["entries"]
    assert len(entries) == len(NAMES)
    assert all(e["target"] == "1.0.1" and e["policy"] == "propose" for e in entries)
    return {e["declaration"]["name"]: sorted(e["matched_groups"]) for e in entries}


def verify(cli, root):
    independent = dict.fromkeys(NAMES, [])
    assert plan(cli, root, NAMES, ({}, {}), 0) == independent
    expected = {name: ["frontend" if i % 2 == 0 else "backend"] for i, name in enumerate(NAMES)}
    assert plan(cli, root, NAMES, (GROUPS, {}), 0) == expected
    reversed_rules = dict(reversed(list(GROUPS.items())))
    assert plan(cli, root, NAMES[::-1], (reversed_rules, {}), 0) == expected
    exclude = {"frontend": FRONTEND[:1], "backend": BACKEND[:1]}
    assert plan(cli, root, NAMES, (GROUPS, exclude), 0) == {**expected, NAMES[0]: [], NAMES[1]: []}
    overlap = {**GROUPS, "frontend": FRONTEND + BACKEND[:1]}
    assert plan(cli, root, NAMES, (overlap, {}), 4) == {**expected, NAMES[1]: ["backend", "frontend"]}
    print("60 independent, 30+30 grouped, reversed, 29+29 with two exclusions and overlap rejection passed")


OLD = "1.0.0"
NEW = "1.0.1"
FILES = {"package.json", "package-lock.json"}


def archive(name, version):
    data = json.dumps({"name": name, "version": version}).encode()
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w") as tar:
        header = tarfile.TarInfo("package/package.json")
        header.size = len(data)
        tar.addfile(header, io.BytesIO(data))
    return gzip.compress(raw.getvalue(), mtime=0)


class Feed(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        data = self.server.data.get(self.path)
        if data is None:
            self.send_error(404)
            return
        self.send_response(200)
        kind = "application/octet-stream" if self.path.endswith(".tgz") else "application/json"
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def populate(server):
    url = f"http://127.0.0.1:{server.server_port}"
    server.data = {}
    for name in NAMES:
        versions = {}
        for version in [OLD, NEW]:
            path = f"/{name}/-/{name}-{version}.tgz"
            data = archive(name, version)
            server.data[path] = data
            integrity = base64.b64encode(hashlib.sha512(data).digest()).decode()
            versions[version] = {
                "name": name, "version": version,
                "dist": {"tarball": url + path, "integrity": "sha512-" + integrity},
            }
        server.data["/" + name] = json.dumps({
            "name": name, "dist-tags": {"latest": NEW}, "versions": versions,
            "time": dict.fromkeys(versions, "2024-01-01T00:00:00Z"),
        }).encode()
    return url


def run(root, *args):
    env = {k: os.environ[k] for k in ("PATH", "DOCKER_HOST", "HOME") if k in os.environ}
    env.update(npm_config_userconfig=os.devnull, npm_config_update_notifier="false",
               npm_config_fetch_retries="0", NO_PROXY="127.0.0.1")
    result = subprocess.run(args, cwd=root, env=env, text=True, capture_output=True, timeout=120)
    if result.returncode:
        raise RuntimeError((args, result.returncode, result.stderr[-1000:], result.stdout[-500:]))
    return result.stdout


def seed(root, url):
    cache = root / "cache"
    cache.mkdir()
    for version in [OLD, NEW]:
        folder = root / version
        folder.mkdir()
        manifest = {"name": "mixed", "version": OLD, "dependencies": dict.fromkeys(NAMES, version)}
        (folder / "package.json").write_text(json.dumps(manifest, indent=2) + "\n")
        run(folder, "npm", "install", "--ignore-scripts", "--no-audit", "--no-fund",
            "--cache", cache, "--registry", url, "--maxsockets=4")
    return cache


def checkout(root, url):
    repo = root / "repo"
    repo.mkdir()
    for filename in FILES:
        shutil.copyfile(root / OLD / filename, repo / filename)
    config = ["version: 1", "feeds:\n  npm:\n    default: internal", "updates:\n  groups:"]
    for group, members in GROUPS.items():
        config.append(f"    {group}:\n      ecosystem: npm\n      packages: {json.dumps(members)}")
    (repo / "upkeep.yaml").write_text("\n".join(config) + "\n")
    policy = root / "feeds.json"
    policy.write_text(json.dumps({"feeds": {"internal": {"ecosystem": "npm", "endpoint": url}}}))
    run(repo, "git", "init", "-q")
    run(repo, "git", "add", ".")
    run(repo, "git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "-c", "commit.gpgsign=false", "commit", "-qm", "mixed npm fixture")
    return repo, policy


def live_plan(repo, cli, policy, remaining=None):
    path = repo.parent / "plan.json"
    content = run(repo, cli, "plan", "--format", "json", "--feed-policy", policy,
                  "--as-of", "2026-01-01T00:00:00Z")
    plan = json.loads(content)
    assert plan["complete"] and len(plan["entries"]) == 60
    expected = {name: [group] for group, names in GROUPS.items() for name in names}
    proposals = [e for e in plan["entries"] if e.get("policy") == "propose"]
    names = NAMES if remaining is None else GROUPS[remaining]
    assert len(proposals) == len(names)
    assert {e["declaration"]["name"]: e["matched_groups"] for e in proposals} == {
        name: expected[name] for name in names
    }
    assert all(e["target"] == NEW for e in proposals)
    path.write_text(content)
    return path


def prepare(repo, runtime, plan, policy, group):
    cli, image = runtime
    patch = repo.parent / f"{repo.name}-{group}.patch"
    raw = run(repo, cli, "prepare", "--plan", plan, "--update-group", group,
              "--feed-policy", policy, "--resolver-image", image,
              "--resolver-cache", repo.parent / "cache", "--delivery-report", "--output", patch)
    report = json.loads(raw)
    assert report["base_revision"] == run(repo, "git", "rev-parse", "HEAD").strip()
    assert report["patch_sha256"] == hashlib.sha256(patch.read_bytes()).hexdigest()
    assert report["update_group"] == group and set(report["files"]) == FILES
    assert len(report["updates"]) == 30
    assert {u["declaration"]["name"] for u in report["updates"]} == set(GROUPS[group])
    assert all(u["baseline"] == OLD and u["target"] == NEW for u in report["updates"])
    assert not run(repo, "git", "status", "--porcelain")
    run(repo, "git", "apply", "--check", patch)
    return report, patch


def check_patch(repo, group, report, patch):
    out = repo.parent / group
    out.mkdir()
    for filename in FILES:
        shutil.copyfile(repo / filename, out / filename)
    run(out, "git", "apply", patch)
    for filename in FILES:
        assert (out / filename).read_text() == report["files"][filename]["content"]
    expected = {name: NEW if name in GROUPS[group] else OLD for name in NAMES}
    assert json.loads((out / "package.json").read_text())["dependencies"] == expected
    actual = json.loads((out / "package-lock.json").read_text())["packages"]
    assert actual[""]["dependencies"] == expected and len(actual) == 61
    reference = {v: json.loads((repo.parent / v / "package-lock.json").read_text())["packages"]
                 for v in [OLD, NEW]}
    for name, version in expected.items():
        key = f"node_modules/{name}"
        assert actual[key] == reference[version][key], (name, version)
    return out, expected


def install_offline(out, expected, cache, url, image):
    run(out, "docker", "run", "--pull=never", "--rm", "--network=none", "--read-only",
        "--cap-drop=ALL", "--security-opt=no-new-privileges", "--user", f"{os.getuid()}:{os.getgid()}",
        "--tmpfs", "/tmp:rw,noexec,nosuid,size=128m", "-e", "HOME=/tmp",
        "-v", f"{cache}:/seed:ro", "-v", f"{out}:/app", "-w", "/app", image,
        "sh", "-ec", 'cp -R /seed /tmp/cache; npm ci --offline --cache /tmp/cache --registry "$1" '
        '--no-audit --no-fund --ignore-scripts', "resolve", url)
    installed = {p.parent.name: json.loads(p.read_text())["version"]
                 for p in (out / "node_modules").glob("*/package.json")}
    assert installed == expected


def replan(repo, runtime, jobs, first, policy):
    cli, image = runtime
    second = "backend" if first == "frontend" else "frontend"
    stage = repo.parent / f"after-{first}"
    run(repo.parent, "git", "clone", "-q", repo, stage)
    run(stage, "git", "apply", jobs[first][1])
    run(stage, "git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "-c", "commit.gpgsign=false", "commit", "-qam", first)
    old = subprocess.run(["git", "apply", "--check", jobs[second][1]], cwd=stage,
                         capture_output=True, timeout=30)
    print(f"{first} applied. Stale {second} patch check exited {old.returncode}.")
    path = live_plan(stage, cli, policy, remaining=second)
    _, fresh = prepare(stage, (cli, image), path, policy, second)
    run(stage, "git", "apply", fresh)
    assert json.loads((stage / "package.json").read_text())["dependencies"] == dict.fromkeys(NAMES, NEW)
    expected = json.loads((repo.parent / NEW / "package-lock.json").read_text())
    assert json.loads((stage / "package-lock.json").read_text()) == expected
    print(f"Replanned {second} after {first}. All 60 match the new reference lock.")


def preview(repo, cli, group, report, patch):
    target = repo.parent / "target.json"
    target.write_text(json.dumps({
        "organization": "example",
        "project_id": "11111111-1111-4111-8111-111111111111",
        "repository_id": "22222222-2222-4222-8222-222222222222",
        "branch": "main",
        "labels": [f"deps:{group}"],
    }))
    evidence = repo.parent / "report.json"
    evidence.write_text(json.dumps(report))
    args = (cli, "azure-preview", "--target", target, "--patch", patch, "--report", evidence)
    draft = json.loads(run(repo, *args))["pull_request"]
    assert json.loads(run(repo, *args))["pull_request"] == draft
    assert draft["labels"] == [{"name": f"deps:{group}"}] and draft["isDraft"]
    units = len(draft["description"].encode("utf-16-le")) // 2
    assert units <= 4000
    assert [name for name in NAMES if name in draft["description"]] == GROUPS[group]
    print(f'{group} preview uses {units} UTF-16 units with all 30 members')
    return draft["sourceRefName"]


def resolve(root, cli, image):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Feed) as server:
        url = populate(server)
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            cache = seed(root, url)
            repo, policy = checkout(root, url)
            path = live_plan(repo, cli, policy)
            jobs = {group: prepare(repo, (cli, image), path, policy, group) for group in GROUPS}
            for first in GROUPS:
                replan(repo, (cli, image), jobs, first, policy)
        finally:
            server.shutdown()
            thread.join()
    assert jobs["frontend"][0]["patch_sha256"] != jobs["backend"][0]["patch_sha256"]
    branches = set()
    for group, (report, patch) in jobs.items():
        branches.add(preview(repo, cli, group, report, patch))
        out, expected = check_patch(repo, group, report, patch)
        install_offline(out, expected, cache, url, image)
        print(f"{group}: 30 upgraded, 30 unchanged, both files verified, 60 offline installs verified")
    assert len(branches) == 2
    print("Both patches apply independently to the same clean Git revision.")


if __name__ == "__main__":
    cli = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as directory:
        verify(cli, Path(directory))
    if len(sys.argv) > 2:
        with tempfile.TemporaryDirectory() as directory:
            resolve(Path(directory), cli, sys.argv[2])
