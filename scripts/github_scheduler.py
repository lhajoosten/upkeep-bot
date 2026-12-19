#!/usr/bin/env python3
"""Run report-only Upkeep checks across an approved GitHub App installation.

The hosting repository is public. Consumer identifiers, report bodies and
child-process diagnostics must never be written to workflow logs or artifacts.
"""
from __future__ import annotations

import base64
import collections
import json
import os
import re
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

API = "https://api.github.com"
MAX_RESPONSE = 8 * 1024 * 1024
REPOSITORY = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")


class SchedulerError(Exception):
    """A failure whose message contains no consumer-specific information."""


class GitHubRequestError(SchedulerError):
    def __init__(self, status: int):
        super().__init__("GitHub API request failed.")
        self.status = status


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        raise SchedulerError("Unexpected GitHub API redirect.")


def api(path: str, token: str | None, method: str = "GET", data: dict | None = None) -> Any:
    headers = {
        "Accept": "application/vnd.github+json",
        "Content-Type": "application/json",
        "X-GitHub-Api-Version": "2022-11-28",
    }
    if token is not None:
        headers["Authorization"] = f"Bearer {token}"
    request = urllib.request.Request(
        API + path,
        headers=headers,
        method=method,
        data=json.dumps(data).encode() if data is not None else None,
    )
    try:
        with urllib.request.build_opener(NoRedirect()).open(request, timeout=30) as response:
            content = response.read(MAX_RESPONSE + 1)
    except urllib.error.HTTPError as error:
        raise GitHubRequestError(error.code) from error
    except (urllib.error.URLError, TimeoutError) as error:
        raise SchedulerError("GitHub API request failed.") from error
    if len(content) > MAX_RESPONSE:
        raise SchedulerError("GitHub API response exceeded its limit.")
    return json.loads(content) if content else None


def b64(data: bytes) -> bytes:
    return base64.urlsafe_b64encode(data).rstrip(b"=")


def jwt(app_id: int, private_key: str) -> str:
    now = int(time.time())
    header = b64(b'{"alg":"RS256","typ":"JWT"}')
    claims = b64(json.dumps({"iat": now - 60, "exp": now + 540, "iss": str(app_id)}).encode())
    signing_input = header + b"." + claims
    # Keep the private key in an anonymous Linux file descriptor. It never
    # enters the checkout, a command line, an artifact, or a child environment.
    fd = os.memfd_create("upkeep-app-key", os.MFD_CLOEXEC)
    try:
        with os.fdopen(os.dup(fd), "wb") as stream:
            stream.write(private_key.encode())
        os.lseek(fd, 0, os.SEEK_SET)
        signed = subprocess.run(
            ["openssl", "dgst", "-sha256", "-sign", f"/proc/self/fd/{fd}"],
            input=signing_input,
            capture_output=True,
            pass_fds=(fd,),
            timeout=10,
            check=False,
        )
        if signed.returncode:
            raise SchedulerError("Could not sign GitHub App token.")
    finally:
        os.close(fd)
    return (signing_input + b"." + b64(signed.stdout)).decode("ascii")


def list_items(path: str, token: str, key: str | None = None) -> list[dict]:
    items = []
    for page in range(1, 21):
        response = api(f"{path}?per_page=100&page={page}", token)
        batch = response[key] if key else response
        if not isinstance(batch, list):
            raise SchedulerError("Unexpected GitHub listing.")
        items.extend(batch)
        if len(batch) < 100:
            return items
    raise SchedulerError("GitHub listing exceeded its limit.")


def mint(installation: int, app_token: str, permissions: dict, repository_id: int | None = None) -> str:
    data: dict = {"permissions": permissions}
    if repository_id is not None:
        data["repository_ids"] = [repository_id]
    result = api(f"/app/installations/{installation}/access_tokens", app_token, "POST", data)
    token = result["token"]
    # GitHub implicitly grants metadata read, which may be omitted from
    # the token response. No other implicit privilege is accepted.
    expected = {"metadata": "read", **permissions}
    actual = {"metadata": "read", **result["permissions"]}
    if actual != expected:
        revoke(token)
        raise SchedulerError("Unexpected installation token permissions.")
    return token


def revoke(token: str) -> None:
    api("/installation/token", token, "DELETE")


def installation_repositories(installation: int, app_id: int, key: str) -> list[dict]:
    token = mint(installation, jwt(app_id, key), {"metadata": "read"})
    try:
        return list_items("/installation/repositories", token, "repositories")
    finally:
        revoke(token)


def publication_repositories(repositories: list[dict], owner: str, approved_ids: set[int]) -> list[dict]:
    """Validate policy ownership and skip installed repositories while archived."""
    owned = [repo for repo in repositories if repo["owner"]["login"] == owner]
    if not approved_ids.issubset({repo["id"] for repo in owned}):
        raise SchedulerError("Approved consumers differ from the installed repositories.")
    active = [repo for repo in owned if not repo["archived"]]
    if not active:
        raise SchedulerError("No active installed repositories.")
    return active


