"""Validate source and reconcile stable Upkeep image tags on GHCR."""

import base64
import hashlib
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlencode, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

PACKAGE = "lhajoosten/upkeep-bot"
IMAGE = f"ghcr.io/{PACKAGE}"
SOURCE = f"https://github.com/{PACKAGE}"
PLATFORM = "linux/amd64"
CANDIDATE = "upkeep-candidate:release"
MEDIA_TYPES = (
    "application/vnd.oci.image.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.v2+json",
)
STABLE = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
DIGEST = re.compile(r"sha256:[a-f0-9]{64}")
REVISION = re.compile(r"[a-f0-9]{40}")


class ReleaseError(Exception):
    """An actionable error safe to print in an Actions log."""


def require(condition, message):
    if not condition:
        raise ReleaseError(message)


def version_key(tag):
    match = STABLE.fullmatch(tag)
    require(match, "Expected a canonical stable vMAJOR.MINOR.PATCH tag.")
    return tuple(map(int, match.groups()))


def cli_version():
    cli = tomllib.loads(Path("crates/upkeep-cli/Cargo.toml").read_text())["package"]
    version = cli["version"]
    if version == {"workspace": True}:
        workspace = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]
        return workspace["package"]["version"]
    return version


def validate(tag, revision):
    version_key(tag)
    require(REVISION.fullmatch(revision), "Expected a full event commit SHA.")
    require(cli_version() == tag[1:], "CLI package version does not match release tag.")
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    tagged = subprocess.check_output(
        ["git", "rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}"], text=True
    ).strip()
    require(head == tagged == revision, "Checkout, tag and event commit must agree.")


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def request(url, headers=None, data=None):
    method = "PUT" if data is not None else "GET"
    return build_opener(NoRedirect()).open(
        Request(url, data, headers or {}, method=method), timeout=30
    )


def read(response):
    with response:
        body = response.read(1024 * 1024 + 1)
    require(len(body) <= 1024 * 1024, "Registry image metadata exceeds size limit.")
    return body


def sha256(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def config_identity(config):
    labels = config["config"]["Labels"]
    require(
        f"{config['os']}/{config['architecture']}" == PLATFORM
        and labels["org.opencontainers.image.source"] == SOURCE,
        "Image platform or repository source differs.",
    )
    tag = "v" + labels["org.opencontainers.image.version"]
    version_key(tag)
    revision = labels["org.opencontainers.image.revision"]
    require(REVISION.fullmatch(revision), "Image has an invalid source revision.")
    return tag, revision


class Registry:
    def __init__(self, auth):
        query = urlencode(
            {"service": "ghcr.io", "scope": f"repository:{PACKAGE}:pull,push"}
        )
        token = json.loads(
            read(
                request(
                    f"https://ghcr.io/token?{query}", {"Authorization": f"Basic {auth}"}
                )
            )
        )["token"]
        self.headers = {"Authorization": f"Bearer {token}"}
        self.root = f"https://ghcr.io/v2/{PACKAGE}"

    def manifest(self, tag):
        try:
            response = request(
                f"{self.root}/manifests/{tag}",
                {**self.headers, "Accept": ", ".join(MEDIA_TYPES)},
            )
        except HTTPError as error:
            if error.code == 404:
                errors = json.loads(read(error))["errors"]
                if errors and all(
                    item["code"] in {"MANIFEST_UNKNOWN", "NAME_UNKNOWN"}
                    for item in errors
                ):
                    return None
            raise
        digest = response.headers["Docker-Content-Digest"]
        media_type = response.headers.get_content_type()
        content = read(response)
        manifest = json.loads(content)
        config = manifest["config"]["digest"]
        require(
            digest == sha256(content)
            and media_type in MEDIA_TYPES
            and manifest["schemaVersion"] == 2
            and DIGEST.fullmatch(config),
            "Expected a verified single-platform registry manifest.",
        )
        return digest, config, media_type, content

    def config(self, digest):
        try:
            response = request(f"{self.root}/blobs/{digest}", self.headers)
        except HTTPError as error:
            if error.code not in {301, 302, 303, 307, 308}:
                raise
            location = error.headers["Location"]
            url = urlsplit(location)
            require(
                url.scheme == "https"
                and url.hostname
                and url.hostname.endswith(".githubusercontent.com")
                and not url.username
                and not url.password,
                "Unexpected registry blob redirect.",
            )
            error.close()
            response = request(location)
        data = read(response)
        require(sha256(data) == digest, "Registry image config digest differs.")
        return json.loads(data)

    def promote(self, version, manifest):
        latest = self.manifest("latest")
        if latest:
            latest_digest, config, *_ = latest
            latest_tag, _ = config_identity(self.config(config))
            latest_version = self.manifest(latest_tag)
            require(
                latest_version and latest_version[0] == latest_digest,
                "Latest does not match its stable version tag.",
            )
            if version_key(latest_tag) >= version_key(version):
                return latest_digest
        return self.put_manifest("latest", manifest)

    def put_manifest(self, tag, manifest):
        target, _, media_type, content = manifest
        with request(
            f"{self.root}/manifests/{tag}",
            {**self.headers, "Content-Type": media_type},
            content,
        ):
            pass
        promoted = self.manifest(tag)
        require(
            promoted and promoted[0] == target, f"{tag} digest verification failed."
        )
        return target


def image_config(docker, archive_path):
    # Docker's image ID can denote a manifest or an index. The archive identifies the config bytes.
    docker("save", "--platform", PLATFORM, "--output", str(archive_path), CANDIDATE)
    with tarfile.open(archive_path) as archive:
        (manifest,) = json.load(archive.extractfile("manifest.json"))
        data = archive.extractfile(manifest["Config"]).read()
    return sha256(data), json.loads(data)


def registry_operation(command, tag, revision):
    credential = f"{os.environ['GHCR_ACTOR']}:{os.environ['GHCR_TOKEN']}"
    auth = base64.b64encode(credential.encode()).decode()
    registry = Registry(auth)
    if command == "publish":
        return publish(registry, tag, revision, os.environ["VERIFIED_DIGEST"])
    with tempfile.TemporaryDirectory(prefix="upkeep-ghcr-") as directory:
        path = Path(directory)
        fd = os.open(path / "config.json", os.O_CREAT | os.O_WRONLY, 0o600)
        with os.fdopen(fd, "w") as file:
            json.dump({"auths": {"ghcr.io": {"auth": auth}}}, file)

        def docker(*args):
            # Docker receives registry auth only through its temporary config.
            result = subprocess.run(
                ["docker", *args],
                check=False,
                env={"PATH": os.environ["PATH"], "DOCKER_CONFIG": directory},
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=900,
            )
            require(result.returncode == 0, f"Docker {args[0]} failed.")

        existing = registry.manifest(tag)
        if existing:
            require(
                config_identity(registry.config(existing[1])) == (tag, revision),
                "Existing version image has a conflicting identity.",
            )
        if command == "prepare":
            if existing:
                retained = f"{IMAGE}@{existing[0]}"
                docker("pull", "--platform", PLATFORM, retained)
                docker("tag", retained, CANDIDATE)
            with open(os.environ["GITHUB_OUTPUT"], "a") as output:
                print(f"reused={str(bool(existing)).lower()}", file=output)
            return

        config_digest, config = image_config(docker, path / "candidate.tar")
        require(
            config_identity(config) == (tag, revision),
            "Tested image has a conflicting identity.",
        )
        require(
            bool(existing) == (os.environ["REUSED"] == "true"),
            "Stable tag changed while testing the image.",
        )
        if not existing:
            tag = f"candidate-{os.environ['GITHUB_RUN_ID']}-{os.environ['GITHUB_RUN_ATTEMPT']}"
            reference = f"{IMAGE}:{tag}"
            docker("tag", CANDIDATE, reference)
            docker("push", "--platform", PLATFORM, reference)
        published = registry.manifest(tag)
        require(
            published and published[1] == config_digest,
            "Version image differs from tested image.",
        )
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"digest={published[0]}", file=output)


