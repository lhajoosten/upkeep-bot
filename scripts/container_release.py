"""Validate source and reconcile stable and rolling Upkeep image tags on GHCR."""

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


def validate_ci_run(run, revision):
    require(
        run["name"] == "Rust CI"
        and run["path"] == ".github/workflows/ci.yaml"
        and run["event"] == "push"
        and run["head_repository"]["full_name"] == PACKAGE
        and run["head_branch"] == "main"
        and run["head_sha"] == revision
        and run["conclusion"] == "success",
        "Expected successful Rust CI for the exact main push.",
    )


class Superseded(Exception):
    """The protected branch has advanced to a verified descendant."""


def github_metadata(path):
    try:
        response = request(
            f"https://api.github.com/repos/{PACKAGE}/{path}",
            {"Authorization": f"Bearer {os.environ['GH_TOKEN']}"},
        )
    except HTTPError as error:
        raise ReleaseError(f"GitHub request failed (HTTP {error.code}).") from error
    metadata = json.loads(read(response))
    require(isinstance(metadata, dict), "Unexpected GitHub metadata.")
    return metadata


def require_current_main(revision):
    branch = github_metadata("branches/main")
    require(
        branch.get("name") == "main" and branch.get("protected") is True,
        "Expected protected main.",
    )
    head = branch["commit"]["sha"]
    require(isinstance(head, str) and REVISION.fullmatch(head), "Malformed main head.")
    if head == revision:
        return
    # Page two retains comparison metadata but omits potentially large file
    # patches. The checkout may predate the new head, so compare exact SHAs.
    comparison = github_metadata(f"compare/{revision}...{head}?per_page=1&page=2")
    require(
        comparison["status"] == "ahead"
        and comparison["url"] == f"https://api.github.com/repos/{PACKAGE}/compare/{revision}...{head}"
        and type(comparison["ahead_by"]) is int
        and comparison["ahead_by"] > 0
        and type(comparison["behind_by"]) is int
        and comparison["behind_by"] == 0
        and comparison["base_commit"]["sha"] == revision
        and comparison["merge_base_commit"]["sha"] == revision,
        "Main is not a confirmed descendant of the release revision.",
    )
    raise Superseded(f"Protected main advanced from {revision} to {head}. Edge unchanged.")


def validate(tag, revision):
    require(REVISION.fullmatch(revision), "Expected a full event commit SHA.")
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    require(head == revision, "Checkout and event commit must agree.")
    version = cli_version()
    version_key(f"v{version}")
    if os.environ["GITHUB_EVENT_NAME"] == "workflow_run":
        require(tag == f"sha-{revision}", "Rolling tag must identify the event commit.")
        event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
        validate_ci_run(event["workflow_run"], revision)
    else:
        require(os.environ["GITHUB_EVENT_NAME"] == "push", "Expected a tag push.")
        require(tag == f"v{version}", "CLI package version does not match release tag.")
        tagged = subprocess.check_output(
            ["git", "rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}"], text=True
        ).strip()
        require(tagged == revision, "Release tag and event commit must agree.")
    return version


def expected_identity(tag, revision):
    # Both channels label the CLI with its Cargo version.
    if tag == f"sha-{revision}":
        return f"v{cli_version()}", revision
    return tag, revision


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
    require(len(body) <= 1024 * 1024, "Response metadata exceeds size limit.")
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


BUILD_REF = "io.upkeep.build-ref"


def release_ref(tag):
    return "refs/heads/main" if tag.startswith("sha-") else f"refs/tags/{tag}"


def sibling_tag(tag, revision, version):
    if tag == version:
        return f"sha-{revision}"
    # A CLI version is normally shared by many main commits. Only the exact
    # stable landing can use its tag build. Include annotated Git tags.
    tags = subprocess.check_output(
        ["git", "tag", "--points-at", revision, "--list", version], text=True
    )
    return version if tags.strip() == version else None


