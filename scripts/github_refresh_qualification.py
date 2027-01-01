#!/usr/bin/env python3
"""Run the fixed GitHub Upkeep refresh qualification on one private canary."""
from __future__ import annotations

import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import quote, urlencode

SCRIPT_DIR = Path(__file__).resolve().parent
sys.path.append(str(SCRIPT_DIR))

from github_dependency_publisher import docker
from github_pin_publisher import Runner, SHA, command_json, target_descriptor, write_json
from github_scheduler import SchedulerError, api, checkout, jwt, revoke

OWNER = "lhajoosten"
REPOSITORY = ""
REPOSITORY_ID = 1519624821
APP_ID = 6211988
BOT_ID = 368993582
FIXTURE_BRANCH = "qualification/upkeep-refresh-fixture"
FIXTURE_HEAD = "c93bf90bd9ed0d0dc3189f2758f415c7b5d83e5c"
FIXTURE_TREE = "fda709aa89b48b99fa7640768a65582472cf7cba"
FIXTURE_PARENT = "40fbfd9198a64a9976ea1965498a07820a97005a"
ADVANCE_BRANCH = "qualification/upkeep-refresh-base"
ADVANCE_TREE = "cb25a5d78824931600ce1881174a3f4839dac82f"
ADVANCE_BLOB = "f9a3ab0ce64b96d72d2bca9aa638e5ebe3b059a2"
ADVANCE_PATH = "fixture-sync-marker.txt"
KLEUR_INTEGRITY = "sha512-o+NO+8WrRiQEE4/7nwRJhN1HWpVmJm511pBHUxPLtp0BUISzlBplORYSmTclCnJvQq2tKu/sgl3xVpkc7ZWuQQ=="
RESOLVER_IMAGE = "node@sha256:91800df00693b328158b9ed5ed77eb28d63afdba500fed37789eed57dc17e214"
PHASES = {"open-fixture", "publish-kleur", "open-base-advance", "sync-kleur"}


def require(ok: bool, message: str) -> None:
    if not ok:
        raise SchedulerError(message)


def parse_id(name: str) -> int:
    try:
        value = int(os.environ[name])
    except (KeyError, ValueError):
        raise SchedulerError("Missing configured qualification identity.") from None
    require(value > 0, "Invalid configured qualification identity.")
    return value


def fixed_repo(token: str) -> dict:
    repo = api(f"/repositories/{REPOSITORY_ID}", token)
    require(repo.get("id") == REPOSITORY_ID and repo.get("owner", {}).get("login") == OWNER
            and isinstance(repo.get("full_name"), str) and repo["full_name"].startswith(OWNER + "/"),
            "Unexpected qualification repository identity.")
    global REPOSITORY
    REPOSITORY = repo["full_name"]
    require(repo.get("private") is True and repo.get("default_branch") == "main" and not repo.get("archived"),
            "Unexpected qualification repository state.")
    return repo


def ref(token: str, branch: str) -> str:
    value = api(f"/repos/{REPOSITORY}/git/ref/heads/{quote(branch, safe='')}", token)
    require(value.get("ref") == f"refs/heads/{branch}", "Unexpected qualification branch ref.")
    sha = value.get("object", {}).get("sha", "")
    require(SHA.fullmatch(sha) is not None, "Invalid qualification branch head.")
    return sha


def commit(token: str, head: str) -> dict:
    value = api(f"/repos/{REPOSITORY}/git/commits/{head}", token)
    require(value.get("sha") == head, "Unexpected qualification commit identity.")
    return value


def verify_commit(token: str, head: str, tree: str, parent: str) -> None:
    value = commit(token, head)
    parents = value.get("parents", [])
    require(value.get("tree", {}).get("sha") == tree and len(parents) == 1
            and parents[0].get("sha") == parent,
            "Qualification commit differs from its reviewed tree or base.")


@dataclass(frozen=True)
class PRProposal:
    branch: str
    head: str
    base: str
    title: str
    body: str


