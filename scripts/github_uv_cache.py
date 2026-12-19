#!/usr/bin/env python3
"""Seed a private OCI cache for one explicitly approved registry candidate."""
from __future__ import annotations

import json
import os
import re
import shutil
import stat
import subprocess
import tempfile
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path, PurePosixPath

from github_workspace_inputs import WorkspaceSelection
from github_scheduler import SchedulerError, NoRedirect, checkout, discover_installation, installation_repositories, revoke
from github_dependency_publisher import ConsumerCheckout, PlanOptions, RESOLVER_IMAGE, current_revision, docker, pull, select_plan, selection_args, validate_cache
from github_cargo import CargoProject, validate_policy as validate_cargo_policy
from github_pnpm import Project, validate_policy as validate_pnpm_policy
from github_pnpm_tools import NODE_BASE, build_resolver, supports_skill_control
from github_pin_publisher import PublicationFailure, Runner, SHA, command_json, stage, write_json

CACHE_REPOSITORY = "ghcr.io/lhajoosten/upkeep-private-uv-cache"
PYPI = "https://pypi.org/simple"
NPM = "https://registry.npmjs.org"
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


def approved_policy(raw: str) -> dict:
    if len(raw.encode()) > 8192:
        raise SchedulerError("Cache policy exceeds its limit.")
    policy = json.loads(raw)
    required = {"repository_id", "resolver_image", "candidate", "approved_base"}
    workspace_fields = {"approved_manifests", "allow_public_registry"}
    if set(policy) not in (required, required | workspace_fields | {"pnpm_workspace"}, required | workspace_fields | {"cargo_workspace"}):
        raise SchedulerError("Invalid cache policy.")
    if type(policy["repository_id"]) is not int or policy["repository_id"] <= 0:
        raise SchedulerError("Invalid cache consumer identity.")
    if not SHA.fullmatch(policy["approved_base"]):
        raise SchedulerError("Cache policy requires the approved exact consumer revision.")
    if not RESOLVER_IMAGE.fullmatch(policy["resolver_image"]):
        raise SchedulerError("Cache resolver must be immutable and approved.")
    candidate = policy["candidate"]
    validate_seed_candidate(policy, candidate)
    if "pnpm_workspace" in policy or "cargo_workspace" in policy:
        validate_workspace_seed_policy(policy)
    else:
        manifest_path(candidate["manifest"])
    return policy


def validate_seed_candidate(policy: dict, candidate: dict) -> None:
    if "pnpm_workspace" in policy and candidate.get("kind") == "pnpm_group":
        return
    selection_args(candidate)
    if candidate["kind"] != "individual":
        raise SchedulerError("Cache builder requires an individual declaration or a scoped pnpm group.")


def validate_workspace_seed_policy(policy: dict) -> None:
    if "pnpm_workspace" in policy:
        validate_pnpm_policy(policy["pnpm_workspace"], policy["candidate"])
    else:
        validate_cargo_policy(policy["cargo_workspace"], policy["candidate"])
    manifests = policy["approved_manifests"]
    if type(policy["allow_public_registry"]) is not bool:
        raise SchedulerError("Invalid approved workspace registry authorization.")
    if not isinstance(manifests, list) or not manifests or not all(isinstance(manifest, str) for manifest in manifests):
        raise SchedulerError("Workspace seed requires an explicit approved manifest scope.")


def manifest_path(raw: str) -> PurePosixPath:
    path = PurePosixPath(raw)
    if (path.is_absolute() or path.name not in {"pyproject.toml", "package.json"} or path.as_posix() != raw
            or "\\" in raw or any(part.startswith(".") for part in path.parts)):
        raise SchedulerError("Invalid approved registry manifest path.")
    return path


def project_directory(consumer: Path, manifest: PurePosixPath) -> Path:
    checkout = consumer.resolve(strict=True)
    directory = checkout.joinpath(*manifest.parent.parts)
    if directory.resolve(strict=True) != directory:
        raise SchedulerError("Approved project directory must not follow symlinks.")
    return directory


def bounded_file(path: Path) -> bytes:
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > 1024 * 1024:
        raise SchedulerError("Cache input must be a bounded regular file.")
    with path.open("rb") as stream:
        body = stream.read(1024 * 1024 + 1)
    if len(body) > 1024 * 1024:
        raise SchedulerError("Cache input exceeds its limit.")
    return body


