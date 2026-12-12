"""Loopback publication verification with isolated npm and scanner contracts."""
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading


def finding(name, version, advisory, fix=""):
    return {"VulnerabilityID": advisory, "PkgName": name, "InstalledVersion": version,
            "FixedVersion": fix, "Severity": "HIGH"}


def report(version, mode):
    findings = [finding("parent", "2.0.0", "RESIDUAL")]
    if version == "1.0.0" or mode == "persistent":
        fix = "1.0.2" if mode == "stale" else "1.0.1"
        findings.append(finding("child", version, "FIX-ME", fix))
    packages = [{"Name": "parent", "Version": "2.0.0"}, {"Name": "child", "Version": version}]
    if mode == "ambiguous":
        packages.append({"Name": "second", "Version": "2.0.0"})
    result = {"Target": "package-lock.json", "Class": "lang-pkgs", "Type": "npm",
              "Packages": packages, "Vulnerabilities": findings}
    return {"SchemaVersion": 2, "ArtifactType": "filesystem", "Results": [result]}


def docker(args):
    assert args[:2] == ["--host", "unix:///var/run/docker.sock"]
    state = Path(os.environ["LEAF_STATE"])
    mode = os.environ["LEAF_MODE"]
    action = args[2]
    if action == "create":
        assert "--network=none" in args
        mounts = [arg.split(",") for arg in args if arg.startswith("type=bind,src=")]
        paths = {m[2][4:]: m[1][4:] for m in mounts}
        if "/report.json" in paths:
            assert "--offline-scan" in args and "--include-dev-deps" in args
        else:
            assert "--offline --ignore-scripts" in args[-1]
        state.write_text(json.dumps(paths))
        print("a" * 64)
    elif action == "start":
        paths = json.loads(state.read_text())
        work = Path(paths["/work"])
        lock = work / "package-lock.json"
        tree = json.loads(lock.read_text())
        version = tree["packages"]["node_modules/child"]["version"]
        if "/report.json" in paths:
            Path(paths["/report.json"]).write_text(json.dumps(report(version, mode)))
        else:
            assert version == "1.0.1" and "overrides" not in json.loads((work / "package.json").read_text())
            if mode == "drift":
                tree["packages"]["node_modules/parent"]["version"] = "2.0.1"
                lock.write_text(json.dumps(tree))
            elif os.environ.get("TEST_OFFLINE_NPM"):
                subprocess.run(["npm", "install", "--offline", "--ignore-scripts",
                                "--no-fund", "--no-audit", "--package-lock-only", "--cache",
                                paths["/seed"]], cwd=work, check=True, stdout=subprocess.DEVNULL)
    elif action == "wait":
        print(int(mode == "failed" and "/report.json" in json.loads(state.read_text())))
    else:
        assert action == "rm"


def publish(name, version):
    record = {"version": version, "dist": {
        "tarball": f"https://fixture.invalid/{name}-{version}.tgz",
        "integrity": "sha512-" + ("B" if version == "1.0.1" else "A") * 86 + "=="}}
    if name == "parent":
        record["dependencies"] = {"child": "^1.0.0"}
    return record


