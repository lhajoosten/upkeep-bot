"""Run the RC3 test on the frozen fixture on one private repository. Never log consumer output."""
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
FIXTURES = HERE.parent / ".github" / "upkeep-rc3"
IMAGE = "lhajoosten/upkeep-bot@sha256:dc7eae43da3838abde2344c476e9261fc47fd3e61d3d32c5013795da547edd0f"
LANDING = "c831c3cf609e65fafdb15a52d11e2be9e0996a7c"
BASE = "40fbfd9198a64a9976ea1965498a07820a97005a"
NAME_HASH = "6450feed98d52921f01caf896324ac9d9f4a7e67d39d93ba44827226b9ac83c1"
APP, BOT, OWNER, REPO = 6211988, 368993582, 168067651, 1519624821
WRITE = {"contents": "write", "pull_requests": "write"}
CANDIDATE = Path("/tmp/upkeep-candidate-505ad91")
BINARY_SHA = "e307f757a7f8961c225a3c888d493efab9185764ec2b828780d6dce84cf1c15a"
BASES = {
    "npm": "9de72dcc9104195acb077909448e6cb5e3e22544",
    "uv": "6188a853130bf0000b61026caf24b6d83ee784c8",
    "cargo": "cb25c36a3960e7dd650cce88350f0951a740b8d0"
}
EVIDENCE = {
    "npm": ("72a6d683376ec9b8712a6c0e8cf6775fdebdfa06cd8009a0bd0e46125ef3610e",
            "979bb813797f649fba6edb188513316354fb903a24972691a95b0c556285b076"),
    "uv": ("c36192dc117790518ef15eeaf53f3006c8f05a2a6e7ec06255a894bfbc1eba1a",
            "51a7c9cc086705ae0a49166d5dd9d0e24cdd38d5678090404a9bb7c713a88049"),
    "cargo": ("b28999bf094881d82f2b013769297208ba4d342fed0a7c582d5d656f04e58fe1",
            "fcc903f63b122fa72a9e5c689956b6c770e4507e33560addbd8b00d534ef8bbf"),
}


def branch(group):
    return "qualification/cve-" + group + "-rc3"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def require(condition):
    if not condition:
        raise ValueError("Canary guard rejected the operation")


require(sha((HERE / "github_scheduler.py").read_bytes()) ==
        "27478d2b14e6dd2d5cc4b7acb67e75e90d5ed4a424059a99d7e340a4fea9d9c0")
sys.path.append(str(HERE))
import github_scheduler as gh


def issue():
    signed = gh.jwt(APP, os.environ.pop("UPKEEP_PRIVATE_KEY"))
    install = gh.api("/users/lhajoosten/installation", signed)
    require(install["app_id"] == APP and install["account"]["id"] == OWNER
            and install["suspended_at"] is None and type(install["id"]) is int)
    return gh.api(f"/app/installations/{install['id']}/access_tokens", signed, "POST",
                  {"repository_ids": [REPO], "permissions": WRITE})


def validate(grant, listing):
    require({"metadata": "read", **grant["permissions"]} == {**WRITE, "metadata": "read"})
    remaining = dt.datetime.fromisoformat(grant["expires_at"]) - dt.datetime.now(dt.timezone.utc)
    require(300 < remaining.total_seconds() <= 3660)
    require(listing["total_count"] == 1 and len(listing["repositories"]) == 1)
    repo = listing["repositories"][0]
    require(repo["id"] == REPO and repo["private"] is True and repo["owner"]["id"] == OWNER
            and repo["default_branch"] == "main" and sha(repo["full_name"].encode()) == NAME_HASH)
    return repo


def execute(args, **options):
    options.setdefault("env", {"PATH": "/usr/bin:/bin", "HOME": "/nonexistent"})
    return subprocess.run(args, check=True, capture_output=True, timeout=90, **options).stdout


def check_image():
    info = json.loads(execute(["docker", "image", "inspect", IMAGE]))[0]
    labels = info["Config"]["Labels"]
    require(IMAGE in info["RepoDigests"] and labels["org.opencontainers.image.revision"] == LANDING
            and labels["org.opencontainers.image.version"] == "1.0.0-rc.2"
            and (info["Os"], info["Architecture"]) == ("linux", "amd64"))


def evidence(root, group):
    # Preserve Git's single-space context lines and verify the original bytes.
    report = (FIXTURES / f"github.{group}.report.json").read_bytes()
    patch = "".join(json.loads((FIXTURES / f"github.{group}.patch.json").read_bytes())).encode()
    require((sha(report), sha(patch)) == EVIDENCE[group])
    directory = root / group
    directory.mkdir(exist_ok=True)
    (directory / "prepared.json").write_bytes(report)
    (directory / "update.patch").write_bytes(patch)
    return directory


