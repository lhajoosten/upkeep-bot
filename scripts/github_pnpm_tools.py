"""Build local tool images from the upstream project's immutable GitHub releases."""
from __future__ import annotations

import hashlib
import json
import re
import shutil
import urllib.error
import urllib.parse
import urllib.request
from functools import lru_cache
from pathlib import Path

from github_scheduler import SchedulerError
from github_workspace_inputs import VERSION

RELEASES = "https://api.github.com/repos/pnpm/pnpm/releases"
DOWNLOADS = "https://github.com/pnpm/pnpm/releases/download"
ASSET = "pnpm-linux-x64.tar.gz"
NODE_BASE = re.compile(r"docker\.io/library/node@sha256:[0-9a-f]{64}")
IMAGE_ID = re.compile(r"sha256:[0-9a-f]{64}")
MAX_METADATA = 2 * 1024 * 1024
MAX_ARCHIVE = 64 * 1024 * 1024


def supported_version(version: str) -> bool:
    return isinstance(version, str) and len(version) <= 64 and VERSION.fullmatch(version) is not None and int(version.split(".")[0]) >= 11


def supports_skill_control(version: str) -> bool:
    return supported_version(version) and tuple(map(int, version.split("."))) >= (12, 30, 0)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        # Return the redirect response as an HTTP error so the asset path can
        # validate the exact destination before following it explicitly.
        return None


def read_response(url: str, limit: int) -> bytes:
    opener = urllib.request.build_opener(NoRedirect())
    request = urllib.request.Request(url, headers={"User-Agent": "upkeep-bot"})
    with opener.open(request, timeout=60) as response:
        data = response.read(limit + 1)
    if len(data) > limit:
        raise SchedulerError("Public pnpm tool response exceeds its limit.")
    return data


def download(url: str, limit: int) -> bytes:
    try:
        return read_response(url, limit)
    except urllib.error.HTTPError as error:
        location = error.headers.get("Location", "")
        error.close()
        target = urllib.parse.urlsplit(location)
        if (error.code != 302 or target.scheme != "https" or target.netloc != "release-assets.githubusercontent.com"
                or not target.path.startswith("/github-production-release-asset/")):
            raise SchedulerError("Unexpected upstream release asset redirect.") from error
    return read_response(location, limit)


@lru_cache(maxsize=32)
def release(selection: str) -> dict:
    if selection != "latest" and not supported_version(selection):
        raise SchedulerError("Invalid upstream pnpm tool selection.")
    endpoint = "latest" if selection == "latest" else f"tags/v{selection}"
    result = json.loads(read_response(f"{RELEASES}/{endpoint}", MAX_METADATA))
    tag = result["tag_name"]
    if (not isinstance(tag, str) or not tag.startswith("v") or not supported_version(tag[1:])
            or (selection != "latest" and tag[1:] != selection) or result["immutable"] is not True
            or result["draft"] is not False or result["prerelease"] is not False):
        raise SchedulerError("Expected an immutable stable pnpm release from its upstream repository.")
    asset_identity(result)
    return result


def asset_identity(metadata: dict) -> tuple[str, str, int]:
    assets = [asset for asset in metadata["assets"] if asset["name"] == ASSET]
    if len(assets) != 1:
        raise SchedulerError("Expected one immutable Linux pnpm release asset.")
    asset = assets[0]
    url = f"{DOWNLOADS}/{metadata['tag_name']}/{ASSET}"
    digest, size = asset["digest"], asset["size"]
    if (asset["browser_download_url"] != url or not isinstance(digest, str) or not IMAGE_ID.fullmatch(digest)
            or type(size) is not int or not 1 <= size <= MAX_ARCHIVE):
        raise SchedulerError("Invalid immutable pnpm release asset identity.")
    return url, digest.removeprefix("sha256:"), size


def latest_version() -> str:
    return release("latest")["tag_name"][1:]


def archive(version: str) -> tuple[bytes, str]:
    url, digest, size = asset_identity(release(version))
    data = download(url, size)
    if len(data) != size or hashlib.sha256(data).hexdigest() != digest:
        raise SchedulerError("Upstream immutable pnpm release asset digest differs.")
    return data, digest


def build_resolver(base: str, version: str, workspace: Path, docker) -> str:
    if not NODE_BASE.fullmatch(base) or not supported_version(version):
        raise SchedulerError("Invalid approved Node base or pnpm tool version.")
    data, digest = archive(version)
    context = workspace / "resolver-build"
    context.mkdir(mode=0o700)
    (context / "package.tgz").write_bytes(data)
    shutil.copyfile(Path(__file__).resolve().parents[1] / "tooling/pnpm-resolver/Dockerfile", context / "Dockerfile")
    try:
        docker("pull", "--platform", "linux/amd64", base)
        image = docker("build", "--quiet", "--network", "none", "--platform", "linux/amd64",
                       "--build-arg", f"NODE_IMAGE={base}", "--build-arg", f"PNPM_VERSION={version}",
                       "--build-arg", f"PNPM_SHA256={digest}", str(context))
        if not IMAGE_ID.fullmatch(image):
            raise SchedulerError("Cannot verify locally built pnpm resolver identity.")
        observed = docker("image", "inspect", "--format", "{{.Id}} {{.Os}}/{{.Architecture}}", image)
        if observed != f"{image} linux/amd64":
            raise SchedulerError("Cannot verify locally built pnpm resolver identity.")
        return image
    finally:
        shutil.rmtree(context)
