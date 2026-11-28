"""Exercise Upkeep's public advisory workflow using a synthetic Docker boundary."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap


def invoke(command, cwd, **kwargs):
    return subprocess.run(command, cwd=cwd, capture_output=True, text=True, **kwargs)


def target_result(repo, root, env, binary, actual_version):
    patch = root / f"{actual_version}.patch"
    result = invoke(
        [
            binary, "prepare", "--plan", str(root / "plan.json"), "--manifest", "package.json",
            "--group", "dependencies", "--package", "widget", "--target", "1.0.1+07",
            "--resolver-image", "sha256:" + "1" * 64,
            "--scanner-image", "sha256:" + "2" * 64,
            "--resolver-cache", str(root / "cache"), "--output", str(patch), "--delivery-report",
        ],
        repo,
        env={**env, "UPKEEP_ADVISORY_REVIEW_RESOLUTION": actual_version},
    )
    print(f"Prepare {actual_version}: exit {result.returncode}, {result.stderr.strip()}")
    return result, patch


def replay(binary):
    with tempfile.TemporaryDirectory(prefix="upkeep-sol-advisory-review-") as directory:
        root = Path(directory)
        repo = root / "repo"
        repo.mkdir()
        (root / "cache").mkdir()
        (root / "state").mkdir()
        stub = root / "docker"
        stub.write_text(textwrap.dedent("""\
            #!/usr/bin/python3
            import hashlib, json, os, pathlib, sys
            _, _, operation, *args = sys.argv[1:]
            state = pathlib.Path(os.environ["UPKEEP_ADVISORY_REVIEW_STUB"])
            if operation == "create":
                mounts = [arg for arg in args if arg.startswith("type=bind,src=")]
                paths = {m.split(",")[2][4:]: m.split(",")[1][4:] for m in mounts}
                container = hashlib.sha256(repr(args).encode()).hexdigest()
                (state / container).write_text(json.dumps(paths))
                print(container)
            elif operation == "start":
                paths = json.loads((state / args[0]).read_text())
                work = pathlib.Path(paths["/work"])
                lockfile = work / "package-lock.json"
                lock = json.loads(lockfile.read_text())
                packages = lock["packages"]
                if "/report.json" not in paths:
                    manifest = json.loads((work / "package.json").read_text())
                    packages[""]["dependencies"] = manifest["dependencies"]
                    packages["node_modules/widget"]["version"] = os.environ["UPKEEP_ADVISORY_REVIEW_RESOLUTION"]
                    packages["node_modules/inner"]["version"] = "2.0.0"
                    lockfile.write_text(json.dumps(lock) + "\\n")
                else:
                    widget = packages["node_modules/widget"]["version"]
                    inner = packages["node_modules/inner"]["version"]
                    before = widget == "1.0.0+07"
                    ids = [{"VulnerabilityID": "TEST-FIX", "PkgName": "widget", "InstalledVersion": widget, "FixedVersion": "1.0.1+07", "Severity": "HIGH"}] if before else [
                        {"VulnerabilityID": "TEST-TRANSITIVE", "PkgName": "inner", "InstalledVersion": inner, "Severity": "CRITICAL", "FixedVersion": ""}]
                    if not before and os.environ.get("UPKEEP_ADVISORY_REVIEW_PERSIST") == "1":
                        ids.append({"VulnerabilityID": "TEST-FIX", "PkgName": "widget", "InstalledVersion": widget, "FixedVersion": "1.0.1+07", "Severity": "HIGH"})
                    if not before:
                        ids.extend({"VulnerabilityID": f"GHSA-2026-ABCD-{i:04d}", "PkgName": "other", "InstalledVersion": "2.0.0", "Severity": "HIGH"} for i in range(20))
                    report = {"SchemaVersion": 2, "ArtifactType": "filesystem", "Results": [{"Target": "package-lock.json", "Class": "lang-pkgs", "Type": "npm", "Packages": [{"Name": "widget", "Version": widget}, {"Name": "inner", "Version": inner}, {"Name": "other", "Version": "2.0.0"}], "Vulnerabilities": ids}]}
                    pathlib.Path(paths["/report.json"]).write_text(json.dumps(report))
                print(args[0])
            elif operation == "wait":
                print(0)
            """))
        stub.chmod(0o755)
        (repo / ".upkeep").mkdir()
        (repo / ".upkeep/azure.json").write_text(json.dumps({"organization": "example", "project_id": "00000000-0000-4000-8000-000000000001", "repository_id": "00000000-0000-4000-8000-000000000002", "branch": "main"}))
        manifest = {"name": "demo", "dependencies": {"widget": "1.0.0+07", "other": "2.0.0"}}
        (repo / "package.json").write_text(json.dumps(manifest) + "\n")
        lock = {
            "lockfileVersion": 3,
            "packages": {
                "": manifest,
                "node_modules/widget": {"version": "1.0.0+07", "dependencies": {"inner": "*"}},
                "node_modules/inner": {"version": "1.0.0+07"},
                "node_modules/other": {"version": "2.0.0"},
            },
        }
        (repo / "package-lock.json").write_text(json.dumps(lock) + "\n")
        base = {
            "SchemaVersion": 2,
            "ArtifactType": "filesystem",
            "Results": [{
                "Target": "package-lock.json", "Class": "lang-pkgs", "Type": "npm",
                "Packages": [
                    {"Name": "widget", "Version": "1.0.0+07"},
                    {"Name": "inner", "Version": "1.0.0+07"},
                    {"Name": "other", "Version": "2.0.0"},
                ],
                "Vulnerabilities": [{
                    "PkgName": "widget", "InstalledVersion": "1.0.0+07", "Severity": "HIGH",
                    "VulnerabilityID": "TEST-FIX", "FixedVersion": "1.0.1+07",
                }],
            }],
        }
        (root / "baseline.json").write_text(json.dumps(base))
        env = {
            **os.environ,
            "PATH": f"{root}:" + os.environ["PATH"],
            "UPKEEP_ADVISORY_REVIEW_STUB": str(root / "state"),
        }
        for command in [
            ["init", "-q"],
            ["add", "."],
            ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
             "-c", "commit.gpgsign=false", "commit", "-qm", "fixture"],
        ]:
            invoke(["git", *command], repo, check=True)
        catalog = {"npm": {"widget": {
            "name": "widget", "versions": {"1.0.1+07": {}},
            "time": {"1.0.1+07": "2024-01-01T00:00:00Z"},
        }}}
        ordinary_catalog = {"npm": {**catalog["npm"], "other": {"name": "other", "versions": {"2.0.0": {}}, "time": {"2.0.0": "2024-01-01T00:00:00Z"}}}}
        ordinary = invoke([binary, "plan", "--stdin", "--format", "json"], repo,
                          input=json.dumps(ordinary_catalog), check=True)
        widget_entry = next(e for e in json.loads(ordinary.stdout)["entries"] if e["declaration"]["name"] == "widget")
        assert widget_entry["baseline"] == "1.0.0+07"
        (root / "ordinary.json").write_text(ordinary.stdout)
        ordinary_patch = root / "ordinary.patch"
        ordinary_result = invoke([binary, "prepare", "--plan", str(root / "ordinary.json"),
            "--manifest", "package.json", "--group", "dependencies", "--package", "widget",
            "--target", "1.0.1+07", "--resolver-image", "sha256:" + "1" * 64,
            "--resolver-cache", str(root / "cache"), "--output", str(ordinary_patch)], repo,
            env={**env, "UPKEEP_ADVISORY_REVIEW_RESOLUTION": "1.0.1+07"})
        running_as_root = sys.platform == "linux" and os.geteuid() == 0
        if running_as_root:
            assert ordinary_result.returncode == 5, ordinary_result.stderr
            assert "run preparation as an unprivileged host user" in ordinary_result.stderr
            assert not ordinary_result.stdout and not ordinary_patch.exists()
            assert not list((root / "state").iterdir())
        else:
            assert ordinary_result.returncode == 0, ordinary_result.stderr
            assert ordinary_patch.exists()
        plan = invoke(
            [binary, "plan", "--stdin", "--format", "json", "--trivy-report", str(root / "baseline.json")],
            repo,
            input=json.dumps(catalog),
            check=True,
        )
        planned = json.loads(plan.stdout)
        assert planned["entries"][0]["baseline"] == "1.0.0+07"
        assert [(entry.get("target"), entry.get("reported_fix_for")) for entry in planned["entries"]] == [
            ("1.0.1+07", ["TEST-FIX"]),
        ]
        (root / "plan.json").write_text(plan.stdout)
        if running_as_root:
            result, patch = target_result(repo, root, env, binary, "1.0.1+07")
            assert result.returncode == 5, result.stderr
            assert "run preparation as an unprivileged host user" in result.stderr
            assert not result.stdout and not patch.exists()
            assert not list((root / "state").iterdir())
            assert not invoke(["git", "status", "--porcelain"], repo, check=True).stdout
            return
        for actual_version in ["1.0.1+07", "1.0.1+7"]:
            result, patch = target_result(repo, root, env, binary, actual_version)
            if actual_version.endswith("+7"):
                assert result.returncode != 0 and not patch.exists() and not result.stdout
                continue
            assert result.returncode == 0, result.stderr
            report = json.loads(result.stdout)
            staged = json.loads(report["files"]["package-lock.json"]["content"])["packages"]
            check = report["security"]["checks"][0]
            assert check["target"] == "1.0.1+07" and "TEST-FIX" in check["cleared"]
            assert staged["node_modules/widget"]["version"] == actual_version
            receipt = root / "receipt.json"
            receipt.write_text(result.stdout)
            rendered = invoke(
                [binary, "render-pr", "--report", str(receipt), "--patch", str(patch)],
                repo,
                check=True,
            )
            transitive_in_receipt = "TEST-TRANSITIVE" in result.stdout
            transitive_in_pr = "TEST&#45;TRANSITIVE" in rendered.stdout
            print(f"Claimed {check['target']}, actual {actual_version}. Critical transitive finding "
                  f"in receipt: {transitive_in_receipt}. In PR: {transitive_in_pr}.")
            assert transitive_in_receipt and transitive_in_pr

        for persistent in [False, True]:
            output = root / ("failed-run" if persistent else "successful-run")
            result = invoke([binary, "azure-prepare-run", "--plan", str(root / "plan.json"),
                "--resolver-image", "sha256:" + "1" * 64,
                "--scanner-image", "sha256:" + "2" * 64,
                "--resolver-cache", str(root / "cache"), "--creation-budget", "1",
                "--output", str(output)], repo,
                env={**env, "UPKEEP_ADVISORY_REVIEW_RESOLUTION": "1.0.1+07",
                     "UPKEEP_ADVISORY_REVIEW_PERSIST": "1" if persistent else "0"})
            if persistent:
                assert result.returncode == 5 and "persists after resolution" in result.stderr, result.stderr
                assert not output.exists()
            else:
                assert result.returncode == 0, result.stderr
                run = json.loads((output / "run.json").read_text())
                assert len(run["candidates"]) == 1
                receipt = json.loads((output / "candidate-0.json").read_text())
                assert receipt["security"]["scanner_image"] == "sha256:" + "2" * 64
                assert receipt["security"]["checks"][0]["cleared"] == ["TEST-FIX"]
        status = invoke(["git", "status", "--porcelain"], repo, check=True)
        assert not status.stdout


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("upkeep", help="Absolute or relative path to the binary to review")
    arguments = parser.parse_args()
    replay(str(Path(arguments.upkeep).resolve()))
