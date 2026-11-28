"""Rehearse private npm provenance with loopback feeds and an offline Docker resolver."""

import argparse
import base64
import hashlib
import http.server
import io
import json
import os
import pathlib
import subprocess
import tarfile
import tempfile
import threading

parser = argparse.ArgumentParser()
parser.add_argument("--cli", required=True)
parser.add_argument("--resolver-image", required=True)
args = parser.parse_args()
temporary = tempfile.TemporaryDirectory(prefix="upkeep-private-flow-")
root = pathlib.Path(temporary.name)
exe = str(pathlib.Path(args.cli).resolve())
image = args.resolver_image


def blob(label, version):
    p = io.BytesIO()
    with tarfile.open(fileobj=p, mode="w:gz") as t:
        b = json.dumps(
            {"name": "widget", "version": version, "description": label}
        ).encode()
        i = tarfile.TarInfo("package/package.json")
        i.size = len(b)
        t.addfile(i, io.BytesIO(b))
    return p.getvalue()


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *x):
        pass

    def do_GET(self):
        self.server.requests.append((self.path, self.headers.get("Authorization")))
        if self.path == "/widget":
            versions = {}
            for v, b in self.server.blobs.items():
                versions[v] = {
                    "name": "widget",
                    "version": v,
                    "dist": {
                        "tarball": self.server.url + "/" + v + ".tgz",
                        "integrity": "sha512-"
                        + base64.b64encode(hashlib.sha512(b).digest()).decode(),
                    },
                }

            if getattr(self.server, "tampered", False):
                versions["1.0.1"]["dependencies"] = {"child": "1.0.0"}
            if getattr(self.server, "nested", False):
                versions["1.0.1"]["dependencies"] = {"child": "^2.0.0"}
            data = json.dumps(
                {
                    "name": "widget",
                    "dist-tags": {"latest": "1.0.1"},
                    "versions": versions,
                    "time": {v: "2024-01-01T00:00:00Z" for v in versions},
                }
            ).encode()
        elif self.path.lower() == "/@node_modules%2fchild":
            versions = {}
            for version, data_blob in self.server.blobs.items():
                versions[version] = {
                    "name": "@node_modules/child",
                    "version": version,
                    "dist": {
                        "tarball": self.server.url + "/" + version + ".tgz",
                        "integrity": "sha512-"
                        + base64.b64encode(hashlib.sha512(data_blob).digest()).decode(),
                    },
                }
            data = json.dumps(
                {
                    "name": "@node_modules/child",
                    "versions": versions,
                    "dist-tags": {"latest": "1.0.1"},
                    "time": {v: "2024-01-01T00:00:00Z" for v in versions},
                }
            ).encode()
        elif self.path == "/child":
            child_versions = {}
            for version in ["1.0.0", "2.0.0"]:
                child = self.server.child_blobs[version]
                child_versions[version] = {
                    "name": "child",
                    "version": version,
                    "dist": {
                        "tarball": self.server.url + "/child-" + version + ".tgz",
                        "integrity": "sha512-"
                        + base64.b64encode(hashlib.sha512(child).digest()).decode(),
                    },
                }
            data = json.dumps(
                {
                    "name": "child",
                    "dist-tags": {"latest": "2.0.0"},
                    "versions": child_versions,
                    "time": {v: "2024-01-01T00:00:00Z" for v in child_versions},
                }
            ).encode()
        elif self.path[1:-4] in self.server.blobs:
            data = self.server.blobs[self.path[1:-4]]
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def server(label):
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    s.url = "http://127.0.0.1:" + str(s.server_port)
    s.requests = []
    s.blobs = {v: blob(label, v) for v in ["1.0.0", "1.0.1"]}
    s.child_blobs = {v: blob("child", v) for v in ["1.0.0", "2.0.0"]}
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s


def run(args, cwd, env=None, check=True):
    p = subprocess.run(
        args,
        check=False,
        cwd=cwd,
        env={**os.environ, **(env or {})},
        capture_output=True,
        text=True,
        timeout=100,
    )
    if check and p.returncode:
        raise subprocess.CalledProcessError(p.returncode, args, p.stdout, p.stderr)
    return p


