"""Rehearse private Simple JSON planning and a real offline uv update on loopback."""
import argparse
import hashlib
import http.server
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import zipfile


def wheel(version):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as archive:
        metadata = f"widget-{version}.dist-info"
        archive.writestr(f"{metadata}/METADATA", f"Metadata-Version: 2.1\nName: widget\nVersion: {version}\n")
        archive.writestr(f"{metadata}/WHEEL", "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n")
        archive.writestr(f"{metadata}/RECORD", "")
    return data.getvalue()


class Feed(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.requests.append((self.path, self.headers.get("Authorization")))
        if self.path == "/simple/widget/":
            data = json.dumps(self.server.project).encode()
            content = "application/vnd.pypi.simple.v1+json"
        elif self.path in self.server.wheels:
            data = self.server.wheels[self.path]
            content = "application/octet-stream"
        else:
            self.send_error(404)
            return
        self.send_response(self.server.status)
        self.send_header("Content-Type", content)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command == "GET":
            self.wfile.write(data)

    do_HEAD = do_GET


def setup(server):
    server.requests = []
    server.status = 200
    server.endpoint = f"http://127.0.0.1:{server.server_port}/simple"
    server.wheels = {}
    files = []
    for version in ["1.0.0", "1.0.1"]:
        filename = f"widget-{version}-py3-none-any.whl"
        blob = wheel(version)
        server.wheels["/simple/widget/" + filename] = blob
        files.append({"filename": filename, "hashes": {"sha256": hashlib.sha256(blob).hexdigest()},
                      "url": server.endpoint + "/widget/" + filename, "size": len(blob),
                      "upload-time": "2024-01-01T00:00:00Z"})
    server.project = {"name": "widget", "files": files, "meta": {"api-version": "1.0"}}
    threading.Thread(target=server.serve_forever, daemon=True).start()


def seed(folder, server, cache):
    lock = ["uv", "lock", "--default-index", server.endpoint, "--no-config", "--no-build",
            "--no-python-downloads", "--cache-dir", cache]
    manifest = folder / "pyproject.toml"
    for version in ["1.0.1", "1.0.0"]:
        manifest.write_text('[project]\nname="app"\nversion="0.1.0"\nrequires-python=">=3.11"\n'
                            f'dependencies=["widget=={version}"]\n')
        subprocess.run(lock, cwd=folder, check=True, env={"PATH": os.environ["PATH"], "HOME": str(folder.parent)})
    server.requests.clear()


def rehearse(args, root, server, other):
    repo = root / "repo"
    repo.mkdir()
    cache = root / "cache"
    cache.mkdir()
    alternate = root / "alternate"
    alternate.mkdir()
    seed(alternate, other, root / "wrong")
    seed(repo, server, root / "seed")
    (repo / "upkeep.yaml").write_text("version: 1\nfeeds:\n  python:\n    default: internal\n")
    for command in [["init", "-q"], ["add", "."], ["-c", "user.name=Fixture",
            "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "seed"]]:
        subprocess.run(["git", *command], cwd=repo, check=True)
    policy = root / "policy.json"
    plan = root / "plan.json"
    patch = root / "update.patch"
    token = "Bearer fixture-private"
    env = {**os.environ, "FIXTURE_INTERNAL": token, "FIXTURE_OTHER": "Bearer fixture-other"}

    def route(endpoint):
        policy.write_text(json.dumps({"feeds": {alias: {"ecosystem": "python", "protocol": "simple-json",
            "authorization_env": f"FIXTURE_{alias.upper()}", "endpoint": url}
            for alias, url in [("internal", endpoint), ("other", other.endpoint)]}}))

    def invoke(command, code=0, requests=1, stdin=None):
        server.requests.clear()
        result = subprocess.run([args.cli, *command, "--feed-policy", policy], cwd=repo, env=env,
                                capture_output=True, text=True, timeout=100, input=stdin)
        assert not other.requests
        assert server.requests == [("/simple/widget/", token)] * requests
        assert "fixture-private" not in result.stdout + result.stderr
        assert "fixture-other" not in result.stdout + result.stderr
        assert result.returncode == code, result.stderr
        if code:
            assert not patch.exists()
        return result.stdout

    route(server.endpoint)
    preview = ["plan", "--format", "json"]
    prepare = ["prepare", "--plan", plan, "--manifest", "pyproject.toml", "--package", "widget",
               "--group", "project", "--target", "1.0.1", "--resolver-image", args.resolver_image,
               "--resolver-cache", cache, "--output", patch, "--report"]
    plan.write_text(invoke(preview + ["--stdin"], requests=0,
                           stdin=json.dumps({"internal:pypi": {"widget": server.project}})))
    invoke(prepare, 5, 0)
    plan.write_text(invoke(preview))
    assert server.endpoint not in plan.read_text()
    evidence = json.loads(plan.read_text())["entries"][0]["python_evidence"]
    invoke(prepare, 5, 0)
    isolated = cache / evidence["route_sha256"]
    isolated.symlink_to(root / "seed")
    invoke(prepare, 5, 0)
    isolated.unlink()
    (root / "wrong").rename(isolated)
    invoke(prepare, 5)
    isolated.rename(root / "wrong")
    (root / "seed").rename(isolated)
    route(other.endpoint)
    invoke(prepare, 5, 0)
    route(server.endpoint)
    server.status = 401
    invoke(prepare, 5)
    server.status = 200
    server.project["files"][1]["yanked"] = True
    invoke(prepare, 5)
    del server.project["files"][1]["yanked"]
    invoke(prepare)
    assert "fixture-private" not in patch.read_text()
    subprocess.run(["git", "apply", patch], cwd=repo, check=True)
    assert 'widget==1.0.1' in (repo / "pyproject.toml").read_text()
    assert server.project["files"][1]["hashes"]["sha256"] in (repo / "uv.lock").read_text()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--resolver-image", required=True)
    options = parser.parse_args()
    options.cli = options.cli.resolve()
    with tempfile.TemporaryDirectory() as work, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), Feed) as private, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), Feed) as alternate:
        setup(private)
        setup(alternate)
        try:
            rehearse(options, Path(work), private, alternate)
        finally:
            private.shutdown()
            alternate.shutdown()
