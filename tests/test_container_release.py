"""Credential-free checks for stable and rolling publication and retries."""

import io
import json
import os
import subprocess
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
                release.BUILD_REF: f"refs/tags/{tag}",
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
            registry.manifest.side_effect = [existing, None, candidate]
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
                        "RETAINED_DIGEST": candidate[0] if existing else "",
                        "PRODUCER_REF": f"refs/tags/{TAG}",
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


class RollingContainerTests(unittest.TestCase):
    def test_only_successful_same_repository_main_push_is_eligible(self):
        run = {
            "name": "Rust CI",
            "path": ".github/workflows/ci.yaml",
            "event": "push",
            "head_repository": {"full_name": release.PACKAGE},
            "head_branch": "main",
            "head_sha": REVISION,
            "conclusion": "success",
        }
        release.validate_ci_run(run, REVISION)
        for override in (
            {"name": "Source complexity"},
            {"path": ".github/workflows/another.yaml"},
            {"event": "pull_request"},
            {"head_repository": {"full_name": "fork/upkeep-bot"}},
            {"head_branch": "topic"},
            {"head_sha": "e" * 40},
            {"conclusion": "failure"},
            {"conclusion": "cancelled"},
        ):
            with self.subTest(override=override), self.assertRaises(release.ReleaseError):
                release.validate_ci_run(run | override, REVISION)

    def test_publish_sha_then_edge_and_retry_without_touching_stable(self):
        candidate = manifest("a")
        sha_tag = f"sha-{REVISION}"
        tags = {candidate[0]: candidate}
        registry = Mock()
        registry.manifest.side_effect = tags.get
        registry.config.return_value = config()
        registry.config.return_value["config"]["Labels"][release.BUILD_REF] = "refs/heads/main"

        def put(tag, value):
            tags[tag] = value
            return value[0]

        registry.put_manifest.side_effect = put
        with (
            tempfile.TemporaryDirectory() as directory,
            patch.dict(os.environ, {"GITHUB_STEP_SUMMARY": f"{directory}/summary"}),
            patch.object(release.Path, "write_text") as evidence,
            patch.object(release, "cli_version", return_value=TAG[1:]),
            patch.object(release, "require_current_main"),
        ):
            release.publish(registry, sha_tag, REVISION, candidate[0])
            self.assertEqual(list(tags), [candidate[0], sha_tag, "edge"])
            self.assertEqual(tags[sha_tag], tags["edge"])
            registry.put_manifest.reset_mock()
            release.publish(registry, sha_tag, REVISION, candidate[0])
            registry.put_manifest.assert_not_called()
            registry.promote.assert_not_called()
            receipt = json.loads(evidence.call_args.args[0])
            self.assertTrue(receipt["reused"])
            self.assertEqual(receipt["edgeDigest"], candidate[0])
            self.assertNotIn("latestDigest", receipt)

    def test_edge_must_advance_from_a_verified_ancestor(self):
        with tempfile.TemporaryDirectory() as directory:
            def git(*args):
                return subprocess.check_output(
                    ["git", "-C", directory, *args], text=True
                ).strip()

            git("init", "--quiet")
            git("config", "user.name", "Test")
            git("config", "user.email", "test@example.invalid")
            git("commit", "--allow-empty", "-m", "first")
            first = git("rev-parse", "HEAD")
            git("commit", "--allow-empty", "-m", "second")
            second = git("rev-parse", "HEAD")
            previous = manifest("a")
            candidate = manifest("b")
            registry = Mock()
            registry.manifest.return_value = previous
            with (
                patch.dict(os.environ, {"GIT_DIR": f"{directory}/.git"}),
                patch.object(release, "require_current_main"),
            ):
                registry.config.return_value = config(revision=first)
                release.promote_edge(registry, second, candidate)
                registry.put_manifest.assert_called_once_with("edge", candidate)
                registry.put_manifest.reset_mock()
                registry.config.return_value = config(revision=second)
                with self.assertRaisesRegex(release.ReleaseError, "rewind"):
                    release.promote_edge(registry, first, candidate)
                registry.manifest.side_effect = [previous, candidate]
                with self.assertRaisesRegex(release.ReleaseError, "differs"):
                    release.promote_edge(registry, first, candidate)
                registry.put_manifest.assert_not_called()