def active_bot_pr(pr: dict) -> bool:
    return all((pr.get("state") == "open", pr.get("draft") is False,
                pr.get("user", {}).get("id") == BOT_ID))


def exact_pr_head(pr: dict, proposal: PRProposal) -> bool:
    head = pr.get("head", {})
    return all((head.get("repo", {}).get("id") == REPOSITORY_ID,
                head.get("sha") == proposal.head, head.get("ref") == proposal.branch))


def exact_pr_base(pr: dict, proposal: PRProposal) -> bool:
    base = pr.get("base", {})
    return all((base.get("ref") == "main", base.get("sha") == proposal.base))


def exact_pr_text(pr: dict, proposal: PRProposal) -> bool:
    return all((pr.get("title") == proposal.title, pr.get("body") == proposal.body))


def verify_pr(pr: dict, proposal: PRProposal) -> None:
    require(active_bot_pr(pr), "Qualification PR is not an active bot PR.")
    require(exact_pr_head(pr, proposal), "Qualification PR head differs from the exact proposal.")
    require(exact_pr_base(pr, proposal), "Qualification PR base differs from the exact proposal.")
    require(exact_pr_text(pr, proposal), "Qualification PR text differs from the exact proposal.")


def open_pr(token: str, proposal: PRProposal) -> str:
    query = urlencode({"state": "all", "head": f"{OWNER}:{proposal.branch}", "base": "main", "per_page": 100})
    matches = api(f"/repos/{REPOSITORY}/pulls?{query}", token)
    require(isinstance(matches, list) and len(matches) <= 100, "Could not verify qualification PR history.")
    if matches:
        require(len(matches) == 1, "Ambiguous qualification PR history.")
        pr = api(f"/repos/{REPOSITORY}/pulls/{matches[0]['number']}", token)
        verify_pr(pr, proposal)
        return "existing"
    created = api(f"/repos/{REPOSITORY}/pulls", token, "POST",
                  {"title": proposal.title, "head": proposal.branch, "base": "main",
                   "body": proposal.body, "draft": False})
    number = created.get("number")
    require(type(number) is int, "GitHub did not return a qualification PR.")
    observed = api(f"/repos/{REPOSITORY}/pulls/{number}", token)
    verify_pr(observed, proposal)
    return "created"

def open_fixture(runner: Runner) -> str:
    token = runner.token(REPOSITORY_ID, {"contents": "read", "pull_requests": "write"})
    try:
        fixed_repo(token)
        require(ref(token, "main") == FIXTURE_PARENT, "Private canary main moved before fixture PR creation.")
        require(ref(token, FIXTURE_BRANCH) == FIXTURE_HEAD, "Fixture branch head moved.")
        verify_commit(token, FIXTURE_HEAD, FIXTURE_TREE, FIXTURE_PARENT)
        proposal = PRProposal(
            FIXTURE_BRANCH, FIXTURE_HEAD, FIXTURE_PARENT,
            "test(deps): add isolated Upkeep refresh fixture",
            "Private synthetic qualification fixture only. Adds one isolated npm dependency pin for the Upkeep same-PR refresh exercise. No consumer behavior or production configuration changes.")
        return open_pr(token, proposal)
    finally:
        revoke(token)


def verify_main_fixture(token: str) -> str:
    main = ref(token, "main")
    current = commit(token, main)
    parents = current.get("parents", [])
    require(current.get("tree", {}).get("sha") == FIXTURE_TREE and len(parents) == 1
            and parents[0].get("sha") == FIXTURE_PARENT,
            "The reviewed fixture is not the exact protected main commit.")
    return main


