"""Verify exact pnpm workspace policy and preflight before online access."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from github_workspace_inputs import WorkspaceSelection
import github_pnpm as pnpm
import github_dependency_publisher as publisher
import github_uv_cache as cache

CANDIDATE = {"kind": "individual", "manifest": "frontend/package.json", "group": "dependencies",
             "package": "ms", "target": "2.1.3"}
DEPENDENCY = {"manifest": "package.json", "group": "dependencies", "name": "ms", "workspace": None,
              "constraint": "2.1.2", "version": "2.1.2", "catalog": None}
POLICY = {"repository_id": 42, "resolver_image": "ghcr.io/lhajoosten/resolver@sha256:" + "a" * 64,
          "approved_base": "b" * 40, "candidate": CANDIDATE, "pnpm_workspace": "frontend",
          "approved_manifests": ["frontend/package.json"], "allow_public_registry": True}


class PnpmPolicyTests(unittest.TestCase):
    def test_seed_and_publisher_require_exact_workspace_scope(self):
        self.assertEqual(cache.approved_policy(json.dumps(POLICY)), POLICY)
        publication = {**POLICY, "cache_image": "ghcr.io/lhajoosten/cache@sha256:" + "c" * 64}
        publisher.Policy(**publication).validate()
        for root in ("../frontend", "/frontend", "frontend/other"):
            with self.assertRaises(pnpm.SchedulerError):
                cache.approved_policy(json.dumps({**POLICY, "pnpm_workspace": root}))
        with self.assertRaises(pnpm.SchedulerError):
            publisher.Policy(**{**publication, "approved_manifests": None}).validate()

    def test_pin_or_direct_range_must_advance_to_stable_same_major(self):
        self.assertEqual(pnpm.select_dependency([DEPENDENCY], "package.json", CANDIDATE), DEPENDENCY)
        ranged = {**DEPENDENCY, "constraint": "^2.1.2"}
        self.assertEqual(pnpm.select_dependency([ranged], "package.json", CANDIDATE), ranged)
        for invalid in ({**ranged, "catalog": "default"}, {**DEPENDENCY, "workspace": "local"}):
            self.assertIsNone(pnpm.select_dependency([invalid], "package.json", CANDIDATE))
        self.assertIsNone(pnpm.select_dependency([DEPENDENCY], "package.json", {**CANDIDATE, "target": "3.0.0"}))
        self.assertIsNone(pnpm.select_dependency([DEPENDENCY], "package.json", {**CANDIDATE, "target": "2.1.1"}))
        with self.assertRaises(pnpm.SchedulerError):
            pnpm.validate_policy("frontend", {**CANDIDATE, "target": "2.1.3-beta.1"})

    def test_group_scope_and_ranges_are_bound_to_actual_members(self):
        first = {**DEPENDENCY, "name": "first", "version": "2.1.2", "constraint": "^2.1.0"}
        second = {**first, "name": "second", "constraint": "2.1.2"}
        candidate = {"kind": "pnpm_group", "manifest": "frontend/package.json", "group": "dependencies",
                     "package": "first", "target": "2.1.3", "update_group": "runtime", "packages": ["first", "second"]}
        members = [{**pnpm.member_identity(dep), "manifest": "frontend/package.json"} for dep in [first, second]]
        with patch.object(pnpm, "configured_groups", return_value={"runtime": members}):
            selected = pnpm.configured_members("upkeep", Path("/checkout"), "frontend", candidate, [first, second])
            self.assertEqual([dep["constraint"] for dep in selected], ["^2.1.0", "2.1.2"])
            self.assertIsNone(pnpm.configured_members("upkeep", Path("/checkout"), "frontend", {**candidate, "manifest": "frontend/other/package.json"}, [first, second]))
            self.assertIsNone(pnpm.configured_members("upkeep", Path("/checkout"), "frontend", candidate, [first, {**second, "version": "2.1.1"}]))

    def test_manifest_scope_is_checked_before_online_registry_lookup(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            checkout = root / "checkout"
            (checkout / "frontend").mkdir(parents=True)
            report = {"manifests": ["package.json", "other/package.json"], "dependencies": [DEPENDENCY]}
            with patch.object(pnpm, "native", return_value=json.dumps(report).encode()) as native:
                self.assertIsNone(pnpm.Project.select("upkeep", WorkspaceSelection(checkout, "frontend", root, CANDIDATE,
                                                       ["frontend/package.json"])))
                self.assertEqual(native.call_count, 1)
                self.assertIn("--preparation", native.call_args.args[0])

    def test_symlinked_workspace_is_not_used(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            checkout = root / "checkout"
            checkout.mkdir()
            (root / "real").mkdir()
            (checkout / "frontend").symlink_to(root / "real")
            with patch.object(pnpm, "native") as native:
                with self.assertRaises(pnpm.SchedulerError):
                    pnpm.Project.select("upkeep", WorkspaceSelection(checkout, "frontend", root, CANDIDATE, ["frontend/package.json"]))
                native.assert_not_called()