def checkout(repository: dict, token: str, destination: Path, revision: str | None = None) -> None:
    name = repository["full_name"]
    if not REPOSITORY.fullmatch(name) or repository["default_branch"] != "main":
        raise SchedulerError("Unexpected consumer repository or default branch.")
    auth = base64.b64encode(f"x-access-token:{token}".encode()).decode("ascii")
    env = {
        **os.environ,
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "GIT_TERMINAL_PROMPT": "0",
        "GIT_CONFIG_COUNT": "3",
        "GIT_CONFIG_KEY_0": "http.https://github.com/.extraHeader",
        "GIT_CONFIG_VALUE_0": f"Authorization: Basic {auth}",
        "GIT_CONFIG_KEY_1": "core.hooksPath",
        "GIT_CONFIG_VALUE_1": "/dev/null",
        "GIT_CONFIG_KEY_2": "http.followRedirects",
        "GIT_CONFIG_VALUE_2": "false",
    }
    result = subprocess.run(
        ["git", "clone", "--quiet", "--depth=1", "--single-branch", "--no-tags",
         "--no-recurse-submodules", "--branch", "main", f"https://github.com/{name}.git", str(destination)],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=120,
        check=False,
    )
    if result.returncode:
        raise SchedulerError("Consumer checkout failed.")
    if revision is not None:
        if not re.fullmatch(r"[0-9a-f]{40}", revision):
            raise SchedulerError("Invalid recovery revision.")
        for arguments in (["fetch", "--quiet", "--depth=1", "origin", revision],
                          ["checkout", "--quiet", "--detach", revision]):
            result = subprocess.run(["git", "-C", str(destination), *arguments], env=env,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                    timeout=120, check=False)
            if result.returncode:
                raise SchedulerError("Consumer recovery checkout failed.")


def read_check_report(output) -> dict:
    output.seek(0)
    report = output.read(MAX_RESPONSE + 1)
    if len(report) > MAX_RESPONSE:
        raise SchedulerError("Upkeep report exceeded its limit.")
    parsed = json.loads(report)
    if not isinstance(parsed, dict):
        raise SchedulerError("Invalid Upkeep report.")
    return parsed


def check(upkeep: str, consumer: Path, command: str, target: str,
          exclude_paths: list[Path] | None = None) -> str:
    args = [upkeep, command, "--path", str(consumer)]
    if command == "scan":
        args += ["--format", "json"]
    elif command == "monitor":
        args += ["--target", target]
    with tempfile.TemporaryFile() as output:
        result = subprocess.run(
            args, stdout=output, stderr=subprocess.DEVNULL, timeout=180, check=False
        )
        if result.returncode not in (0, 4):
            return "failed"
        if command == "scan" and exclude_paths is not None:
            report = read_check_report(output)
            exclude_paths.extend(Path(value) for value in report.get("exclude_paths", []))
        if result.returncode == 4:
            return "partial"
        if command == "monitor":
            status = read_check_report(output).get("status")
            return status if status in {"updates_available", "no_updates"} else "failed"
        return "complete"


def workspace_roots(consumer: Path, filenames: tuple[str, ...]) -> list[Path]:
    """Find committed workspace roots without walking untrusted directories."""
    patterns = [pattern for name in filenames for pattern in (name, f":(glob)**/{name}")]
    result = subprocess.run(
        ["git", "-C", str(consumer), "ls-files", "-z", "--",
         *patterns],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        timeout=30,
        check=False,
    )
    if result.returncode or len(result.stdout) > MAX_RESPONSE:
        raise SchedulerError("Could not enumerate workspace roots.")
    roots = sorted({consumer / Path(os.fsdecode(path)).parent for path in result.stdout.split(b"\0") if path})
    if len(roots) > 128:
        raise SchedulerError("Workspace count exceeded its limit.")
    return roots


def pnpm_workspace_roots(consumer: Path) -> list[Path]:
    return workspace_roots(consumer, ("pnpm-workspace.yaml", "pnpm-lock.yaml"))


def pnpm_root_excluded(root: Path, consumer: Path, exclude_paths: tuple[Path, ...]) -> bool:
    relative = root.relative_to(consumer)
    inputs = {relative / name for name in ("pnpm-workspace.yaml", "pnpm-lock.yaml", "package.json")
              if os.path.lexists(root / name)}
    return any(relative.is_relative_to(path) or path in inputs for path in exclude_paths)


