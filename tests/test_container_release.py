"""Credential-free checks for stable-tag publication and retries."""

import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch
from urllib.error import HTTPError

from scripts import container_release as release

TAG = "v0.2.0"
REVISION = "f" * 40
CONFIG_DIGEST = "sha256:" + "b" * 64


def config(tag=TAG, revision=REVISION):
    return {
        "os": "linux",
        "architecture": "amd64",
        "config": {
            "Labels": {
                "org.opencontainers.image.source": release.SOURCE,
                "org.opencontainers.image.version": tag[1:],
                "org.opencontainers.image.revision": revision,
            }
        },
    }


def manifest(digit):
    return ("sha256:" + digit * 64, CONFIG_DIGEST, release.MEDIA_TYPES[0], b"manifest")


def registry_without_auth():
    registry = release.Registry.__new__(release.Registry)
    registry.root = f"https://ghcr.io/v2/{release.PACKAGE}"
    registry.headers = {}
    return registry


class ContainerReleaseTests(unittest.TestCase):
    def test_only_canonical_stable_tags_are_accepted(self):
        self.assertLess(release.version_key("v0.9.0"), release.version_key("v0.10.0"))
        for tag in ("0.2.0", "v00.2.0", "v0.2.0-rc.1", "latest"):
            with self.subTest(tag=tag), self.assertRaises(release.ReleaseError):
                release.version_key(tag)

    def test_only_known_registry_404_errors_mean_absent(self):
        registry = registry_without_auth()
        for status, code, absent in (
            (404, "MANIFEST_UNKNOWN", True),
            (404, "NAME_UNKNOWN", True),
            (404, "DENIED", False),
            (403, "MANIFEST_UNKNOWN", False),
            (429, "MANIFEST_UNKNOWN", False),
        ):
            error = HTTPError(
                registry.root,
                status,
                "",
                {},
                io.BytesIO(json.dumps({"errors": [{"code": code}]}).encode()),
            )
            with (
                self.subTest(status=status, code=code),
                patch.object(release, "request", side_effect=error),
            ):
                if absent:
                    self.assertIsNone(registry.manifest(TAG))
                else:
                    with self.assertRaises(HTTPError):
                        registry.manifest(TAG)
            error.close()

    def test_latest_uses_exact_manifest_and_leaves_newer_version_intact(self):
        registry = registry_without_auth()
        candidate, newer = manifest("a"), manifest("c")
        registry.manifest = Mock(side_effect=[None, candidate])
        with patch.object(release, "request") as request:
            self.assertEqual(registry.promote(TAG, candidate), candidate[0])
            self.assertEqual(request.call_args.args[2], candidate[3])

        registry.manifest = Mock(side_effect=[newer, newer])
        registry.config = Mock(return_value=config(tag="v0.10.0"))
        with patch.object(release, "request") as request:
            self.assertEqual(registry.promote(TAG, candidate), newer[0])
            request.assert_not_called()

    def test_latest_conflict_stops_before_write(self):
        registry = registry_without_auth()
        registry.manifest = Mock(side_effect=[manifest("c"), manifest("a")])
        registry.config = Mock(return_value=config())
        with patch.object(release, "request") as request:
            with self.assertRaisesRegex(release.ReleaseError, "Latest does not match"):
                registry.promote(TAG, manifest("a"))
            request.assert_not_called()

    def test_stage_writes_only_a_candidate_and_returns_the_tested_digest(self):
        candidate = manifest("a")
        for existing, expected in ((None, ["tag", "push"]), (candidate, [])):
            registry = Mock()
            registry.manifest.side_effect = [existing, candidate]
            registry.config.return_value = config()
            with (
                self.subTest(existing=existing),
                tempfile.TemporaryDirectory() as directory,
                patch.dict(
                    os.environ,
                    {
                        "GHCR_ACTOR": "test",
                        "GHCR_TOKEN": "unused",
                        "GITHUB_OUTPUT": f"{directory}/output",
                        "GITHUB_RUN_ID": "42",
                        "GITHUB_RUN_ATTEMPT": "3",
                        "REUSED": str(existing is not None).lower(),
                    },
                ),
                patch.object(release, "Registry", return_value=registry),
                patch.object(
                    release, "image_config", return_value=(CONFIG_DIGEST, config())
                ),
                patch.object(
                    release.subprocess, "run", return_value=Mock(returncode=0)
                ) as docker,
            ):
                release.registry_operation("stage", TAG, REVISION)
                self.assertEqual(
                    [call.args[0][1] for call in docker.call_args_list], expected
                )
                if not existing:
                    self.assertEqual(
                        docker.call_args.args[0][-1], f"{release.IMAGE}:candidate-42-3"
                    )
                self.assertEqual(
                    Path(directory, "output").read_text(), f"digest={candidate[0]}\n"
                )
                registry.promote.assert_not_called()
                registry.put_manifest.assert_not_called()

    def test_promote_only_the_verified_manifest_and_retain_it_on_retry(self):
        candidate = manifest("a")
        for existing in (None, candidate):
            registry = Mock()
            registry.manifest.side_effect = [candidate, existing]
            registry.config.return_value = config()
            registry.promote.return_value = candidate[0]
            with (
                self.subTest(existing=existing),
                tempfile.TemporaryDirectory() as directory,
                patch.dict(os.environ, {"GITHUB_STEP_SUMMARY": f"{directory}/summary"}),
                patch.object(release.Path, "write_text") as evidence,
            ):
                release.publish(registry, TAG, REVISION, candidate[0])
                if existing:
                    registry.put_manifest.assert_not_called()
                else:
                    registry.put_manifest.assert_called_once_with(TAG, candidate)
                registry.promote.assert_called_once_with(TAG, candidate)
                receipt = json.loads(evidence.call_args.args[0])
                self.assertEqual(receipt["reused"], existing is not None)
                self.assertEqual(
                    receipt["digestReference"], f"{release.IMAGE}@{candidate[0]}"
                )

    def test_missing_or_conflicting_evidence_blocks_release_tags(self):
        candidate = manifest("a")
        for digest, found, existing in (
            ("latest", candidate, None),
            (candidate[0], None, None),
            (candidate[0], manifest("b"), None),
            (candidate[0], candidate, manifest("b")),
        ):
            registry = Mock()
            registry.manifest.side_effect = [found, existing]
            registry.config.return_value = config()
            with self.subTest(digest=digest, found=found, existing=existing):
                with self.assertRaises(release.ReleaseError):
                    release.publish(registry, TAG, REVISION, digest)
                registry.put_manifest.assert_not_called()
                registry.promote.assert_not_called()

    def test_existing_version_with_wrong_config_is_never_replaced(self):
        registry = Mock()
        registry.manifest.return_value = manifest("a")
        registry.config.return_value = config(revision="e" * 40)
        with (
            patch.dict(os.environ, {"GHCR_ACTOR": "test", "GHCR_TOKEN": "unused"}),
            patch.object(release, "Registry", return_value=registry),
            patch.object(release.subprocess, "run") as docker,
        ):
            with self.assertRaisesRegex(release.ReleaseError, "conflicting identity"):
                release.registry_operation("stage", TAG, REVISION)
            docker.assert_not_called()