def bounded_toml(path: Path) -> dict:
    return tomllib.loads(bounded_file(path).decode("utf-8"))


def validate_uv_settings(settings: dict) -> None:
    if set(settings) - {"package", "build-backend"}:
        raise SchedulerError("Unapproved uv project configuration.")
    if "package" in settings and type(settings["package"]) is not bool:
        raise SchedulerError("Invalid uv package setting.")
    backend = settings.get("build-backend", {})
    if not isinstance(backend, dict) or set(backend) - {"module-root"}:
        raise SchedulerError("Unapproved uv build backend settings.")
    module_root = backend.get("module-root", "")
    if not isinstance(module_root, str) or not re.fullmatch(r"(?:[A-Za-z0-9_-]+(?:/[A-Za-z0-9_-]+)*)?", module_root):
        raise SchedulerError("Invalid uv module root.")


def validate_python_inputs(project: Path) -> None:
    manifest = bounded_toml(project / "pyproject.toml")
    validate_uv_settings(manifest.get("tool", {}).get("uv", {}))
    lock = bounded_toml(project / "uv.lock")
    for package in lock["package"]:
        validate_package_source(package)


def validate_npm_inputs(project: Path) -> None:
    manifest = json.loads(bounded_file(project / "package.json"))
    if not isinstance(manifest, dict):
        raise SchedulerError("Invalid npm project manifest.")
    lock = json.loads(bounded_file(project / "package-lock.json"))
    if lock["lockfileVersion"] not in (2, 3) or "" not in lock["packages"]:
        raise SchedulerError("Unsupported npm lockfile layout.")
    for path, package in lock["packages"].items():
        if path:
            validate_npm_source(package)


def validate_npm_source(package: dict) -> None:
    url = urllib.parse.urlsplit(package["resolved"])
    if (url.scheme != "https" or url.netloc != "registry.npmjs.org"
            or not isinstance(package.get("integrity"), str) or package.get("link")):
        raise SchedulerError("Cache inputs contain an unapproved npm package source.")


def validate_inputs(project: Path, manifest_name: str = "pyproject.toml") -> None:
    if manifest_name == "package.json":
        validate_npm_inputs(project)
    else:
        validate_python_inputs(project)


def validate_package_source(package: dict) -> None:
    source = package["source"]
    if source in ({"virtual": "."}, {"editable": "."}):
        return
    if source != {"registry": PYPI}:
        raise SchedulerError("Cache inputs contain an unapproved registry or source.")
    for artifact in [*package.get("wheels", []), *([package["sdist"]] if "sdist" in package else [])]:
        url = urllib.parse.urlsplit(artifact["url"])
        if url.scheme != "https" or url.netloc != "files.pythonhosted.org":
            raise SchedulerError("Cache inputs contain an unapproved artifact origin.")


def seed_container(project: Path, cache: Path) -> list[str]:
    return ["docker", "run", "--rm", "--platform", "linux/amd64", "--user", f"{os.getuid()}:{os.getgid()}",
            "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--read-only",
            "--tmpfs", "/tmp:rw,nosuid,nodev,size=512m", "--memory", "1g", "--pids-limit", "64",
            "-e", "HOME=/tmp", "-e", "GIT_ALLOW_PROTOCOL=", "-v", f"{project}:/project", "-v", f"{cache}:/seed", "-w", "/project"]


def run_seed(args: list[str]) -> None:
    result = subprocess.run(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=300, check=False)
    if result.returncode:
        raise SchedulerError("Approved registry seed resolution failed.")


def seed(resolver: str, consumer: Path, directories: tuple[Path, Path], candidate: dict, manifest: str) -> None:
    project, cache = directories
    project.mkdir()
    cache.mkdir()
    manifest_name = manifest_path(candidate["manifest"]).name
    lock_name = "package-lock.json" if manifest_name == "package.json" else "uv.lock"
    shutil.copyfile(consumer / lock_name, project / lock_name)
    (project / manifest_name).write_text(manifest, encoding="utf-8")
    validate_inputs(project, manifest_name)
    if manifest_name == "package.json":
        seed_npm(resolver, project, cache)
    else:
        seed_uv(resolver, project, cache, candidate)
    validate_inputs(project, manifest_name)
    validate_cache(cache)