def open_base_advance(runner: Runner) -> str:
    token = runner.token(REPOSITORY_ID, {"contents": "read", "pull_requests": "write"})
    try:
        fixed_repo(token)
        base = verify_main_fixture(token)
        head = ref(token, ADVANCE_BRANCH)
        verify_commit(token, head, ADVANCE_TREE, base)
        tree = api(f"/repos/{REPOSITORY}/git/trees/{ADVANCE_TREE}?recursive=1", token)
        entries = tree.get("tree", [])
        marker = [item for item in entries if item.get("path") == ADVANCE_PATH]
        require(tree.get("sha") == ADVANCE_TREE and len(marker) == 1
                and marker[0].get("type") == "blob" and marker[0].get("mode") == "100644"
                and marker[0].get("sha") == ADVANCE_BLOB,
                "Base-advance marker tree differs from the reviewed fixture.")
        proposal = PRProposal(
            ADVANCE_BRANCH, head, base,
            "test: advance private Upkeep refresh fixture base",
            "Private synthetic qualification fixture only. Adds one inert marker file so the receipt-bound Kleur draft can be synchronized after independent review and normal merge.")
        return open_pr(token, proposal)
    finally:
        revoke(token)


def cli_json(args: list[str], *, stdin: bytes | None = None) -> dict:
    try:
        result = subprocess.run(args, input=stdin, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                timeout=600, check=False)
    except (OSError, subprocess.SubprocessError) as error:
        raise SchedulerError("Local qualification command failed.") from error
    require(result.returncode == 0, "Local qualification command failed.")
    try:
        value = json.loads(result.stdout)
    except (ValueError, TypeError):
        raise SchedulerError("Local qualification output is not valid JSON.") from None
    require(isinstance(value, dict), "Unexpected local qualification output.")
    return value


def validate_kleur_update(item: dict) -> None:
    declaration = item.get("declaration", {})
    valid = all((
        declaration.get("manifest") == "package.json",
        declaration.get("group") == "dependencies",
        declaration.get("ecosystem") == "npm",
        declaration.get("requirement") == "4.1.4",
        item.get("target") == "4.1.5",
        item.get("baseline") == "4.1.4",
        item.get("action") == "update_candidate",
    ))
    require(valid, "Kleur proposal differs from the reviewed routine update.")


def validate_picocolors_retained(item: dict) -> None:
    declaration = item.get("declaration", {})
    valid = all((
        item.get("action") == "retain_pin",
        declaration.get("requirement") == "1.1.0",
    ))
    require(valid, "Existing canary dependency was unexpectedly selected.")


def qualify_plan(plan: dict, base: str) -> None:
    require(all((plan.get("complete") is True, plan.get("base_revision") == base)),
            "Dependency plan is incomplete or bound to a different base.")
    entries = plan.get("entries")
    require(isinstance(entries, list) and len(entries) == 2, "Dependency plan includes unexpected entries.")
    updates = [item for item in entries if item.get("declaration", {}).get("name") == "kleur"]
    retained = [item for item in entries if item.get("declaration", {}).get("name") == "picocolors"]
    require(len(updates) == 1 and len(retained) == 1, "Dependency plan differs from the fixed package scope.")
    validate_kleur_update(updates[0])
    validate_picocolors_retained(retained[0])

