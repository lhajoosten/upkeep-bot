"""Resolve public upstream pnpm toolchains without publishing a tool image."""
from __future__ import annotations

import base64
import hashlib
import json
import re
import shutil
import urllib.parse
import urllib.request
from pathlib import Path

from github_scheduler import NoRedirect, SchedulerError
from github_workspace_inputs import VERSION

REGISTRY = "https://registry.npmjs.org"
NODE_BASE = re.compile(r"docker\.io/library/node@sha256:[0-9a-f]{64}")
IMAGE_ID = re.compile(r"sha256:[0-9a-f]{64}")
MAX_METADATA = 2 * 1024 * 1024
MAX_ARCHIVE = 64 * 1024 * 1024


def supported_version(version: str) -> bool:
    return isinstance(version, str) and len(version) <= 64 and VERSION.fullmatch(version) is not None and int(version.split(".")[0]) >= 11


def public_bytes(url: str, limit: int) -> bytes:
    opener = urllib.request.build_opener(NoRedirect())
    with opener.open(url, timeout=60) as response:
        data = response.read(limit + 1)
    if len(data) > limit:
        raise SchedulerError("Public pnpm tool response exceeds its limit.")
    return data


def release(package: str, selection: str) -> dict:
    if package not in {"pnpm", "@pnpm/exe.linux-x64"} or (selection != "latest" and not supported_version(selection)):
        raise SchedulerError("Invalid upstream pnpm tool selection.")
    path = urllib.parse.quote(package, safe="@")
    result = json.loads(public_bytes(f"{REGISTRY}/{path}/{selection}", MAX_METADATA))
    version = result["version"]
    if result["name"] != package or not supported_version(version) or (selection != "latest" and version != selection):
        raise SchedulerError("Unexpected upstream pnpm release identity.")
    return result


def latest_version() -> str:
    return release("pnpm", "latest")["version"]


def archive(package: str, version: str) -> tuple[bytes, str]:
    metadata = release(package, version)
    filename = package.rsplit("/", 1)[-1]
    url = f"{REGISTRY}/{package}/-/{filename}-{version}.tgz"
    distribution = metadata["dist"]
    integrity = distribution["integrity"]
    if distribution["tarball"] != url or not isinstance(integrity, str) or not integrity.startswith("sha512-"):
        raise SchedulerError("Unexpected upstream pnpm archive source or integrity.")
    expected = base64.b64decode(integrity.removeprefix("sha512-"), validate=True)
    data = public_bytes(url, MAX_ARCHIVE)
    if len(expected) != 64 or hashlib.sha512(data).digest() != expected:
        raise SchedulerError("Upstream pnpm archive integrity differs.")
    return data, hashlib.sha256(data).hexdigest()


def build_resolver(base: str, version: str, workspace: Path, docker) -> str:
    if not NODE_BASE.fullmatch(base) or not supported_version(version):
        raise SchedulerError("Invalid approved Node base or pnpm tool version.")
    # Validate that the selected stable release exists in the official pnpm package.
    release("pnpm", version)
    package = "pnpm" if version.startswith("11.") else "@pnpm/exe.linux-x64"
    data, digest = archive(package, version)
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