def seed_uv(resolver: str, project: Path, cache: Path, candidate: dict) -> None:
    args = seed_container(project, cache) + ["--entrypoint", "uv", resolver,
            "lock", "--no-build", "--no-config", "--no-python-downloads", "--no-progress",
            "--cache-dir", "/seed", "--default-index", PYPI]
    for member in candidate.get("members", [candidate]):
        args.extend(["--upgrade-package", member["package"] + "==" + member["target"]])
    run_seed(args)


def seed_npm(resolver: str, project: Path, cache: Path) -> None:
    args = seed_container(project, cache) + ["--entrypoint", "npm", resolver]
    options = ["--ignore-scripts", "--no-audit", "--no-fund", "--no-update-notifier", "--cache", "/seed", "--registry", NPM]
    run_seed(args + ["install", "--package-lock-only", *options])
    validate_npm_inputs(project)
    run_seed(args + ["ci", *options])
    # Diagnostic npm logs are not resolver cache inputs.
    if (cache / "_logs").is_dir():
        shutil.rmtree(cache / "_logs")


def seed_pnpm(resolver: str, project: Project, root: Path, cache: Path) -> None:
    project.stage(root)
    # Validate the chosen tool before it can read any project input, including a cached
    # version selected for an unpinned workspace.
    inventory = [project.cli, "pnpm-inventory", "--path", str(root), "--preparation", "--resolver-version", project.version]
    run_seed(inventory)
    cache.mkdir()
    args = seed_container(root, cache) + ["-e", "XDG_CACHE_HOME=/seed/cache", "-e", "CI=true"]
    if supports_skill_control(project.version):
        args.extend(["-e", "PNPM_CONFIG_SKILLS_DIRS=[]"])
    args += ["--entrypoint", "/bin/sh", resolver, "-ec",
        'test "$(pnpm --version)" = "$1"; shift; exec pnpm "$@"', "seed", project.version]
    options = ["--ignore-scripts", "--ignore-pnpmfile", "--store-dir=/seed/store", "--registry", NPM,
               "--config.trust-lockfile=false"]
    # Verify both committed and updated locks online. Pnpm retains native
    # content-hash and policy-bound verification evidence for offline replay.
    run_seed(args + ["install", "--lockfile-only", "--frozen-lockfile", *options])
    project.apply_edit(root)
    if project.range_selectors:
        directory = Path(project.dependency["manifest"]).parent.as_posix()
        run_seed(args + ["--dir", f"/project/{directory}", "update", "--no-save", "--lockfile-only", *options, "--", *project.range_selectors])
    else:
        run_seed(args + ["install", "--lockfile-only", "--no-frozen-lockfile", *options])
    # Revalidate every resolved origin before materializing package bytes.
    run_seed(inventory)
    run_seed(args + ["install", "--frozen-lockfile", *options])
    clean_pnpm_cache(cache, project.version)
    write_json(cache / "pnpm-tool-version.json", {"version": project.version})


def clean_pnpm_cache(cache: Path, version: str) -> None:
    # Keep only the versioned registry metadata and content-addressed store.
    metadata = cache / "cache" / "pnpm"
    versioned = f"v{version.split('.')[0]}"
    if not (metadata / versioned).is_dir():
        raise SchedulerError("Unexpected pnpm registry cache layout.")
    for entry in metadata.iterdir():
        if entry.name not in {versioned, "lockfile-verified.jsonl"} and entry.is_file() and not entry.is_symlink():
            entry.unlink()
    remove_pnpm_registrations(cache / "store")
    validate_cache(cache)


def remove_pnpm_registrations(store: Path) -> None:
    # pnpm 12.9+ records a disposable project symlink in its content store.
    # The frozen-store resolver does not need these registrations.
    for store_version in store.iterdir():
        if store_version.is_dir() and not store_version.is_symlink():
            registrations = store_version / "projects"
            if registrations.is_dir() and not registrations.is_symlink():
                shutil.rmtree(registrations)