def prepare_kleur(runner: Runner, repo: dict) -> str:
    read_token = runner.token(REPOSITORY_ID, {"contents": "read", "pull_requests": "read"})
    try:
        fixed_repo(read_token)
        base = verify_main_fixture(read_token)
        with tempfile.TemporaryDirectory(prefix="upkeep-refresh-") as directory:
            workspace = Path(directory)
            consumer = workspace / "checkout"
            checkout(repo, read_token, consumer, base)
            manifest = json.loads((consumer / "package.json").read_text(encoding="utf-8"))
            lock = json.loads((consumer / "package-lock.json").read_text(encoding="utf-8"))
            require(manifest.get("dependencies", {}).get("kleur") == "4.1.4"
                    and lock.get("packages", {}).get("", {}).get("dependencies", {}).get("kleur") == "4.1.4"
                    and lock.get("packages", {}).get("node_modules/kleur", {}).get("version") == "4.1.4",
                    "Expected the approved Kleur fixture on canary main.")
    finally:
        revoke(read_token)

    catalog = (Path(__file__).parent / "qualification" / "kleur-catalog.json").read_bytes()
    require(len(catalog) <= 16 * 1024, "Qualification catalog exceeds its bound.")
    catalog_value = json.loads(catalog)
    require(set(catalog_value) == {"npm"} and set(catalog_value["npm"]) == {"kleur", "picocolors"}
            and catalog_value["npm"]["kleur"].get("versions", {}).get("4.1.5", {}).get("dist", {}).get("integrity") == KLEUR_INTEGRITY,
            "Qualification catalog differs from the reviewed package scope.")
    with tempfile.TemporaryDirectory(prefix="upkeep-refresh-prepare-") as directory:
        workspace = Path(directory)
        consumer = workspace / "checkout"
        read_token = runner.token(REPOSITORY_ID, {"contents": "read", "pull_requests": "read"})
        try:
            checkout(repo, read_token, consumer, base)
        finally:
            revoke(read_token)
        plan = cli_json([runner.upkeep, "plan", "--path", str(consumer), "--stdin", "--group", "dependencies", "--format", "json"],
                        stdin=catalog)
        qualify_plan(plan, base)
        plan_path = workspace / "plan.json"
        plan_path.write_text(json.dumps(plan), encoding="utf-8")
        docker("pull", "--platform", "linux/amd64", RESOLVER_IMAGE)
        image = docker("image", "inspect", "--format", "{{.Id}}", RESOLVER_IMAGE)
        require(re.fullmatch(r"sha256:[0-9a-f]{64}", image) is not None, "Unpinned package resolver image.")
        cache = workspace / "npm-cache"
        result = subprocess.run(["npm", "cache", "add", "--cache", str(cache), "--ignore-scripts", "--no-audit",
                                 "--no-fund", "--registry=https://registry.npmjs.org", "kleur@4.1.5", "picocolors@1.1.0"],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=300, check=False)
        require(result.returncode == 0, "Could not seed the offline npm resolver cache.")
        patch = workspace / "candidate.patch"
        report = cli_json([runner.upkeep, "prepare", "--path", str(consumer), "--plan", str(plan_path),
                           "--manifest", "package.json", "--group", "dependencies", "--package", "kleur",
                           "--target", "4.1.5", "--resolver-image", image, "--resolver-cache", str(cache),
                           "--delivery-report", "--output", str(patch)])
        require(report.get("base_revision") == base and report.get("schema_version") == 1
                and set(report.get("files", {})) == {"package.json", "package-lock.json"},
                "Prepared report differs from the exact canary revision or files.")
        updates = report.get("updates", [])
        require(len(updates) == 1 and updates[0].get("declaration", {}).get("name") == "kleur"
                and updates[0].get("baseline") == "4.1.4" and updates[0].get("target") == "4.1.5",
                "Prepared report differs from the exact Kleur update.")
        patch_bytes = patch.read_bytes()
        require(hashlib.sha256(patch_bytes).hexdigest() == report.get("patch_sha256"),
                "Prepared patch digest differs from its report.")
        target = workspace / "target.json"
        report_path = workspace / "report.json"
        write_json(target, target_descriptor(repo, runner.app_id, runner.bot_id))
        report_path.write_text(json.dumps(report), encoding="utf-8")
        delivery = ["--path", str(consumer), "--target", str(target), "--report", str(report_path), "--patch", str(patch)]
        status, preview = command_json([runner.upkeep, "github-preview", *delivery])
        require(status == 0 and preview.get("publication") == "eligible",
                "Exact prepared Kleur proposal is no longer eligible.")
        write_token = runner.token(REPOSITORY_ID, {"contents": "write", "pull_requests": "write"})
        try:
            env = runner.authorized_environment(repo, write_token)
            status, result = command_json([runner.upkeep, "github-publish", *delivery, "--persist-state"], env)
            require(status == 0, "Receipt-bound canary publication failed.")
            outcome = result.get("observation", {}).get("outcome")
            require(outcome in {"created", "existing", "reconciled"},
                    "Canary publication was deferred or ambiguous.")
            return outcome
        finally:
            revoke(write_token)


