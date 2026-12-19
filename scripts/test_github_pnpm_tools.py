"""Verify automatic tool selection and upstream archive provenance."""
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
    def test_skill_control_requires_a_supported_stable_release(self):
        for version in ("11.25.0", "12.29.0", "12.30.0-beta.1", "latest"):
            self.assertFalse(tools.supports_skill_control(version))
        for version in ("12.30.0", "12.30.1", "13.0.0"):
            self.assertTrue(tools.supports_skill_control(version))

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

    def test_archive_requires_immutable_upstream_release_and_exact_digest(self):
        data = b"upstream release"
        digest = hashlib.sha256(data).hexdigest()
        metadata = {"tag_name": "v11.25.0", "immutable": True, "draft": False, "prerelease": False,
                    "assets": [{"name": tools.ASSET, "browser_download_url": f"{tools.DOWNLOADS}/v11.25.0/{tools.ASSET}", "digest": "sha256:" + digest, "size": len(data)}]}
        tools.release.cache_clear()
        with patch.object(tools, "read_response", return_value=json.dumps(metadata).encode()), patch.object(tools, "download", return_value=data):
            self.assertEqual(tools.archive("11.25.0"), (data, digest))
        with patch.object(tools, "download", return_value=b"different bytes"):
            with self.assertRaises(SchedulerError):
                tools.archive("11.25.0")
        tools.release.cache_clear()
        metadata["immutable"] = False
        with patch.object(tools, "read_response", return_value=json.dumps(metadata).encode()), patch.object(tools, "download") as fetch:
            with self.assertRaises(SchedulerError):
                tools.archive("11.25.0")
            fetch.assert_not_called()
        tools.release.cache_clear()
        metadata["immutable"] = True
        metadata["assets"][0]["browser_download_url"] = "https://unapproved.invalid/pnpm.tgz"
        with patch.object(tools, "read_response", return_value=json.dumps(metadata).encode()):
            with self.assertRaises(SchedulerError):
                tools.archive("11.25.0")
        tools.release.cache_clear()

    def test_asset_redirect_is_restricted_to_github_release_storage(self):
        from urllib.error import HTTPError
        url = f"{tools.DOWNLOADS}/v12.30.1/{tools.ASSET}"
        approved = "https://release-assets.githubusercontent.com/github-production-release-asset/1/asset?signature=fixture"
        redirect = HTTPError(url, 302, "Found", {"Location": approved}, None)
        with patch.object(tools, "read_response", side_effect=[redirect, b"archive"]) as read:
            self.assertEqual(tools.download(url, 100), b"archive")
            self.assertEqual(read.call_args.args, (approved, 100))
        redirect = HTTPError(url, 302, "Found", {"Location": "https://unapproved.invalid/archive"}, None)
        with patch.object(tools, "read_response", side_effect=redirect) as read:
            with self.assertRaises(SchedulerError):
                tools.download(url, 100)
            self.assertEqual(read.call_count, 1)

    def test_on_demand_build_returns_only_verified_local_image(self):
        from unittest.mock import Mock
        docker = Mock(side_effect=["", IMAGE, f"{IMAGE} linux/amd64"])
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with patch.object(tools, "archive", return_value=(b"fixture", "c" * 64)):
                self.assertEqual(tools.build_resolver(BASE, "12.30.1", workspace, docker), IMAGE)
            self.assertFalse((workspace / "resolver-build").exists())
        commands = [call.args for call in docker.call_args_list]
        self.assertEqual([command[0] for command in commands], ["pull", "build", "image"])
        self.assertIn("--network", commands[1])
        self.assertIn("none", commands[1])
