"""Verify automatic tool selection and upstream archive provenance."""
import base64
import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import github_pnpm as pnpm
import github_pnpm_tools as tools
from github_scheduler import SchedulerError

BASE = "docker.io/library/node@sha256:" + "a" * 64
IMAGE = "sha256:" + "b" * 64


class ToolTests(unittest.TestCase):
    def test_explicit_pin_overrides_latest_default(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            with patch.object(pnpm, "latest_version", return_value="12.30.1") as latest:
                (path / "package.json").write_text('{"packageManager":"pnpm@12.14.0"}')
                self.assertEqual(pnpm.project_version(path), "12.14.0")
                latest.assert_not_called()
                (path / "package.json").write_text('{}')
                self.assertEqual(pnpm.project_version(path), "12.30.1")
                self.assertEqual(pnpm.project_version(path, "12.29.0"), "12.29.0")
                (path / "package.json").write_text('{"packageManager":"pnpm@latest"}')
                with self.assertRaises(SchedulerError):
                    pnpm.project_version(path)

    def test_archive_requires_canonical_public_source_and_exact_integrity(self):
        data = b"upstream release"
        integrity = "sha512-" + base64.b64encode(hashlib.sha512(data).digest()).decode()
        metadata = {"name": "pnpm", "version": "11.25.0", "dist": {"tarball": f"{tools.REGISTRY}/pnpm/-/pnpm-11.25.0.tgz", "integrity": integrity}}
        with patch.object(tools, "public_bytes", side_effect=[json.dumps(metadata).encode(), data]):
            self.assertEqual(tools.archive("pnpm", "11.25.0"), (data, hashlib.sha256(data).hexdigest()))
        with patch.object(tools, "public_bytes", side_effect=[json.dumps(metadata).encode(), b"different bytes"]):
            with self.assertRaises(SchedulerError):
                tools.archive("pnpm", "11.25.0")
        metadata["dist"]["tarball"] = "https://unapproved.invalid/pnpm.tgz"
        with patch.object(tools, "public_bytes", return_value=json.dumps(metadata).encode()) as fetch:
            with self.assertRaises(SchedulerError):
                tools.archive("pnpm", "11.25.0")
            self.assertEqual(fetch.call_count, 1)

    def test_on_demand_build_returns_only_verified_local_image(self):
        from unittest.mock import Mock
        docker = Mock(side_effect=["", IMAGE, f"{IMAGE} linux/amd64"])
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with patch.object(tools, "release"), patch.object(tools, "archive", return_value=(b"fixture", "c" * 64)):
                self.assertEqual(tools.build_resolver(BASE, "12.30.1", workspace, docker), IMAGE)
            self.assertFalse((workspace / "resolver-build").exists())
        commands = [call.args for call in docker.call_args_list]
        self.assertEqual([command[0] for command in commands], ["pull", "build", "image"])
        self.assertIn("--network", commands[1])
        self.assertIn("none", commands[1])