def sync_kleur(runner: Runner, repo: dict, number: int) -> str:
    token = runner.token(REPOSITORY_ID, {"contents": "write", "pull_requests": "read"})
    try:
        fixed_repo(token)
        pr = api(f"/repos/{REPOSITORY}/pulls/{number}", token)
        require(pr.get("state") == "open" and pr.get("draft") is True
                and pr.get("user", {}).get("id") == BOT_ID
                and pr.get("head", {}).get("repo", {}).get("id") == REPOSITORY_ID
                and pr.get("base", {}).get("ref") == "main"
                and pr.get("title") == "chore(deps): Update kleur from 4.1.4 to 4.1.5",
                "Requested PR is not the exact active Kleur canary draft.")
        files = api(f"/repos/{REPOSITORY}/pulls/{number}/files?per_page=100", token)
        require(isinstance(files, list) and sorted(item.get("filename") for item in files)
                == ["package-lock.json", "package.json"],
                "Requested Kleur draft changes unexpected files.")
        main = ref(token, "main")
        current = commit(token, main)
        parents = current.get("parents", [])
        require(current.get("tree", {}).get("sha") == ADVANCE_TREE and len(parents) == 1,
                "Protected canary main is not the reviewed base-advance commit.")
        fixture_merge = commit(token, parents[0].get("sha", ""))
        require(fixture_merge.get("tree", {}).get("sha") == FIXTURE_TREE
                and len(fixture_merge.get("parents", [])) == 1
                and fixture_merge["parents"][0].get("sha") == FIXTURE_PARENT,
                "Protected canary main history differs from the reviewed fixture sequence.")
        with tempfile.TemporaryDirectory(prefix="upkeep-refresh-sync-") as directory:
            target = Path(directory) / "target.json"
            write_json(target, target_descriptor(repo, runner.app_id, runner.bot_id))
            env = runner.authorized_environment(repo, token)
            status, result = command_json([runner.upkeep, "github-sync", "--target", str(target),
                                           "--pull-request", str(number)], env)
            require(status == 0 and result.get("outcome") in {"synchronized", "reconciled", "current"},
                    "Receipt-bound canary synchronization was not verified.")
            return result["outcome"]
    finally:
        revoke(token)


def run() -> int:
    phase = os.environ.get("UPKEEP_QUALIFICATION_PHASE", "")
    require(phase in PHASES, "Unknown qualification phase.")
    key = os.environ.pop("UPKEEP_PRIVATE_KEY", "")
    require(bool(key), "Missing trusted GitHub App key.")
    app_id = parse_id("UPKEEP_APP_ID")
    bot_id = parse_id("UPKEEP_BOT_ID")
    require(app_id == APP_ID and bot_id == BOT_ID, "Unexpected GitHub App or bot identity.")
    signed = jwt(app_id, key)
    installation_record = api(f"/users/{OWNER}/installation", signed)
    require(installation_record.get("app_id") == APP_ID
            and installation_record.get("account", {}).get("id") == 168067651
            and installation_record.get("suspended_at") is None
            and type(installation_record.get("id")) is int,
            "Unexpected trusted App installation.")
    runner = Runner(app_id, bot_id, installation_record["id"], key, os.environ["UPKEEP_BINARY"])
    probe = runner.token(REPOSITORY_ID, {"contents": "read"})
    try:
        repo = fixed_repo(probe)
    finally:
        revoke(probe)
    if phase == "open-fixture":
        outcome = open_fixture(runner)
    elif phase == "publish-kleur":
        outcome = prepare_kleur(runner, repo)
    elif phase == "open-base-advance":
        outcome = open_base_advance(runner)
    else:
        number = os.environ.get("UPKEEP_QUALIFICATION_PR", "")
        require(re.fullmatch(r"[1-9][0-9]{0,8}", number) is not None, "Invalid qualification PR number.")
        outcome = sync_kleur(runner, repo, int(number))
    # Never print private repository names, PR numbers, patches or report contents.
    print(f"GitHub private canary qualification: {phase} {outcome}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(run())
    except (SchedulerError, OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError):
        print("GitHub private canary qualification did not establish the requested result.")
        raise SystemExit(1)