def approved_pnpm_seed(runner: Runner, consumer: Path, policy: dict, workspace: Path) -> Path:
    with stage("pnpm_candidate_selection"):
        project = Project.select(runner.upkeep, WorkspaceSelection(consumer, policy["pnpm_workspace"], workspace,
                                 policy["candidate"], policy["approved_manifests"]))
        if project is None:
            raise SchedulerError("Approved pnpm candidate is no longer eligible.")
    with stage("resolver_pull"):
        image = policy["resolver_image"]
        resolver = build_resolver(image, project.version, workspace, docker) if NODE_BASE.fullmatch(image) else pull(image)
    cache = workspace / "cache"
    with stage("seed_resolution"):
        seed_pnpm(resolver, project, workspace / "seed-project", cache)
    with stage("offline_preparation"):
        verify_seed(project.prepare_args(resolver, cache, policy["approved_base"], workspace / "candidate.patch"), workspace)
    return cache


def seed_cargo(resolver: str, project: CargoProject, root: Path, cache: Path, base: str) -> None:
    project.stage(base, root)
    cargo_home = root.parent / "cargo-home"
    cargo_home.mkdir()
    args = seed_container(root, cargo_home) + ["-e", "CARGO_HOME=/seed", "-e", "CARGO_TERM_COLOR=never",
        "-e", "CARGO_REGISTRIES_CRATES_IO_PROTOCOL=sparse", "--entrypoint", "/bin/sh", resolver, "-ec",
        "actual=$(cd /tmp && cargo --version | cut -d' ' -f2); test -z \"$1\" || test \"$actual\" = \"$1\"; export RUSTUP_TOOLCHAIN=\"$actual\"; cd \"$2\"; shift 2; exec cargo \"$@\"",
        "seed", project.toolchain or "", f"/project/{project.root}"]
    dep = project.dependency
    run_seed(args + ["update", "--package", f'{dep["name"]}@{dep["version"]}', "--precise", project.target])
    run_seed([project.cli, "cargo-inventory", "--path", str(root), "--workspace", project.root or "."])
    run_seed(args + ["fetch", "--locked"])
    # Cargo installs registry archives and sparse index metadata. Source trees,
    # lock files and machine-local cache bookkeeping are unnecessary for replay.
    registry = cache / "registry"
    registry.mkdir(parents=True)
    for name in ("index", "cache"):
        shutil.copytree(cargo_home / "registry" / name, registry / name, symlinks=True)
    validate_cache(cache)


def approved_cargo_seed(runner: Runner, consumer: Path, policy: dict, workspace: Path) -> Path:
    with stage("cargo_candidate_selection"):
        project = CargoProject.select(runner.upkeep, WorkspaceSelection(consumer, policy["cargo_workspace"], workspace,
                                      policy["candidate"], policy["approved_manifests"]))
        if project is None:
            raise SchedulerError("Approved Cargo candidate is no longer eligible.")
    with stage("resolver_pull"):
        resolver = pull(policy["resolver_image"])
    cache = workspace / "cache"
    with stage("seed_resolution"):
        seed_cargo(resolver, project, workspace / "seed-project", cache, policy["approved_base"])
    with stage("offline_preparation"):
        verify_seed(project.prepare_args(resolver, cache, policy["approved_base"], workspace / "candidate.patch"), workspace)
    return cache


def verify_no_anonymous_pull() -> None:
    repository = CACHE_REPOSITORY.removeprefix("ghcr.io/")
    query = urllib.parse.urlencode({"service": "ghcr.io", "scope": f"repository:{repository}:pull"})
    opener = urllib.request.build_opener(NoRedirect())
    try:
        with opener.open(f"https://ghcr.io/token?{query}", timeout=30) as response:
            token = json.loads(response.read(65536))["token"]
        request = urllib.request.Request(f"https://ghcr.io/v2/{repository}/manifests/bootstrap", headers={
            "Authorization": f"Bearer {token}", "Accept": "application/vnd.oci.image.manifest.v1+json"})
        with opener.open(request, timeout=30):
            pass
    except urllib.error.HTTPError as error:
        if error.code in (401, 403):
            return
        raise SchedulerError("Cannot establish private cache visibility.") from error
    raise SchedulerError("Cache package allows anonymous access.")