def publish(registry, tag, revision, digest):
    """Promote only the manifest verified on the independent runner."""
    require(DIGEST.fullmatch(digest), "Expected a verified image digest.")
    candidate = registry.manifest(digest)
    require(candidate and candidate[0] == digest, "Verified manifest unavailable.")
    require(
        config_identity(registry.config(candidate[1])) == (tag, revision),
        "Verified image has a conflicting identity.",
    )
    existing = registry.manifest(tag)
    if existing:
        require(existing[0] == digest, "Stable version has a different digest.")
    else:
        registry.put_manifest(tag, candidate)
    latest_digest = registry.promote(tag, candidate)
    evidence = {
        "image": f"{IMAGE}:{tag}",
        "digestReference": f"{IMAGE}@{digest}",
        "latestDigest": latest_digest,
        "configDigest": candidate[1],
        "source": SOURCE,
        "revision": revision,
        "version": tag[1:],
        "platform": PLATFORM,
        "reused": existing is not None,
    }
    Path("reports/container-release/publication.json").write_text(
        json.dumps(evidence, indent=2) + "\n"
    )
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
        print(f"Upkeep image `{IMAGE}@{digest}` from `{revision}`\n", file=summary)
        print(
            f"Version `{tag}` · latest `{latest_digest}` · reused `{evidence['reused']}`",
            file=summary,
        )


def main():
    (command,) = sys.argv[1:]
    require(
        command in {"validate", "prepare", "stage", "publish"},
        "Use validate, prepare, stage or publish.",
    )
    tag = os.environ["RELEASE_TAG"]
    revision = os.environ["RELEASE_SHA"]
    validate(tag, revision)
    if command != "validate":
        registry_operation(command, tag, revision)


if __name__ == "__main__":
    try:
        main()
    except HTTPError as error:
        sys.exit(f"Registry request failed (HTTP {error.code}).")
    except ReleaseError as error:
        sys.exit(str(error))
    except (
        OSError,
        KeyError,
        TypeError,
        ValueError,
        tarfile.TarError,
        subprocess.SubprocessError,
    ) as error:
        sys.exit(f"Container release failed ({type(error).__name__}).")