a, b = server("A"), server("B")
try:
    for label, s in [("a", a), ("b", b)]:
        d = root / ("seed-" + label)
        d.mkdir()
        cache = root / ("cache-" + label)
        cache.mkdir()
        (d / "package.json").write_text(
            json.dumps(
                {"name": "app", "version": "1.0.0", "dependencies": {"widget": "1.0.0"}}
            )
        )
        run(
            [
                "npm",
                "install",
                "--package-lock-only",
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                "--cache",
                str(cache),
                "--registry",
                s.url,
            ],
            d,
            {"npm_config_userconfig": str(root / "empty")},
        )
    repo = root / "repo"
    repo.mkdir()
    (repo / "package.json").write_text((root / "seed-b/package.json").read_text())
    (repo / "package-lock.json").write_text(
        (root / "seed-b/package-lock.json").read_text()
    )
    (repo / "upkeep.yaml").write_text(
        "version: 1\nfeeds:\n  npm:\n    default: internal\n"
    )
    policy = root / "policy.json"
    policy.write_text(
        json.dumps(
            {
                "feeds": {
                    "internal": {
                        "ecosystem": "npm",
                        "endpoint": b.url,
                        "authorization_env": "FIXTURE_AUTH",
                    }
                }
            }
        )
    )
    for cmd in [
        ["git", "init", "-q"],
        ["git", "add", "."],
        [
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ],
    ]:
        run(cmd, repo)
    env = {"FIXTURE_AUTH": "Bearer secret-token"}
    p = run([exe, "plan", "--format", "json", "--feed-policy", str(policy)], repo, env)
    report = json.loads(p.stdout)
    print("plan", [(x["action"], x.get("target")) for x in report["entries"]])
    assert (
        report["complete"]
        and "secret-token" not in p.stdout
        and "secret-token" not in p.stderr
    )
    plan = root / "plan.json"
    plan.write_text(p.stdout)

    def prepare(cache, out, group="dependencies"):
        return run(
            [
                exe,
                "prepare",
                "--plan",
                str(plan),
                "--manifest",
                "package.json",
                "--group",
                group,
                "--package",
                "widget",
                "--target",
                "1.0.1",
                "--resolver-image",
                image,
                "--resolver-cache",
                str(cache),
                "--feed-policy",
                str(policy),
                "--output",
                str(out),
            ],
            repo,
            env,
            False,
        )

    original_policy = policy.read_text()
    policy.write_text(
        json.dumps(
            {
                "feeds": {
                    "internal": {
                        "ecosystem": "npm",
                        "endpoint": a.url,
                        "authorization_env": "FIXTURE_AUTH",
                    }
                }
            }
        )
    )
    changed_feed = prepare(root / "cache-b", root / "changed-feed.patch")
    assert changed_feed.returncode != 0 and not (root / "changed-feed.patch").exists()
    policy.write_text(original_policy)
    original_publication = b.blobs["1.0.1"]
    b.blobs["1.0.1"] = blob("changed selected publication", "1.0.1")
    changed_publication = prepare(root / "cache-b", root / "changed-publication.patch")
    assert (
        changed_publication.returncode != 0
        and not (root / "changed-publication.patch").exists()
    )
    b.blobs["1.0.1"] = original_publication
    b.blobs["0.1.0"] = blob("unrelated historical B", "0.1.0")
    wrong = prepare(root / "cache-a", root / "wrong.patch")
    print("wrong cache", wrong.returncode, wrong.stderr.strip())
    assert wrong.returncode != 0 and not (root / "wrong.patch").exists()
    good = prepare(root / "cache-b", root / "good.patch")
    print("correct cache", good.returncode, good.stderr.strip())
    assert good.returncode == 0
    patch = (root / "good.patch").read_text()
    assert b.url in patch and a.url not in patch and "secret-token" not in patch
    # Seed a cache with a forged edge, then restore the authoritative feed.
    badcache = root / "bad-graph-cache"
    badcache.mkdir()
    seed = root / "bad-graph-seed"
    seed.mkdir()
    (seed / "package.json").write_text(
        json.dumps(
            {"name": "app", "version": "1.0.0", "dependencies": {"widget": "1.0.1"}}
        )
    )
    b.tampered = True
    run(
        [
            "npm",
            "install",
            "--package-lock-only",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--cache",
            str(badcache),
            "--registry",
            b.url,
        ],
        seed,
        {"npm_config_userconfig": str(root / "empty")},
    )
    b.tampered = False
    graph = prepare(badcache, root / "graph.patch")
    print("forged dependency edge", graph.returncode, graph.stderr.strip())
    assert graph.returncode != 0 and not (root / "graph.patch").exists()
    (repo / "package-lock.json").write_text(
        (root / "seed-a/package-lock.json").read_text()
    )
    run(["git", "add", "package-lock.json"], repo)
    run(
        [
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "wrong origin",
        ],
        repo,
    )
    p = run([exe, "plan", "--format", "json", "--feed-policy", str(policy)], repo, env)
    plan.write_text(p.stdout)
    stale = prepare(root / "cache-b", root / "stale.patch")
    print("wrong-origin old lock", stale.returncode, stale.stderr.strip())
    assert stale.returncode != 0 and not (root / "stale.patch").exists()
    for field in [
        "optionalDependencies",
        "peerDependencies",
        "inBundle",
        "rootDrift",
        "orphan",
        "optional",
        "peer",
        "devOptional",
        "extraneous",
        "bundled",
    ]:
        lock = json.loads((root / "seed-b/package-lock.json").read_text())
        if field == "rootDrift":
            lock["packages"][""]["dependencies"]["widget"] = "1.0.1"
        elif field == "orphan":
            lock["packages"]["node_modules/orphan"] = lock["packages"][
                "node_modules/widget"
            ].copy()
        else:
            lock["packages"]["node_modules/widget"][field] = (
                {"child": "1.0.0"}
                if field in ["optionalDependencies", "peerDependencies"]
                else True
            )
        (repo / "package-lock.json").write_text(json.dumps(lock))
        run(["git", "add", "package-lock.json"], repo)
        run(
            [
                "git",
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                field,
            ],
            repo,
        )
        p = run(
            [exe, "plan", "--format", "json", "--feed-policy", str(policy)],
            repo,
            env,
            False,
        )
        out = root / (field + ".patch")
        if p.returncode:
            assert not json.loads(p.stdout)["complete"] and not out.exists()
            print(field, "rejected during planning")
            continue
        plan.write_text(p.stdout)
        denied = prepare(root / "cache-b", out)
        print(field, denied.returncode, denied.stderr.strip())
        assert denied.returncode != 0 and not out.exists()
    # Exercise a genuine nested installation: the root pins child 1 while
    # widget 1.0.1 requires child 2.
    b.nested = True
    nested_cache = root / "nested-cache"
    nested_cache.mkdir()
    nested_repo = root / "nested-repo"
    nested_repo.mkdir()
    nested_manifest = {
        "name": "app",
        "version": "1.0.0",
        "dependencies": {"widget": "1.0.0", "child": "1.0.0"},
    }
    (nested_repo / "package.json").write_text(json.dumps(nested_manifest))
    (nested_repo / "upkeep.yaml").write_text(
        "version: 1\nfeeds:\n  npm:\n    default: internal\n"
    )
    npm_args = [
        "npm",
        "install",
        "--package-lock-only",
        "--ignore-scripts",
        "--no-audit",
        "--no-fund",
        "--cache",
        str(nested_cache),
        "--registry",
        b.url,
    ]
    run(npm_args, nested_repo, {"npm_config_userconfig": str(root / "empty")})
    seed = root / "nested-seed"
    seed.mkdir()
    nested_manifest["dependencies"]["widget"] = "1.0.1"
    (seed / "package.json").write_text(json.dumps(nested_manifest))
    run(npm_args, seed, {"npm_config_userconfig": str(root / "empty")})
    seeded_lock = json.loads((seed / "package-lock.json").read_text())
    assert (
        seeded_lock["packages"]["node_modules/widget/node_modules/child"]["version"]
        == "2.0.0"
    )
    repo = nested_repo
    for cmd in [
        ["git", "init", "-q"],
        ["git", "add", "."],
        [
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "nested fixture",
        ],
    ]:
        run(cmd, repo)
    p = run([exe, "plan", "--format", "json", "--feed-policy", str(policy)], repo, env)
    plan.write_text(p.stdout)
    nested_patch = root / "nested.patch"
    nested_result = prepare(nested_cache, nested_patch)
    print("nested dependencies", nested_result.returncode, nested_result.stderr.strip())
    assert (
        nested_result.returncode == 0
        and "node_modules/widget/node_modules/child" in nested_patch.read_text()
    )
    # Real npm v2 locks have both packages and a legacy dependency tree.
    b.nested = False
    v2_repo = root / "v2-repo"
    v2_repo.mkdir()
    (v2_repo / "package.json").write_text(
        json.dumps(
            {"name": "app", "version": "1.0.0", "dependencies": {"widget": "1.0.0"}}
        )
    )
    (v2_repo / "upkeep.yaml").write_text(
        "version: 1\nfeeds:\n  npm:\n    default: internal\n"
    )
    run(
        [
            "npm",
            "install",
            "--package-lock-only",
            "--lockfile-version=2",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--cache",
            str(root / "cache-b"),
            "--registry",
            b.url,
        ],
        v2_repo,
        {"npm_config_userconfig": str(root / "empty")},
    )
    v2_lock = json.loads((v2_repo / "package-lock.json").read_text())
    assert v2_lock["lockfileVersion"] == 2 and "widget" in v2_lock["dependencies"]
    repo = v2_repo
    for cmd in [
        ["git", "init", "-q"],
        ["git", "add", "."],
        [
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "v2 fixture",
        ],
    ]:
        run(cmd, repo)
    p = run([exe, "plan", "--format", "json", "--feed-policy", str(policy)], repo, env)
    plan.write_text(p.stdout)
    v2_good = prepare(root / "cache-b", root / "v2-good.patch")
    print("v2 matching representations", v2_good.returncode, v2_good.stderr.strip())
    assert v2_good.returncode == 0
    v2_lock["dependencies"]["widget"]["integrity"] = "sha512-" + "A" * 86 + "=="
    (repo / "package-lock.json").write_text(json.dumps(v2_lock))
    run(["git", "add", "package-lock.json"], repo)
    run(
        [
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "tampered v2",
        ],
        repo,
    )
    p = run([exe, "plan", "--format", "json", "--feed-policy", str(policy)], repo, env)
    plan.write_text(p.stdout)
    v2_bad = prepare(root / "cache-b", root / "v2-bad.patch")
    print("v2 mismatching representations", v2_bad.returncode, v2_bad.stderr.strip())
    assert v2_bad.returncode != 0 and not (root / "v2-bad.patch").exists()

    # npm's dev-only classification must agree in both v2 views and with reachability.
    dev_repo = root / "dev-repo"
    dev_repo.mkdir()
    (dev_repo / "package.json").write_text(
        json.dumps(
            {"name": "app", "version": "1.0.0", "devDependencies": {"widget": "1.0.0"}}
        )
    )
    (dev_repo / "upkeep.yaml").write_text(
        "version: 1\nfeeds:\n  npm:\n    default: internal\n"
    )
    run(
        [
            "npm",
            "install",
            "--package-lock-only",
            "--lockfile-version=2",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--cache",
            str(root / "cache-b"),
            "--registry",
            b.url,
        ],
        dev_repo,
        {"npm_config_userconfig": str(root / "empty")},
    )
    dev_lock = json.loads((dev_repo / "package-lock.json").read_text())
    assert (
        dev_lock["packages"]["node_modules/widget"]["dev"]
        and dev_lock["dependencies"]["widget"]["dev"]
    )
    repo = dev_repo
    for cmd in [
        ["git", "init", "-q"],
        ["git", "add", "."],
        [
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "dev fixture",
        ],
    ]:
        run(cmd, repo)
    p = run([exe, "plan", "--format", "json", "--feed-policy", str(policy)], repo, env)
    plan.write_text(p.stdout)
    dev_good = prepare(root / "cache-b", root / "dev-good.patch", "devDependencies")
    print("v2 dev dependency", dev_good.returncode, dev_good.stderr.strip())
    assert dev_good.returncode == 0
    for variant in [
        "legacyDevMismatch",
        "bothDevWrong",
        "optional",
        "peer",
        "devOptional",
        "extraneous",
    ]:
        changed = json.loads(json.dumps(dev_lock))
        if variant == "legacyDevMismatch":
            changed["dependencies"]["widget"]["dev"] = False
        elif variant == "bothDevWrong":
            changed["dependencies"]["widget"]["dev"] = False
            changed["packages"]["node_modules/widget"]["dev"] = False
        else:
            changed["packages"]["node_modules/widget"][variant] = True
        (repo / "package-lock.json").write_text(json.dumps(changed))
        run(["git", "add", "package-lock.json"], repo)
        run(
            [
                "git",
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                variant,
            ],
            repo,
        )
        p = run(
            [exe, "plan", "--format", "json", "--feed-policy", str(policy)],
            repo,
            env,
            False,
        )
        out = root / (variant + "-dev.patch")
        if p.returncode:
            assert not json.loads(p.stdout)["complete"] and not out.exists()
            print(variant, "rejected during planning")
            continue
        plan.write_text(p.stdout)
        denied = prepare(root / "cache-b", out, "devDependencies")
        print(variant, denied.returncode, denied.stderr.strip())
        assert denied.returncode != 0 and not out.exists()

    # A scope literally named node_modules must be parsed as a scope, not a path separator.
    scope_repo = root / "scope-repo"
    scope_repo.mkdir()
    scope_cache = root / "scope-cache"
    scope_cache.mkdir()
    (scope_repo / "package.json").write_text(
        json.dumps(
            {
                "name": "app",
                "version": "1.0.0",
                "dependencies": {"@node_modules/child": "1.0.0"},
            }
        )
    )
    (scope_repo / "upkeep.yaml").write_text(
        "version: 1\nfeeds:\n  npm:\n    packages:\n      '@node_modules/*': internal\n"
    )
    run(
        [
            "npm",
            "install",
            "--package-lock-only",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--cache",
            str(scope_cache),
            "--registry",
            b.url,
        ],
        scope_repo,
        {"npm_config_userconfig": str(root / "empty")},
    )
    repo = scope_repo
    for cmd in [
        ["git", "init", "-q"],
        ["git", "add", "."],
        [
            "git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "scope fixture",
        ],
    ]:
        run(cmd, repo)
    p = run([exe, "plan", "--format", "json", "--feed-policy", str(policy)], repo, env)
    plan.write_text(p.stdout)
    scope_patch = root / "scope.patch"
    scoped = run(
        [
            exe,
            "prepare",
            "--plan",
            str(plan),
            "--manifest",
            "package.json",
            "--group",
            "dependencies",
            "--package",
            "@node_modules/child",
            "--target",
            "1.0.1",
            "--resolver-image",
            image,
            "--resolver-cache",
            str(scope_cache),
            "--feed-policy",
            str(policy),
            "--output",
            str(scope_patch),
        ],
        repo,
        env,
        False,
    )
    print("scoped package", scoped.returncode, scoped.stderr.strip())
    assert scoped.returncode == 0 and "@node_modules/child" in scope_patch.read_text()
    for field in ["bundleDependencies", "bundledDependencies"]:
        scoped_manifest = json.loads((repo / "package.json").read_text())
        scoped_manifest.pop("bundleDependencies", None)
        scoped_manifest.pop("bundledDependencies", None)
        scoped_manifest[field] = ["@node_modules/child"]
        (repo / "package.json").write_text(json.dumps(scoped_manifest))
        run(["git", "add", "package.json"], repo)
        run(
            [
                "git",
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                field,
            ],
            repo,
        )
        p = run(
            [exe, "plan", "--format", "json", "--feed-policy", str(policy)], repo, env
        )
        plan.write_text(p.stdout)
        bundle_patch = root / (field + "-root.patch")
        command = list(scoped.args)
        command[-1] = str(bundle_patch)
        denied = run(command, repo, env, False)
        print("root", field, denied.returncode, denied.stderr.strip())
        assert denied.returncode != 0 and not bundle_patch.exists()
    print(
        "actual plan/prepare: wrong cache, wrong-origin old lock, forged dependency and unsupported forms refused; approved cache succeeded despite unrelated publication drift; no credential in patch"
    )
finally:
    a.shutdown()
    b.shutdown()
    temporary.cleanup()