def replay(root, server, cli):
    repo = root / "repo"
    repo.mkdir()
    (root / "cache").mkdir()
    (root / "docker").write_text("#!/usr/bin/env python3\n" + Path(__file__).read_text())
    (root / "docker").chmod(0o755)
    feed = {"feeds": {"local": {"ecosystem": "npm", "endpoint": f"http://127.0.0.1:{server.server_port}"}}}
    (root / "feeds").write_text(json.dumps(feed))
    env = {**os.environ, "PATH": f"{root}:{os.environ['PATH']}", "LEAF_STATE": str(root / "state")}

    def run(*cmd, mode="", check=True):
        return subprocess.run(cmd, cwd=repo, env={**env, "LEAF_MODE": mode},
                              capture_output=True, text=True, timeout=90, check=check)

    owner = {"name": "sample", "version": "1.0.0", "dependencies": {"parent": "2.0.0"}}
    tree = {"name": "sample", "version": "1.0.0", "lockfileVersion": 3, "requires": True, "packages": {"": owner}}
    for name, version in (("parent", "2.0.0"), ("child", "1.0.0")):
        publication = publish(name, version)
        dist = publication.pop("dist")
        tree["packages"]["node_modules/" + name] = {
            **publication, "resolved": dist["tarball"], "integrity": dist["integrity"]}
    (repo / "package.json").write_text(json.dumps(owner))
    lock = repo / "package-lock.json"
    lock.write_text(json.dumps(tree))
    config = "version: 1\nfeeds:\n  npm:\n    default: local\n"
    (repo / "upkeep.yaml").write_text(config)
    (repo / ".upkeep").mkdir()
    (repo / ".upkeep/azure.json").write_text(json.dumps({
        "organization": "example", "project_id": "00000000-0000-4000-8000-000000000001",
        "repository_id": "00000000-0000-4000-8000-000000000002", "branch": "main"}))
    run("git", "init", "-q")
    run("git", "add", ".")
    run("git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "-c", "commit.gpgsign=false", "commit", "-qm", "fixture")

    def plan(mode=""):
        (root / "report").write_text(json.dumps(report("1.0.0", mode)))
        result = run(cli, "plan", "--format", "json", "--trivy-report", root / "report",
                     "--feed-policy", root / "feeds", check=False)
        assert not result.returncode, (result.stderr, result.stdout)
        return json.loads(result.stdout)

    owner["dependencies"]["second"] = "2.0.0"
    tree["packages"]["node_modules/second"] = tree["packages"]["node_modules/parent"]
    (repo / "package.json").write_text(json.dumps(owner))
    lock.write_text(json.dumps(tree))
    ambiguous = plan("ambiguous")
    assert not ambiguous["entries"] and len(ambiguous["advisory_assessment"]["findings"]) == 2
    del owner["dependencies"]["second"], tree["packages"]["node_modules/second"]
    (repo / "package.json").write_text(json.dumps(owner))
    tree["packages"]["node_modules/parent"]["dependencies"]["child"] = "1.0.0"
    lock.write_text(json.dumps(tree))
    assert not plan()["entries"]
    tree["packages"]["node_modules/parent"]["dependencies"]["child"] = "^1.0.0"
    lock.write_text(json.dumps(tree))
    assert not any(e.get("target") for e in plan("stale")["entries"])
    (repo / "upkeep.yaml").write_text(config + "updates:\n  npm:\n    child:\n      patch: skip\n")
    assert plan()["entries"][0]["policy"] == "skip"
    (repo / "upkeep.yaml").write_text(config)
    preview = plan()
    [entry] = preview["entries"]
    assert entry["declaration"]["group"] == "transitive:parent"
    assert entry["footprint"] == "lockfile_only" and entry["policy"] == "propose"
    assert entry["target"] == "1.0.1" and entry["reported_fix_for"] == ["FIX-ME"]
    recorded = {"local:npm": {"child": {"name": "child", "versions": {"1.0.1": publish("child", "1.0.1")},
                                               "time": {"1.0.1": "2024-01-01T00:00:00Z"}}}}
    offline = subprocess.run([cli, "plan", "--format", "json", "--trivy-report", root / "report",
                              "--feed-policy", root / "feeds", "--stdin"], cwd=repo,
                             input=json.dumps(recorded), text=True, capture_output=True, check=True)
    assert json.loads(offline.stdout)["entries"][0]["policy"] == "report"
    (root / "plan").write_text(json.dumps(preview))
    for mode in ("changed", "postinstall", "bin", "engines", "removed", "drift",
                 "failed", "persistent", "stale", "success"):
        server.mode = mode
        artifact = root / mode
        result = run(cli, "azure-prepare-run", "--plan", root / "plan",
                     "--feed-policy", root / "feeds", "--resolver-image", "sha256:" + "1"*64,
                     "--scanner-image", "sha256:" + "2"*64, "--resolver-cache", root / "cache",
                     "--creation-budget", "1", "--output", artifact, mode=mode, check=False)
        if mode != "success" or (sys.platform == "linux" and os.geteuid() == 0):
            assert result.returncode == 5 and not artifact.exists(), (mode, result.stderr)
            if mode == "changed":
                assert "publication changed" in result.stderr and not (root / "state").exists()
            if mode in ("postinstall", "bin", "engines", "removed"):
                assert "unsupported transitive npm metadata" in result.stderr, result.stderr
                assert not (root / "state").exists()
            continue
        assert result.returncode == 0, (mode, result.stderr)
        receipt = json.loads((artifact / "candidate-0.json").read_text())
        assert receipt["updates"][0]["lockfile_only"]
        security = receipt["security"]
        assert security["checks"][0]["cleared"] == ["FIX-ME"]
        assert [f["advisory"] for f in security["unresolved_findings"]] == ["RESIDUAL"]
        child = json.loads(receipt["files"]["package-lock.json"]["content"])["packages"]["node_modules/child"]
        assert child["version"] == "1.0.1" and child["integrity"] == publish("child", "1.0.1")["dist"]["integrity"]
    assert not run("git", "status", "--porcelain").stdout


class Registry(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        name = self.path.strip("/")
        versions = ["2.0.0"] if name == "parent" else ["1.0.0", "1.0.1"]
        records = {v: publish(name, v) for v in versions}
        if name == "child":
            mode = self.server.mode
            if mode == "changed":
                records["1.0.1"]["dist"]["integrity"] = "sha512-" + "C"*86 + "=="
            if mode == "postinstall":
                records["1.0.1"]["scripts"] = {"postinstall": "fixture"}
            if mode == "bin":
                records["1.0.1"]["bin"] = {"tool": "tool.js"}
            if mode == "engines":
                records["1.0.1"]["engines"] = {"node": ">=25"}
            if mode == "removed":
                records["1.0.0"]["bin"] = {"tool": "tool.js"}
        body = json.dumps({"name": name, "versions": records,
                           "time": {v: "2024-01-01T00:00:00Z" for v in versions}}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


if __name__ == "__main__":
    if Path(sys.argv[0]).name == "docker":
        docker(sys.argv[1:])
    else:
        with http.server.HTTPServer(("127.0.0.1", 0), Registry) as fixture, tempfile.TemporaryDirectory() as tmp:
            fixture.mode = ""
            threading.Thread(target=fixture.serve_forever, daemon=True).start()
            replay(Path(tmp), fixture, str(Path(sys.argv[1]).resolve()))
            fixture.shutdown()