class SupersessionTests(unittest.TestCase):
    newer = "a" * 40

    @staticmethod
    def branch(revision):
        return {"name": "main", "protected": True, "commit": {"sha": revision}}

    def comparison(self):
        return {
            "url": f"https://api.github.com/repos/{release.PACKAGE}/compare/{REVISION}...{self.newer}",
            "status": "ahead",
            "ahead_by": 2,
            "behind_by": 0,
            "base_commit": {"sha": REVISION},
            "merge_base_commit": {"sha": REVISION},
        }

    def test_unprotected_or_invalid_branch_cannot_supersede(self):
        for branch in (
            self.branch(REVISION) | {"protected": False},
            self.branch(self.newer) | {"protected": False},
            self.branch(self.newer) | {"name": "other"},
            self.branch("truncated"),
            self.branch(self.newer + "\n::notice::unexpected"),
            self.branch(None),
        ):
            with (
                self.subTest(branch=branch),
                patch.object(release, "github_metadata", return_value=branch) as api,
                self.assertRaises(release.ReleaseError),
            ):
                release.require_current_main(REVISION)
            api.assert_called_once_with("branches/main")

    def test_transport_failure_stays_fatal(self):
        with (
            patch.dict(os.environ, {"GH_TOKEN": "unused"}),
            patch.object(release, "request", side_effect=HTTPError("", 503, "", {}, None)),
            self.assertRaisesRegex(release.ReleaseError, "GitHub request failed"),
        ):
            release.require_current_main(REVISION)

    def test_only_confirmed_forward_history_can_supersede(self):
        for override in (
            {"url": "https://example.invalid/compare/another"},
            {"status": "diverged"},
            {"ahead_by": 0},
            {"ahead_by": True},
            {"behind_by": 1},
            {"base_commit": {"sha": self.newer}},
            {"merge_base_commit": {"sha": self.newer}},
        ):
            with (
                self.subTest(override=override),
                patch.object(
                    release, "github_metadata",
                    side_effect=[self.branch(self.newer), self.comparison() | override],
                ),
                self.assertRaisesRegex(release.ReleaseError, "confirmed descendant"),
            ):
                release.require_current_main(REVISION)

    def run_step(self, command, metadata):
        candidate = manifest("a")
        registry = Mock()
        registry.manifest.side_effect = [candidate, None, None]
        registry.config.return_value = config()
        registry.config.return_value["config"]["Labels"][release.BUILD_REF] = "refs/heads/main"
        registry.put_manifest.return_value = candidate[0]
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory, "output")
            summary = Path(directory, "summary")
            variables = {
                "GITHUB_OUTPUT": str(output),
                "GITHUB_STEP_SUMMARY": str(summary),
                "GHCR_ACTOR": "fixture",
                "GHCR_TOKEN": "unused",
                "RELEASE_TAG": f"sha-{REVISION}",
                "RELEASE_SHA": REVISION,
                "VERIFIED_DIGEST": candidate[0],
            }
            with (
                patch.dict(os.environ, variables),
                patch.object(release.sys, "argv", ["container_release.py", command]),
                patch.object(release.sys, "stdout", new_callable=io.StringIO) as log,
                patch.object(release, "validate", return_value=TAG[1:]),
                patch.object(release, "cli_version", return_value=TAG[1:]),
                patch.object(release, "github_metadata", side_effect=metadata),
                patch.object(release, "Registry", return_value=registry),
                patch.object(release.Path, "write_text") as receipt,
            ):
                release.main()
            return (
                registry, output.read_text(), log.getvalue(),
                summary.read_text() if summary.exists() else "", receipt,
            )

    def test_supersession_before_build_before_sha_and_before_edge(self):
        advanced = [self.branch(self.newer), self.comparison()]
        for command, metadata, wrote_sha in (
            ("validate", advanced, False),
            ("publish", advanced, False),
            ("publish", [self.branch(REVISION), *advanced], True),
        ):
            with self.subTest(command=command, wrote_sha=wrote_sha):
                registry, output, log, summary, receipt = self.run_step(command, metadata)
                self.assertEqual(output, "outcome=superseded\n")
                self.assertIn("Superseded rolling release", log)
                self.assertIn(self.newer, summary)
                self.assertNotIn(release.IMAGE, log)
                receipt.assert_not_called()
                if wrote_sha:
                    registry.put_manifest.assert_called_once_with(f"sha-{REVISION}", manifest("a"))
                else:
                    registry.put_manifest.assert_not_called()
                registry.promote.assert_not_called()

    def test_current_protected_head_allows_build_and_records_verified_digest(self):
        current = self.branch(REVISION)
        _, output, log, _, _ = self.run_step("validate", [current])
        self.assertEqual(output, f"version={TAG[1:]}\noutcome=ready\n")
        self.assertEqual(log, "")
        _, output, log, summary, receipt = self.run_step("publish", [current, current])
        self.assertEqual(output, "outcome=published\n")
        reference = f"{release.IMAGE}@{manifest('a')[0]}"
        self.assertIn(f"::notice title=Verified release image::{reference}", log)
        self.assertIn(reference, summary)
        self.assertEqual(json.loads(receipt.call_args.args[0])["digestReference"], reference)