def push_image(context: Path, tag: str) -> str:
    image = f"{CACHE_REPOSITORY}:{tag}"
    docker("build", "--quiet", "--network", "none", "--platform", "linux/amd64", "-t", image, str(context))
    result = docker("push", image)
    matches = re.findall(r"digest: (sha256:[0-9a-f]{64})", result)
    if len(set(matches)) != 1 or not DIGEST.fullmatch(matches[0]):
        raise SchedulerError("Cannot verify the pushed cache manifest digest.")
    return matches[0]


def publish_cache(cache: Path, context: Path, run_id: str) -> str:
    context.mkdir()
    (context / "Dockerfile").write_text('FROM scratch\nLABEL org.opencontainers.image.source="https://github.com/lhajoosten/upkeep-bot"\nCOPY seed/ /seed/\n')
    seed_dir = context / "seed"
    seed_dir.mkdir()
    (seed_dir / ".bootstrap").write_text("private-cache-bootstrap\n")
    if not run_id.isdecimal():
        raise SchedulerError("Invalid cache run identity.")
    # Establish access controls with harmless data before pushing resolver inputs.
    with stage("package_bootstrap"):
        push_image(context, "bootstrap")
    with stage("package_visibility"):
        verify_no_anonymous_pull()
    shutil.rmtree(seed_dir)
    shutil.copytree(cache, seed_dir)
    with stage("cache_push"):
        return push_image(context, f"seed-{run_id}")


def python_group_rules(runner: Runner, consumer: Path) -> dict:
    status, groups = command_json([runner.upkeep, "group-policy", "--path", str(consumer), "--ecosystem", "python"])
    if status != 0 or not isinstance(groups, dict):
        raise SchedulerError("Invalid consumer Python update-group policy.")
    return groups


def project_config(runner: Runner, consumer: Path, workspace: Path, manifest: str, python_groups: bool = False) -> Path:
    filename = manifest_path(manifest).name
    ecosystem = "npm" if filename == "package.json" else "python"
    tracked = subprocess.check_output(["git", "-C", str(consumer), "ls-files", "-z", "--", f":(glob)**/{filename}", filename],
                                      stderr=subprocess.DEVNULL, timeout=30)
    if len(tracked) > 1024 * 1024:
        raise SchedulerError("Registry manifest listing exceeds its limit.")
    manifests = {os.fsdecode(path) for path in tracked.split(b"\0") if path}
    if manifest not in manifests:
        raise SchedulerError("Approved registry manifest is absent.")
    configuration = {"version": 1, "managers": [ecosystem]}
    if manifests - {manifest}:
        configuration["exclude_paths"] = sorted(manifests - {manifest})
    if python_groups:
        configuration["updates"] = {"groups": python_group_rules(runner, consumer)}
    config = workspace / "config.json"
    write_json(config, configuration)
    status, inventory = command_json([runner.upkeep, "scan", "--path", str(consumer), "--config", str(config), "--format", "json"])
    if status != 0 or inventory["manifests"] != [manifest]:
        raise SchedulerError("Cache monitoring must discover only the approved project.")
    return config


def prepare_cache(runner: Runner, repo: dict, policy: dict, workspace: Path) -> Path:
    consumer = workspace / "consumer"
    with stage("checkout_token"):
        token = runner.token(repo["id"], {"contents": "read"})
    try:
        with stage("checkout"):
            checkout(repo, token, consumer)
    finally:
        revoke(token)
    return prepare_checked_out_cache(runner, repo, policy, workspace, consumer)


def prepare_checked_out_cache(runner: Runner, repo: dict, policy: dict, workspace: Path, consumer: Path) -> Path:
    with stage("approved_project"):
        if current_revision(consumer) != policy["approved_base"]:
            raise SchedulerError("Approved consumer revision changed.")
        if "pnpm_workspace" in policy:
            require_workspace_registry_approval(repo, policy)
            return approved_pnpm_seed(runner, consumer, policy, workspace)
        if "cargo_workspace" in policy:
            require_workspace_registry_approval(repo, policy)
            return approved_cargo_seed(runner, consumer, policy, workspace)
    return prepare_registry_cache(runner, repo, policy, workspace, consumer)


