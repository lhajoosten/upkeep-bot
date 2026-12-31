"""The single RC1 harness landing cannot publish a release or GHCR edge."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

BASE = "45716fe99f65855855c4c4562049062d1b7be476"
WORKFLOWS = Path(__file__).resolve().parents[1] / ".github/workflows"


class CanaryLanding(unittest.TestCase):
    def test_rolling_release_excludes_the_exact_parent(self):
        workflow = (WORKFLOWS / "rolling-release.yml").read_text()
        condition = workflow.split("  release:\n", 1)[1].split("    if: >-\n", 1)[1].split("    permissions:", 1)[0]
        self.assertIn(f"github.event.before && github.event.before != '{BASE}'", condition)
        self.assertIn("github.ref_protected", condition)

    def test_canary_only_runs_from_the_reviewed_squash(self):
        workflow = (WORKFLOWS / "upkeep-rc1-canary.yml").read_text()
        guards, secret = workflow.split("UPKEEP_PRIVATE_KEY:", 1)
        self.assertIn(f'test "$(git rev-parse HEAD^1)" = "{BASE}"', guards)
        self.assertIn("sha256sum -c -", guards)
        self.assertIn("python3 -I -B scripts/github_rc_canary.py", secret)

    def test_container_step_stops_before_any_registry_action(self):
        workflow = (WORKFLOWS / "container-release.yml").read_text()
        step = workflow.split("id: validate\n", 1)[1].split("\n  candidate:", 1)[0]
        self.assertIn("run: |", step)
        script = step.split("run: |\n", 1)[1]
        self.assertIn("if: needs.eligibility.outputs.outcome == 'ready'", workflow)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, code in (("git", 'echo "$PARENT"'), ("python3", "exit 42")):
                path = root / name
                path.write_text("#!/bin/sh\n" + code + "\n")
                path.chmod(0o700)
            for event, parent, status in (("workflow_run", BASE, 0), ("workflow_run", "b"*40, 42),
                                          ("push", BASE, 42)):
                output = root / "output"
                output.write_text("")
                env = dict(PATH=tmp + os.pathsep + "/usr/bin:/bin", PARENT=parent,
                           GITHUB_OUTPUT=str(output), GITHUB_EVENT_NAME=event)
                result = subprocess.run(["bash", "-eo", "pipefail", "-c", script], env=env)
                self.assertEqual(result.returncode, status)
                self.assertEqual(output.read_text(), "outcome=canary\n" if status == 0 else "")
