"""Verify Cargo workspace policy scope and exact candidate selection."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from github_workspace_inputs import WorkspaceSelection
import github_cargo as cargo
import github_dependency_publisher as publisher
import github_uv_cache as cache

CANDIDATE = {"kind": "individual", "manifest": "crate/Cargo.toml", "group": "dependencies/alias",
             "package": "widget", "target": "1.2.4"}
DEPENDENCY = {"manifest": "crate/Cargo.toml", "group": ["dependencies"], "alias": "alias", "name": "widget",
              "requirement": "=1.2.3", "version": "1.2.3"}
POLICY = {"repository_id": 42, "resolver_image": "docker.io/library/rust@sha256:" + "a" * 64,
          "approved_base": "b" * 40, "candidate": CANDIDATE, "cargo_workspace": "crate",
          "approved_manifests": ["crate/Cargo.toml"], "allow_public_registry": True}


class CargoPolicyTests(unittest.TestCase):
    def test_seed_and_publisher_require_exact_scope(self):
        self.assertEqual(cache.approved_policy(json.dumps(POLICY)), POLICY)
        publication = {**POLICY, "cache_image": "ghcr.io/lhajoosten/cache@sha256:" + "c" * 64}
        publisher.Policy(**publication).validate()
        for invalid in ({**publication, "approved_manifests": None}, {**publication, "pnpm_workspace": "crate"}):
            with self.assertRaises(publisher.SchedulerError):
                publisher.Policy(**invalid).validate()
        self.assertEqual(cargo.select_dependency([DEPENDENCY], CANDIDATE), DEPENDENCY)
        self.assertIsNone(cargo.select_dependency([DEPENDENCY], {**CANDIDATE, "group": "dependencies/wrong"}))
        self.assertIsNone(cargo.select_dependency([DEPENDENCY], {**CANDIDATE, "target": "2.0.0"}))

    def test_scope_and_registry_configuration_are_checked_before_online_lookup(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            checkout = root / "checkout"
            (checkout / "crate").mkdir(parents=True)
            report = {"manifests": ["crate/Cargo.toml", "other/Cargo.toml"], "dependencies": [DEPENDENCY]}
            with patch.object(cargo, "native", return_value=json.dumps(report).encode()) as native:
                self.assertIsNone(cargo.CargoProject.select("upkeep", WorkspaceSelection(checkout, "crate", root, CANDIDATE,
                                                            ["crate/Cargo.toml"])))
                self.assertEqual(native.call_count, 1)
                self.assertIn("--preparation", native.call_args.args[0])