def require_workspace_registry_approval(repo: dict, policy: dict) -> None:
    if repo["private"] and not policy["allow_public_registry"]:
        raise SchedulerError("Private workspace registry seeding is not approved.")


def prepare_registry_cache(runner: Runner, repo: dict, policy: dict, workspace: Path, consumer: Path) -> Path:
    with stage("approved_project"):
        candidate_manifest = manifest_path(policy["candidate"]["manifest"])
        project = project_directory(consumer, candidate_manifest)
        require_public_registry = candidate_manifest.name == "package.json" or policy.get("python_groups", False)
        if repo["private"] and require_public_registry and not policy.get("allow_public_registry", False):
            raise SchedulerError("Private project registry seeding is not approved.")
        validate_inputs(project, candidate_manifest.name)
        config = project_config(runner, consumer, workspace, candidate_manifest.as_posix(), policy.get("python_groups", False))
    with stage("candidate_selection"):
        selected = select_plan(ConsumerCheckout(runner, repo, workspace, consumer), policy["candidate"],
                               PlanOptions(["--config", str(config)], [], seed_manifest=True, minimum_days=policy.get("minimum_days", 0),
                                           python_groups=policy.get("python_groups", False)))
        if selected is None or selected[1] != [policy["candidate"]] or not isinstance(selected[2], str):
            raise SchedulerError("Approved candidate is no longer eligible.")
    with stage("resolver_pull"):
        resolver = pull(policy["resolver_image"])
    cache = workspace / "cache"
    with stage("seed_resolution"):
        seed(resolver, project, (workspace / "seed-project", cache), policy["candidate"], selected[2])
    # Verify a real offline preparation before publishing credential-free data.
    args = [runner.upkeep, "prepare", "--path", str(consumer), "--config", str(config), "--plan", str(selected[0]),
            "--resolver-image", resolver, "--resolver-cache", str(cache), "--report", "--output", str(workspace / "candidate.patch"),
            *selection_args(policy["candidate"])]
    with stage("offline_preparation"):
        verify_seed(args, workspace)
    return cache


def verify_seed(args: list[str], workspace: Path) -> None:
    status, evidence = command_json(args)
    if status != 0:
        raise SchedulerError("Seed did not pass offline patch preparation.")
    write_json(workspace / "prepared.json", evidence)


def run() -> int:
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    token = os.environ.pop("UPKEEP_GHCR_TOKEN", "")
    raw = os.environ.pop("UPKEEP_CACHE_SEED_POLICY", "")
    try:
        if not key or not token:
            raise SchedulerError("Missing cache builder identity.")
        app_id, bot_id = int(os.environ["UPKEEP_APP_ID"]), int(os.environ["UPKEEP_BOT_ID"])
        owner, binary = os.environ["UPKEEP_OWNER"], os.environ["UPKEEP_BINARY"]
        policy = approved_policy(raw)
        installation = discover_installation(app_id, owner, key)
        repositories = installation_repositories(installation, app_id, key)
        approved = [repo for repo in repositories if repo["id"] == policy["repository_id"] and not repo["archived"] and repo["owner"]["login"] == owner]
        if len(approved) != 1:
            raise SchedulerError("Approved cache consumer is unavailable.")
        with tempfile.TemporaryDirectory(prefix="upkeep-cache-seed-") as directory:
            workspace = Path(directory)
            with tempfile.TemporaryDirectory(prefix="upkeep-cache-auth-") as credentials:
                os.environ["DOCKER_CONFIG"] = credentials
                with stage("registry_login"):
                    docker("login", "ghcr.io", "--username", owner, "--password-stdin", secret=token)
                cache = prepare_cache(Runner(app_id, bot_id, installation, key, binary), approved[0], policy, workspace)
                digest = publish_cache(cache, workspace / "image", os.environ["GITHUB_RUN_ID"])
        print(f"Private cache image digest: {digest}")
        return 0
    except PublicationFailure as error:
        print(f"Upkeep private cache seeding failed ({error.category}).")
        return 1
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        print("Upkeep private cache seeding failed; no consumer diagnostics were emitted.")
        return 1


if __name__ == "__main__":
    raise SystemExit(run())
