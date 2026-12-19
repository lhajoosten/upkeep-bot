"""Offline image evidence contract and interrupted Azure delivery through the native CLI."""

import difflib
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

from rehearse_azure_publish import RehearsalRuntime, RehearsalDelivery, publish


def sha(data):
    return hashlib.sha256(data).hexdigest()


def write(path, data):
    path.write_text(json.dumps(data))


def checkout(repo, contents):
    repo.mkdir()
    (repo / "Dockerfile").write_text(contents)
    subprocess.run(["git", "init", "-q", "--template="], cwd=repo, check=True)
    subprocess.run(["git", "add", "Dockerfile"], cwd=repo, check=True)
    subprocess.run(["git", "-c", "user.name=Replay", "-c", "user.email=replay@example.invalid",
                    "-c", "commit.gpgsign=false", "commit", "-qm", "base"], cwd=repo, check=True)
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()


def scan(package, version, image, ids):
    installed = f"{package}@{version}"
    return {
        "SchemaVersion": 2, "ArtifactType": "container_image", "Trivy": {"Version": "0.77.0"},
        "Metadata": {"ImageID": image, "ImageConfig": {"os": "linux", "architecture": "amd64"}},
        "Results": [{
            "Class": "os-pkgs", "Packages": [{"ID": installed, "Name": package, "Version": version}],
            "Vulnerabilities": [{"PkgID": installed, "PkgName": package, "InstalledVersion": version,
                                 "Severity": "HIGH", "VulnerabilityID": key} for key in ids],
        }],
    }


def setup(root, package, old, new, source):
    updated = source.replace(old, new)
    bundle = root / "operator"
    bundle.mkdir()
    patch = bundle / "update.patch"
    patch.write_text("".join(difflib.unified_diff(
        source.splitlines(True), updated.splitlines(True), "a/Dockerfile", "b/Dockerfile")))
    approval = {
        "schema_version": 1, "base_revision": checkout(root / "repo", source),
        "from": old, "to": new, "patch_sha256": sha(patch.read_bytes()),
        "snapshot": {"platform": "linux/amd64", "database_sha256": "c" * 64,
                     "scanner_sha256": "e" * 64, "scanner_version": "0.77.0"},
        "targets": [package + ":TEST-1"], "allow_residual": [package + ":TEST-2"],
        "allow_introduced": [package + ":TEST-3"],
    }
    for phase, text, version, ids in [("before", source, "1.0", ["TEST-1", "TEST-2"]),
                                      ("after", updated, "1.1", ["TEST-2", "TEST-3"])]:
        image = "sha256:" + sha(phase.encode())
        approval[phase + "_image"] = image
        path = bundle / f"{phase}.json"
        write(path, scan(package, version, image, ids))
        write(bundle / f"{phase}.receipt.json", {
            "base_revision": approval["base_revision"], "image": image, "snapshot": approval["snapshot"],
            "patch_sha256": approval["patch_sha256"] if phase == "after" else None,
            "dockerfile_sha256": sha(text.encode()), "smoke_passed": True, "scan_sha256": sha(path.read_bytes()),
        })
    write(bundle / "approval.json", approval)
    return bundle


def rejection_cases(args, bundle, package):
    for filename, field, value in [
        ("approval", "targets", [package + ":TEST-2"]),
        ("approval", "allow_residual", []), ("approval", "allow_introduced", []),
        ("approval", "patch_sha256", "d" * 64), ("approval", "base_revision", "a" * 40),
        ("after.receipt", "smoke_passed", False), ("after.receipt", "dockerfile_sha256", "f" * 64),
        ("before.receipt", "image", "sha256:" + "e" * 64),
        ("before.receipt", "snapshot.platform", "linux/arm64"),
        ("after.receipt", "snapshot.database_sha256", "9" * 64),
        ("after.receipt", "snapshot.scanner_sha256", "9" * 64),
        ("after.receipt", "snapshot.scanner_version", "0.77.1"),
        ("after", "Metadata.ImageID", "sha256:" + "a" * 64),
        ("before", "Metadata.ImageConfig.architecture", "arm64"),
        ("after", "Trivy.Version", "0.77.1"), ("after", "Results", []),
    ]:
        path = bundle / (filename + ".json")
        original = path.read_bytes()
        data = json.loads(original)
        fields = field.split(".")
        owner = data
        for key in fields[:-1]:
            owner = owner[key]
        owner[fields[-1]] = value
        write(path, data)
        receipt = bundle / (filename + ".receipt.json")
        if receipt.exists():
            prior = receipt.read_bytes()
            write(receipt, {**json.loads(prior), "scan_sha256": sha(path.read_bytes())})
        denied = subprocess.run(args, capture_output=True)
        assert denied.returncode == 5 and not denied.stdout, (filename, field, denied)
        path.write_bytes(original)
        if receipt.exists():
            receipt.write_bytes(prior)


