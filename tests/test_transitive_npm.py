import json
import tempfile
import unittest
from pathlib import Path

from scripts import rehearse_transitive_npm as case


class TransitiveNpmRehearsalTests(unittest.TestCase):
    def test_hosted_fixture_has_only_one_direct_parent_and_no_runner_settings(self):
        with tempfile.TemporaryDirectory() as root:
            repo = Path(root) / "hosted"
            case.fixture(repo)
            self.assertCountEqual(
                [p.name for p in repo.iterdir()],
                ["package.json", "package-lock.json", "upkeep.yaml"],
            )
            manifest = json.loads((repo / "package.json").read_bytes())
            self.assertEqual(manifest["dependencies"], {"lodash-deep": "2.0.0"})
            packages = json.loads((repo / case.LOCK).read_bytes())["packages"]
            self.assertEqual(packages[""], manifest)
            self.assertEqual(
                packages["node_modules/lodash-deep"]["dependencies"],
                {"lodash": ">=3.7.0"},
            )
            self.assertEqual(packages["node_modules/lodash"]["version"], "4.17.23")
            config = (repo / "upkeep.yaml").read_text()
            self.assertIn("pin: 4.18.1", config)
            self.assertNotIn("feeds:", config)
            with self.assertRaises(FileExistsError):
                case.fixture(repo)

    def test_a_clean_scan_must_still_cover_the_updated_child(self):
        packages = [
            {"Name": "lodash-deep", "Version": "2.0.0"},
            {"Name": "lodash", "Version": "4.18.1"},
        ]
        result = {"Target": case.LOCK, "Type": "npm", "Packages": packages}
        report = {"Results": [result]}
        case.verify_scan(report, "4.18.1", {})
        packages.pop()
        with self.assertRaisesRegex(ValueError, "inventory"):
            case.verify_scan(report, "4.18.1", {})

    def test_baseline_requires_both_exact_fixes(self):
        result = {
            "Target": case.LOCK,
            "Type": "npm",
            "Packages": [
                {"Name": "lodash-deep", "Version": "2.0.0"},
                {"Name": "lodash", "Version": "4.17.23"},
            ],
            "Vulnerabilities": [
                {
                    "PkgName": "lodash",
                    "InstalledVersion": "4.17.23",
                    "VulnerabilityID": identifier,
                    "FixedVersion": version,
                }
                for identifier, version in case.FIXES.items()
            ],
        }
        report = {"Results": [result]}
        case.verify_scan(report, "4.17.23", case.FIXES)
        result["Vulnerabilities"][0]["FixedVersion"] = "4.17.24"
        with self.assertRaisesRegex(ValueError, "advisories"):
            case.verify_scan(report, "4.17.23", case.FIXES)

    def test_preview_must_not_claim_the_skipped_fix(self):
        claim = "transitive:lodash-deep patch123 CVE&#45;2026&#45;2950"
        draft = {
            "files": ["package-lock.json"],
            "pull_request": {"isDraft": True, "description": claim},
        }
        case.verify_preview(draft, "patch123")
        draft["pull_request"]["description"] += " CVE-2026-4800"
        with self.assertRaisesRegex(ValueError, "draft claim"):
            case.verify_preview(draft, "patch123")