def invoke(root, group, token=None):
    # The scratch image needs only Git and its shared libraries for patch verification.
    args = ["docker", "run", "--rm", "--pull=never", "--read-only", "--cap-drop=ALL",
            "--security-opt=no-new-privileges", "--user", f"{os.getuid()}:{os.getgid()}",
            "--tmpfs", "/tmp:rw,nosuid,nodev,noexec,mode=1777,size=128m"]
    libs = ("/usr/bin/git", "/lib64/ld-linux-x86-64.so.2", "/lib/x86_64-linux-gnu/libc.so.6",
            "/lib/x86_64-linux-gnu/libz.so.1", "/lib/x86_64-linux-gnu/libpcre2-8.so.0")
    mounts = [(p, p) for p in libs] + [(CANDIDATE, "/candidate"),
                                       (root / "repo", "/workspace"), (evidence(root, group), "/evidence"),
                                       (root / "target.json", "/target.json")]
    for path, dest in mounts:
        args += ["--mount", f"type=bind,src={path},dst={dest},readonly"]
    env = {"PATH": "/usr/bin:/bin", "HOME": "/nonexistent"}
    if token:
        auth = dict(TOKEN=token, APP_ID=APP, BOT_ID=BOT, REPOSITORY_ID=REPO, TARGET_REF="refs/heads/" + branch(group))
        for name, value in auth.items():
            env["UPKEEP_GITHUB_" + name] = str(value)
            args += ["--env", "UPKEEP_GITHUB_" + name]
    else:
        args += ["--network", "none"]
    args += ["--entrypoint", "/candidate", IMAGE, "github-publish" if token else "github-preview", "--target", "/target.json",
             "--report", "/evidence/prepared.json", "--patch", "/evidence/update.patch"]
    return json.loads(execute(args, env=env))


def verify_refs(pr, proposal, review, group):
    base, head = pr["base"], pr["head"]
    require(base["repo"]["id"] == REPO and base["ref"] == branch(group) and base["sha"] == BASES[group])
    require(head["repo"]["id"] == REPO and head["sha"] == review["head"]
            and head["ref"] == review["source"] == proposal["head"])


def readback(api, proposal, receipt, group):
    review = receipt["review"]
    number = receipt["pull_request"]
    require(type(number) is int and number > 0 and review["id"] == number)
    pr = api(f"/pulls/{number}")
    require(pr["state"] == "open" and pr["draft"] is True)
    require(pr["user"]["id"] == BOT and pr["user"]["type"] == "Bot")
    require(pr["title"] == proposal["title"] and pr["body"] == proposal["body"])
    verify_refs(pr, proposal, review, group)
    require(api("/git/ref/heads/" + branch(group))["object"]["sha"] == BASES[group])
    require(api("/git/ref/heads/" + proposal["head"])["object"]["sha"] == review["head"])


def exercise(root, repo, token):
    def api(path):
        return gh.api("/repos/" + repo["full_name"] + path, token)

    require(api("/git/ref/heads/main")["object"]["sha"] == BASE)
    previews = {}
    for group, base in BASES.items():
        folder = root / group
        folder.mkdir()
        require(api("/git/ref/heads/" + branch(group))["object"]["sha"] == base)
        gh.checkout(repo, token, folder / "repo", base)
        require(execute(["git", "-C", folder / "repo", "rev-parse", "HEAD"]).decode().strip() == base)
        target = dict(owner="lhajoosten", repository=repo["full_name"].split("/")[1], repository_id=REPO,
                      app_id=APP, bot_id=BOT, branch=branch(group), rollout={"mode": "publish"})
        (folder / "target.json").write_text(json.dumps(target))
        preview = invoke(folder, group)
        require(preview["expected_base"] == base and preview["patch_sha256"] == EVIDENCE[group][1]
                and preview["pull_request"]["draft"] is True and preview["pull_request"]["base"] == branch(group))
        previews[group] = preview
    for group, preview in previews.items():
        first = invoke(root / group, group, token)["observation"]
        require(first["outcome"] in ("created", "existing", "reconciled"))
        readback(api, preview["pull_request"], first, group)
        again = invoke(root / group, group, token)["observation"]
        require(again["outcome"] == "existing" and again["review"] == first["review"])
        readback(api, preview["pull_request"], again, group)
        print(group, "verified one draft and identical replay", sha(json.dumps(first["review"], sort_keys=True).encode()))


def run():
    grant = issue()
    token = grant["token"]
    try:
        repo = validate(grant, gh.api("/installation/repositories?per_page=100", token))
        with tempfile.TemporaryDirectory() as directory:
            exercise(Path(directory), repo, token)
    finally:
        gh.revoke(token)


if __name__ == "__main__":
    try:
        require(CANDIDATE.is_file() and not CANDIDATE.is_symlink() and sha(CANDIDATE.read_bytes()) == BINARY_SHA)
        check_image()
        run()
    except Exception:
        sys.exit("Canary failed. Inspect the private target and token revocation before retrying.")
