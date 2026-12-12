import json
import tempfile
import unittest
from dataclasses import asdict
from pathlib import Path

from scripts import audit_workflow_pins as audit


class WorkflowPinAuditTests(unittest.TestCase):
    def test_release_cycle_and_proposal_verifier_share_one_pinned_revision(self):
        uses = audit.find_reusable_workflow_uses(Path(__file__).resolve().parents[1])
        provider = [
            use for use in uses
            if (use.owner, use.repo) == ("lhajoosten", "rolling-release")
        ]
        self.assertCountEqual(
            [use.workflow_path for use in provider],
            ["release-cycle.yaml", "release-quality.yaml", "pr-title.yml"],
        )
        self.assertTrue(all(use.pinned for use in provider))
        # The read-only title check can advance without upgrading the release writer.
        release_refs = {use.ref for use in provider if use.workflow_path != "pr-title.yml"}
        self.assertEqual(len(release_refs), 1)

    def test_reports_reusable_workflow_refs_and_pin_state(self):
        fixture = (
            Path(__file__).parent
            / "fixtures"
            / "github-workflows"
            / "rolling-release.yml"
        )
        pinned = (
            "name: Source complexity\n\n"
            "on: [workflow_dispatch]\n\n"
            "jobs:\n"
            "  complexity:\n"
            "    uses: lhajoosten/lint-gate/.github/workflows/source-complexity.yml@97e2e519ec909fba3b4f32e9b53cd55a2592085a # v0.2.0\n"
        )

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            workflows = root / ".github" / "workflows"
            workflows.mkdir(parents=True)
            (workflows / "rolling-release.yml").write_text(
                fixture.read_text(encoding="utf-8"), encoding="utf-8"
            )
            (workflows / "source-complexity.yml").write_text(pinned, encoding="utf-8")

            uses = audit.find_reusable_workflow_uses(root)
            payload = json.loads(json.dumps([asdict(entry) for entry in uses]))

        self.assertEqual(len(payload), 2)
        self.assertEqual(payload[0]["file"], ".github/workflows/rolling-release.yml")
        self.assertFalse(payload[0]["pinned"])
        self.assertEqual(payload[0]["ref"], "v0.10.1")
        self.assertEqual(payload[1]["file"], ".github/workflows/source-complexity.yml")
        self.assertTrue(payload[1]["pinned"])


if __name__ == "__main__":
    unittest.main()