def rpm_identity(args, bundle):
    # Reduced from Trivy 0.77.0 against the official AlmaLinux 9.9 minimal image.
    report = bundle / "before.json"
    receipt = bundle / "before.receipt.json"
    original = report.read_bytes()
    saved = receipt.read_bytes()
    data = json.loads(original)
    result = data["Results"][0]
    result["Type"] = "alma"
    rpm = {"Name": "openssl-libs", "ID": "openssl-libs@3.5.9-1.el9_9.x86_64", "Epoch": 1,
           "Release": "1.el9_9", "Version": "3.5.9", "Arch": "x86_64", "AnalyzedBy": "rpm"}
    key = {"Name": "gpg-pubkey", "ID": "gpg-pubkey@b86b3716-61e69f29.", "Arch": "None",
           "Release": "61e69f29", "Version": "b86b3716", "AnalyzedBy": "rpm"}
    finding = {"PkgID": rpm["ID"], "PkgName": rpm["Name"], "InstalledVersion": "1:3.5.9-1.el9_9",
               "Severity": "HIGH", "VulnerabilityID": "CVE-2026-107493"}
    result["Packages"] = [rpm, key]
    result["Vulnerabilities"] = [finding, {**finding, "VulnerabilityID": "TEST-2"}]
    approval = bundle / "approval.json"
    policy = approval.read_bytes()
    write(approval, {**json.loads(policy), "targets": ["openssl-libs:CVE-2026-107493"]})
    for owner, field, value in [(rpm, "Arch", "aarch64"), (rpm, "ID", "openssl-libs@1:3.5.9-1.el9_9"),
                                (finding, "InstalledVersion", "3.5.9-1.el9_9"),
                                (finding, "PkgID", "openssl-libs@3.5.9-1.el9_9.noarch"), (None, None, None)]:
        if owner is not None:
            prior, owner[field] = owner[field], value
        write(report, data)
        write(receipt, {**json.loads(saved), "scan_sha256": sha(report.read_bytes())})
        attempt = subprocess.run(args, capture_output=True)
        if owner is None:
            assert attempt.returncode == 0, attempt.stderr
            assert json.loads(attempt.stdout)["cleared"] == ["openssl-libs:CVE-2026-107493"]
        else:
            assert attempt.returncode == 5 and not attempt.stdout, attempt
            owner[field] = prior
    report.write_bytes(original)
    receipt.write_bytes(saved)
    approval.write_bytes(policy)


def check_source(args, bundle, source):
    changed = source.read_bytes()
    source.write_bytes(changed + b"# unapproved edit\n")
    stale = subprocess.run(args, capture_output=True)
    assert stale.returncode == 5 and not stale.stdout
    source.write_bytes(changed)

    # Even a receipt with the correct patch hash cannot authorize extra edits.
    patch = bundle / "update.patch"
    approval = bundle / "approval.json"
    receipt = bundle / "after.receipt.json"
    saved = {file: file.read_bytes() for file in [patch, approval, receipt]}
    lines = saved[patch].splitlines(True)
    index = next(i for i, line in enumerate(lines) if line.startswith((b"+ARG", b"+FROM")))
    lines[index] = lines[index].rstrip() + b" unexpected\n"
    patch.write_bytes(b"".join(lines))
    for file in (approval, receipt):
        write(file, {**json.loads(saved[file]), "patch_sha256": sha(patch.read_bytes())})
    extra = subprocess.run(args, capture_output=True)
    assert extra.returncode == 5 and not extra.stdout and b"patch result differs" in extra.stderr, extra
    for file, contents in saved.items():
        file.write_bytes(contents)


def deliver(cli, root, bundle):
    repo, patch = root / "repo", bundle / "update.patch"
    target = root / "azure.json"
    write(target, {"organization": "fixture", "project_id": "00000000-0000-4000-8000-000000000001",
                   "repository_id": "00000000-0000-4000-8000-000000000002", "branch": "main",
                   "rollout": {"mode": "publish", "ecosystems": ["dockerfile"]}})
    args = ["--path", repo, "--runtime-evidence", bundle, "--patch", patch]
    result = subprocess.check_output([cli, "prepare-runtime", *args])
    report = bundle / "prepared.json"
    report.write_bytes(result)
    preview = json.loads(subprocess.check_output([cli, "azure-preview", *args,
                                                  "--report", report, "--target", target]))
    assert preview["files"] == ["Dockerfile"]
    body = preview["pull_request"]["description"]
    assert all(text in body for text in ["Cleared", "Residual", "Introduced", sha(result)])
    publish(RehearsalRuntime(None, runtime_cli=cli), bundle, repo, RehearsalDelivery(target, preview, patch))
    return json.loads(result)


def main(cli):
    old = "nginx:1.30.4-alpine@sha256:" + "1" * 64
    new = "nginx:1.30.9-alpine@sha256:" + "2" * 64
    for package, source, before, after in [
        ("nginx", f"FROM {old}\n", old, new),
        ("openssl-libs", f"FROM {old}\n", old, new),
        ("openssl", f"FROM {old}\nARG OPENSSL_VERSION=1.0\nRUN apt-get install openssl=${{OPENSSL_VERSION}}\n", "OPENSSL_VERSION=1.0", "OPENSSL_VERSION=1.1"),
    ]:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundle = setup(root, package, before, after, source)
            args = [cli, "prepare-runtime", "--path", root / "repo",
                    "--runtime-evidence", bundle, "--patch", bundle / "update.patch"]
            rejection_cases(args, bundle, package)
            check_source(args, bundle, root / "repo" / "Dockerfile")
            if package == "openssl-libs":
                rpm_identity(args, bundle)
            report = deliver(cli, root, bundle)
            assert report["cleared"] == [package + ":TEST-1"]
            assert report["residual"] == [package + ":TEST-2"]
            assert report["introduced"] == [package + ":TEST-3"]
            print(package, "runtime verification and duplicate-safe Azure replay passed")


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