def retained_image(registry, tag, revision):
    """Prefer the destination itself. Only inspect the opposite immutable tag."""
    identity = expected_identity(tag, revision)
    manifest = registry.manifest(tag)
    destination = release_ref(tag)
    if manifest:
        config = registry.config(manifest[1])
        require(config_identity(config) == identity, "Existing version image has a conflicting identity.")
        producer = config["config"]["Labels"].get(BUILD_REF, destination)
        if producer == destination:
            return manifest, producer
    sibling = sibling_tag(tag, revision, identity[0])
    other = registry.manifest(sibling) if sibling else None
    if manifest:
        require(other and other[0] == manifest[0], "Retained release differs from its producer.")
    if not other:
        return None, destination
    config = registry.config(other[1])
    require(config_identity(config) == identity, "Sibling image has a conflicting identity.")
    producer = config["config"]["Labels"].get(BUILD_REF)
    if producer is None and not manifest:
        # Legacy builds lack a producer hint. Never guess a signing identity.
        return None, destination
    require(producer == release_ref(sibling), "Unexpected producer ref.")
    return other, producer


def prepare_image(docker, directory, manifest, producer, revision):
    digest = ""
    if manifest:
        digest = manifest[0]
        retained = f"{IMAGE}@{digest}"
        subprocess.run(
            ["bash", "scripts/verify-container-attestations.sh", retained, producer],
            env={
                "PATH": os.environ["PATH"],
                "HOME": os.environ["HOME"],
                "DOCKER_CONFIG": directory,
                "GH_TOKEN": os.environ["GHCR_TOKEN"],
                "RELEASE_SHA": revision,
                "VERSION": cli_version(),
            },
            check=True,
            timeout=180,
        )
        docker("pull", "--platform", PLATFORM, retained)
        docker("tag", retained, CANDIDATE)
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        print(f"reused={str(bool(manifest)).lower()}", file=output)
        print(f"retained_digest={digest}", file=output)
        print(f"producer_ref={producer}", file=output)


def registry_operation(command, tag, revision):
    credential = f"{os.environ['GHCR_ACTOR']}:{os.environ['GHCR_TOKEN']}"
    auth = base64.b64encode(credential.encode()).decode()
    registry = Registry(auth)
    if command == "publish":
        return publish(registry, tag, revision, os.environ["VERIFIED_DIGEST"])
    identity = expected_identity(tag, revision)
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

        existing, producer = retained_image(registry, tag, revision)
        if command == "prepare":
            return prepare_image(docker, directory, existing, producer, revision)

        config_digest, config = image_config(docker, path / "candidate.tar")
        require(
            config_identity(config) == identity,
            "Tested image has a conflicting identity.",
        )
        require(
            (existing[0] if existing else "") == os.environ["RETAINED_DIGEST"]
            and producer == os.environ["PRODUCER_REF"],
            "Release digest or producer changed while testing the image.",
        )
        if not existing:
            require(
                config["config"]["Labels"].get(BUILD_REF) == producer,
                "New image lacks its expected build ref.",
            )
            tag = f"candidate-{os.environ['GITHUB_RUN_ID']}-{os.environ['GITHUB_RUN_ATTEMPT']}"
            reference = f"{IMAGE}:{tag}"
            docker("tag", CANDIDATE, reference)
            docker("push", "--platform", PLATFORM, reference)
        published = existing or registry.manifest(tag)
        require(
            published and published[1] == config_digest,
            "Version image differs from tested image.",
        )
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"digest={published[0]}", file=output)


def promote_edge(registry, revision, candidate):
    """Fail closed on unrelated history or a changed alias, even after a main reset."""
    edge = registry.manifest("edge")
    if edge:
        _, previous = config_identity(registry.config(edge[1]))
        immutable = registry.manifest(f"sha-{previous}")
        require(immutable and immutable[0] == edge[0], "Edge differs from its SHA tag.")
        if previous == revision:
            require(edge[0] == candidate[0], "Conflicting edge image for this revision.")
            return edge[0]
        ancestry = subprocess.run(
            ["git", "merge-base", "--is-ancestor", previous, revision], check=False
        )
        require(ancestry.returncode == 0, "Refusing to rewind or diverge from edge.")
    # All writers share the Actions queue. Check again after the SHA tag write.
    require_current_main(revision)
    return registry.put_manifest("edge", candidate)