class CrossChannelTests(unittest.TestCase):
    sha_tag = f"sha-{REVISION}"

    def setUp(self):
        self.candidate = manifest("a")
        self.registry = Mock()
        self.tags = {self.candidate[0]: self.candidate}
        self.registry.manifest.side_effect = self.tags.get
        self.registry.put_manifest.side_effect = self.put
        self.registry.config.return_value = config()
        self.registry.promote.return_value = self.candidate[0]
        self.enterContext(patch.object(release, "cli_version", return_value=TAG[1:]))
        self.git = self.enterContext(
            patch.object(release.subprocess, "check_output", return_value=TAG + "\n")
        )
        self.current = self.enterContext(patch.object(release, "require_current_main"))
        directory = self.enterContext(tempfile.TemporaryDirectory())
        self.enterContext(patch.dict(os.environ, {
            "GITHUB_STEP_SUMMARY": f"{directory}/summary",
            "GITHUB_OUTPUT": f"{directory}/output",
            "GHCR_TOKEN": "unused",
            "GHCR_ACTOR": "fixture",
        }))

    def put(self, tag, image):
        self.assertNotIn(tag, self.tags)
        self.tags[tag] = image
        return image[0]

    def publish(self, tag):
        with patch.object(release.Path, "write_text") as receipt:
            release.publish(self.registry, tag, REVISION, self.candidate[0])
            return json.loads(receipt.call_args.args[0])

    def test_one_build_for_both_orders_and_alias_failure_retry(self):
        for first, second in ((TAG, self.sha_tag), (self.sha_tag, TAG)):
            with self.subTest(first=first):
                self.tags.clear()
                self.tags[self.candidate[0]] = self.candidate
                producer = release.release_ref(first)
                self.registry.config.return_value["config"]["Labels"][release.BUILD_REF] = producer
                self.assertEqual(
                    release.retained_image(self.registry, first, REVISION), (None, producer)
                )
                self.assertFalse(self.publish(first)["reused"])
                retained = release.retained_image(self.registry, second, REVISION)
                self.assertEqual(retained, (self.candidate, producer))
                alias = "latest" if second == TAG else "edge"
                promote = "promote" if alias == "latest" else "put_manifest"
                original = self.registry.put_manifest if alias == "edge" else self.registry.promote

                def fail_alias(tag, image):
                    if tag == second and alias == "edge":
                        return original(tag, image)
                    raise release.ReleaseError("alias failure")

                with patch.object(self.registry, promote, side_effect=fail_alias):
                    with self.assertRaisesRegex(release.ReleaseError, "alias failure"):
                        self.publish(second)
                for _ in range(2):
                    self.assertEqual(
                        release.retained_image(self.registry, second, REVISION),
                        (self.candidate, producer),
                    )
                    receipt = self.publish(second)
                    self.assertTrue(receipt["reused"])
                    self.assertEqual(receipt["producerRef"], producer)
                    self.assertEqual(receipt[f"{alias}Digest"], self.candidate[0])
                    self.assertEqual(self.tags[first], self.tags[second])

    def test_superseded_tag_first_keeps_stable_without_rolling_writes(self):
        self.tags[TAG] = self.candidate
        self.current.side_effect = release.Superseded
        with self.assertRaises(release.Superseded):
            self.publish(self.sha_tag)
        self.registry.put_manifest.assert_not_called()
        self.registry.promote.assert_not_called()

    def test_unrelated_tag_and_legacy_build_require_new_candidate(self):
        self.tags[TAG] = self.candidate
        self.git.return_value = ""
        expected = (None, "refs/heads/main")
        self.assertEqual(release.retained_image(self.registry, self.sha_tag, REVISION), expected)
        self.registry.manifest.assert_called_once_with(self.sha_tag)
        self.git.return_value = TAG
        del self.registry.config.return_value["config"]["Labels"][release.BUILD_REF]
        self.assertEqual(release.retained_image(self.registry, self.sha_tag, REVISION), expected)

    def test_incompatible_or_changed_producer_stops_promotion(self):
        self.tags[TAG] = self.candidate
        wrong_ref = config()
        wrong_ref["config"]["Labels"][release.BUILD_REF] = "refs/heads/fork"
        for invalid in (config(tag="v0.1.0"), config(revision="3" * 40),
                        config() | {"architecture": "arm64"}, wrong_ref):
            self.registry.config.return_value = invalid
            with self.subTest(invalid=invalid), self.assertRaises(release.ReleaseError):
                release.retained_image(self.registry, self.sha_tag, REVISION)
        self.registry.config.return_value = config()
        self.tags[TAG] = manifest("c")
        with self.assertRaisesRegex(release.ReleaseError, "producer changed"):
            self.publish(self.sha_tag)
        self.registry.put_manifest.assert_not_called()

    def test_reuse_pulls_by_digest_and_never_pushes_a_candidate(self):
        self.tags[TAG] = self.candidate
        reference = f"{release.IMAGE}@{self.candidate[0]}"
        producer = release.release_ref(TAG)
        with (
            patch.object(release, "Registry", return_value=self.registry),
            patch.object(release, "image_config", return_value=(CONFIG_DIGEST, config())),
            patch.object(release.subprocess, "run", return_value=Mock(returncode=0)) as run,
        ):
            release.registry_operation("prepare", self.sha_tag, REVISION)
            self.assertEqual([call.args[0] for call in run.call_args_list], [
                ["bash", "scripts/verify-container-attestations.sh", reference, producer],
                ["docker", "pull", "--platform", release.PLATFORM, reference],
                ["docker", "tag", reference, release.CANDIDATE],
            ])
            output = Path(os.environ["GITHUB_OUTPUT"])
            values = dict(line.split("=", 1) for line in output.read_text().splitlines())
            self.assertEqual(values["reused"], "true")
            with patch.dict(os.environ, {k.upper(): v for k, v in values.items()}):
                release.registry_operation("stage", self.sha_tag, REVISION)
            self.assertEqual(run.call_count, 3)
            self.assertIn(f"digest={self.candidate[0]}", output.read_text().splitlines())

    def test_signature_failure_stops_before_pull(self):
        docker = Mock()
        with (
            patch.object(release.subprocess, "run", side_effect=subprocess.CalledProcessError(1, "gh")),
            self.assertRaises(subprocess.CalledProcessError),
        ):
            release.prepare_image(docker, "unused", self.candidate, release.release_ref(TAG), REVISION)
        docker.assert_not_called()

    def test_stage_rejects_producer_race_without_push(self):
        self.tags[TAG] = self.candidate
        with (
            patch.object(release, "Registry", return_value=self.registry),
            patch.object(release, "image_config", return_value=(CONFIG_DIGEST, config())),
            patch.object(release.subprocess, "run") as docker,
            patch.dict(os.environ, {"RETAINED_DIGEST": manifest("b")[0]}),
            self.assertRaisesRegex(release.ReleaseError, "changed while testing"),
        ):
            release.registry_operation("stage", self.sha_tag, REVISION)
        docker.assert_not_called()

    def test_verify_original_signer_and_destination_acceptance(self):
        with tempfile.TemporaryDirectory() as directory:
            gh = Path(directory, "gh")
            gh.write_text('#!/bin/sh\necho "$*"\n')
            gh.chmod(0o700)
            source = release.release_ref(TAG)
            destination = release.release_ref(self.sha_tag)
            command = ["bash", "scripts/verify-container-attestations.sh",
                       f"{release.IMAGE}@{self.candidate[0]}", source]
            env = {"PATH": f"{directory}:/usr/bin", "VERSION": TAG[1:], "RELEASE_SHA": REVISION}
            # Don't mock the subprocess running the actual verification script.
            result = subprocess.run([*command, destination], env=env, text=True,
                                    capture_output=True, check=True)
            lines = result.stdout.splitlines()
            self.assertEqual(len(lines), 3)
            for line, ref, predicate in zip(
                lines, (source, source, destination),
                ("slsa.dev/provenance/v1", "spdx.dev/Document/v2.3", "attestations/channel/v1"),
            ):
                self.assertIn(f"--source-ref {ref} --source-digest {REVISION}", line)
                self.assertIn(f"--signer-workflow {release.PACKAGE}/.github/workflows/container-release.yml", line)
                self.assertTrue(line.endswith(predicate))
            rejected = subprocess.run([*command, "refs/tags/v9.0.0"], env=env, capture_output=True)
            self.assertNotEqual(rejected.returncode, 0)
            self.assertEqual(rejected.stdout, b"")