def check_pnpm_workspaces(upkeep: str, consumer: Path, target: str,
                          exclude_paths: tuple[Path, ...] = ()) -> str | None:
    roots = [
        root for root in pnpm_workspace_roots(consumer)
        if not pnpm_root_excluded(root, consumer, exclude_paths)
    ]
    if not roots:
        return None
    statuses = {check(upkeep, root, "pnpm-inventory", target) for root in roots}
    if "failed" in statuses:
        return "failed"
    return "partial" if "partial" in statuses else "complete"


def check_cargo_workspaces(upkeep: str, consumer: Path, exclude_paths: tuple[Path, ...]) -> str | None:
    roots = workspace_roots(consumer, ("Cargo.lock",))
    statuses = set()
    for root in roots:
        relative = root.relative_to(consumer)
        if any(relative.is_relative_to(path) or path in (relative / "Cargo.toml", relative / "Cargo.lock") for path in exclude_paths):
            continue
        result = subprocess.run([upkeep, "cargo-inventory", "--path", str(consumer), "--workspace", str(relative)],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=180, check=False)
        statuses.add({0: "complete", 4: "partial"}.get(result.returncode, "failed"))
    if not statuses:
        return None
    if "failed" in statuses:
        return "failed"
    return "partial" if "partial" in statuses else "complete"


def workspace_checks(upkeep: str, consumer: Path, target: str, exclusions: tuple[Path, ...]) -> dict[str, str]:
    checks = {"pnpm-inventory": check_pnpm_workspaces(upkeep, consumer, target, exclusions),
              "cargo-inventory": check_cargo_workspaces(upkeep, consumer, exclusions)}
    return {name: status for name, status in checks.items() if status is not None}


def run_consumer(repo: dict, installation: int, app_id: int, key: str, upkeep: str) -> dict[str, str]:
    with tempfile.TemporaryDirectory(prefix="upkeep-consumer-") as directory:
        consumer = Path(directory) / "checkout"
        token = mint(installation, jwt(app_id, key), {"contents": "read"}, repo["id"])
        try:
            accessible = list_items("/installation/repositories", token, "repositories")
            if [entry["id"] for entry in accessible] != [repo["id"]]:
                raise SchedulerError("Installation token has an unexpected repository scope.")
            checkout(repo, token, consumer)
        finally:
            revoke(token)
        commands = ["inventory", "workflow-pins"]
        # Private consumer package names must not be sent to a public registry
        # until an operator has configured and reviewed feed routing.
        if not repo["private"]:
            commands.append("monitor")
        target = str(repo["id"])
        exclusions: list[Path] = []
        scan_status = check(upkeep, consumer, "scan", target, exclusions)
        results = {"scan": scan_status, **{
            command: check(upkeep, consumer, command, target) for command in commands
        }}
        results.update(workspace_checks(upkeep, consumer, target, tuple(exclusions)))
        return results


def discover_installation(app_id: int, owner: str, key: str) -> int:
    app_token = jwt(app_id, key)
    app = api("/app", app_token)
    if app["id"] != app_id or app["owner"]["login"] != owner:
        raise SchedulerError("Unexpected GitHub App identity.")
    matches = [
        item for item in list_items("/app/installations", app_token)
        if item["account"]["login"] == owner and not item.get("suspended_at")
    ]
    if len(matches) != 1:
        raise SchedulerError("Expected one active installation for the configured account.")
    return matches[0]["id"]


def collect_results(active: list[dict], installation: int, app_id: int, key: str, upkeep: str) -> collections.Counter:
    summary = collections.Counter()
    for repo in active:
        try:
            statuses = run_consumer(repo, installation, app_id, key, upkeep)
        except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
            summary["consumer failed"] += 1
            continue
        for command, status in statuses.items():
            summary[f"{command} {status}"] += 1
    return summary


def main() -> int:
    # Remove the key from the process environment before launching child tools.
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    try:
        app_id = int(os.environ["UPKEEP_APP_ID"])
        owner = os.environ["UPKEEP_OWNER"]
        upkeep = os.environ["UPKEEP_BINARY"]
        if not key:
            raise SchedulerError("Missing GitHub App key.")
        installation = discover_installation(app_id, owner, key)
        repositories = installation_repositories(installation, app_id, key)
        active = [repo for repo in repositories if not repo["archived"] and repo["owner"]["login"] == owner]
        if not active:
            raise SchedulerError("No active repositories installed.")
        summary = collect_results(active, installation, app_id, key, upkeep)
        # Aggregate counts are intentionally the entire public output.
        print(f"Active repositories checked: {len(active)}")
        for label, count in sorted(summary.items()):
            print(f"{label}: {count}")
        return int(any("failed" in label for label in summary))
    except (SchedulerError, KeyError, ValueError, TypeError, OSError, subprocess.SubprocessError):
        print("Upkeep scheduler could not establish a verified installation or complete the run.")
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