def publish(registry, tag, revision, digest):
    """Promote only the manifest verified on the independent runner."""
    require(DIGEST.fullmatch(digest), "Expected a verified image digest.")
    candidate = registry.manifest(digest)
    identity = expected_identity(tag, revision)
    require(candidate and candidate[0] == digest, "Verified manifest unavailable.")
    config = registry.config(candidate[1])
    require(config_identity(config) == identity, "Verified image has a conflicting identity.")
    producer = config["config"]["Labels"].get(BUILD_REF, release_ref(tag))
    if producer != release_ref(tag):
        retained, origin = retained_image(registry, tag, revision)
        require(
            retained and retained[0] == digest and origin == producer,
            "Verified producer changed before publication.",
        )
    rolling = tag == f"sha-{revision}"
    existing = registry.manifest(tag)
    if existing:
        require(existing[0] == digest, "Release tag has a different digest.")
    if rolling:
        require_current_main(revision)
    if not existing:
        registry.put_manifest(tag, candidate)
    if rolling:
        alias = "edge"
        alias_digest = promote_edge(registry, revision, candidate)
    else:
        alias = "latest"
        alias_digest = registry.promote(tag, candidate)
    evidence = {
        "image": f"{IMAGE}:{tag}",
        "digestReference": f"{IMAGE}@{digest}",
        f"{alias}Digest": alias_digest,
        "configDigest": candidate[1],
        "source": SOURCE,
        "producerRef": producer,
        "revision": revision,
        "version": identity[0][1:],
        "platform": PLATFORM,
        "reused": existing is not None or producer != release_ref(tag),
    }
    Path("reports/container-release/publication.json").write_text(
        json.dumps(evidence, indent=2) + "\n"
    )
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
        print(f"Upkeep image `{IMAGE}@{digest}` from `{revision}`\n", file=summary)
        print(
            f"Tag `{tag}` · {alias} `{alias_digest}` · producer `{producer}` · reused `{evidence['reused']}`",
            file=summary,
        )


def run(command, tag, revision):
    version = validate(tag, revision)
    if command != "validate":
        registry_operation(command, tag, revision)
        return
    if tag == f"sha-{revision}":
        require_current_main(revision)
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        print(f"version={version}", file=output)


def main():
    (command,) = sys.argv[1:]
    require(
        command in {"validate", "prepare", "stage", "publish"},
        "Use validate, prepare, stage or publish.",
    )
    tag = os.environ["RELEASE_TAG"]
    revision = os.environ["RELEASE_SHA"]
    try:
        run(command, tag, revision)
    except Superseded as error:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
            print(f"### Superseded rolling release\n\n{error}", file=summary)
        print(f"::notice title=Superseded rolling release::{error}")
        outcome = "superseded"
    else:
        if command not in {"validate", "publish"}:
            return
        outcome = "ready" if command == "validate" else "published"
        if command == "publish":
            # Both values passed strict format and registry identity checks.
            digest = os.environ["VERIFIED_DIGEST"]
            print(f"::notice title=Verified release image::{IMAGE}@{digest} from {revision}")
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        print(f"outcome={outcome}", file=output)


def fail(message):
    # All callers supply controlled text only. Never annotate raw HTTP errors.
    print(f"::error title=Container release::{message}", file=sys.stderr)
    sys.exit(1)


if __name__ == "__main__":
    try:
        main()
    except HTTPError as error:
        fail(f"Registry request failed (HTTP {error.code}).")
    except ReleaseError as error:
        fail(str(error))
    except (
        OSError,
        KeyError,
        TypeError,
        ValueError,
        tarfile.TarError,
        subprocess.SubprocessError,
    ) as error:
        fail(f"Container release failed ({type(error).__name__}).")
