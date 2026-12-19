"""Verify scheduled dependency publication's trust and credential boundaries."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import github_dependency_publisher as publisher
import github_pin_publisher as pins


POLICY = {"repository_id": 42,
          "resolver_image": "ghcr.io/lhajoosten/resolver@sha256:" + "a" * 64,
          "cache_image": "ghcr.io/lhajoosten/cache@sha256:" + "b" * 64}


class DependencyPublicationTests(unittest.TestCase):
    def test_only_immutable_approved_oci_images_and_unique_targets(self):
        def config(*consumers):
            return json.dumps({"version": 1, "consumers": consumers})
        self.assertEqual(publisher.policies(config(POLICY)), {42: publisher.Policy(**POLICY)})
        for invalid in ({**POLICY, "resolver_image": "node:latest"},
                        {**POLICY, "cache_image": "ghcr.io/third-party/cache@sha256:" + "b" * 64},
                        {**POLICY, "repository_id": True}):
            with self.assertRaises(publisher.SchedulerError):
                publisher.policies(config(invalid))
        with self.assertRaises(publisher.SchedulerError):
            publisher.policies(config(POLICY, POLICY))

    def test_private_consumer_without_approved_routes_never_checks_out(self):
        runner = pins.Runner(8, 9, 7, "secret", "upkeep")
        with patch.object(pins.Runner, "token") as token:
            self.assertEqual(publisher.run_consumer(runner, {"id": 42, "private": True}, publisher.Policy(**POLICY)), "feed_review_required")
        token.assert_not_called()

    def test_private_monitoring_never_exceeds_approved_manifest_scope(self):
        runner = pins.Runner(8, 9, 7, "secret", "upkeep")
        policy = publisher.Policy(**POLICY, allow_public_registry=True, configuration={"version": 1},
                                  feed_policy={"feeds": {}}, approved_manifests=["pyproject.toml"])
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with patch.object(publisher, "command_json", return_value=(0, {"manifests": ["pyproject.toml", "nested/pyproject.toml"]})) as command:
                self.assertEqual(publisher.prepare(publisher.ConsumerCheckout(runner, {"id": 42, "private": True}, workspace, workspace / "checkout"), policy), "feed_review_required")
            command.assert_called_once()
            self.assertIn("scan", command.call_args.args[0])

    def test_cache_must_contain_regular_files(self):
        with tempfile.TemporaryDirectory() as directory:
            cache = Path(directory)
            with self.assertRaises(publisher.SchedulerError):
                publisher.validate_cache(cache)
            (cache / "content").write_bytes(b"data")
            publisher.validate_cache(cache)
            (cache / "link").symlink_to("content")
            with self.assertRaises(publisher.SchedulerError):
                publisher.validate_cache(cache)

    def test_no_candidate_does_not_pull_images_or_mint_publication_token(self):
        runner = pins.Runner(8, 9, 7, "secret", "upkeep")
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with (patch.object(publisher, "command_json", side_effect=[(0, {"plan": {"complete": True}}),
                                                                         (0, {"candidates": []})]),
                  patch.object(publisher, "pull") as pull,
                  patch.object(pins.Runner, "token") as token):
                self.assertEqual(publisher.prepare(publisher.ConsumerCheckout(runner, {"id": 42}, workspace, workspace / "checkout"), publisher.Policy(**POLICY)), "no_candidate")
            pull.assert_not_called()
            token.assert_not_called()

    def test_recurring_python_group_selection_retains_exact_member_targets(self):
        runner = pins.Runner(8, 9, 7, "secret", "upkeep")
        members = [{"kind": "individual", "manifest": "backend/pyproject.toml", "group": "project",
                    "package": "first", "target": "2.1"},
                   {"kind": "individual", "manifest": "backend/pyproject.toml", "group": "project",
                    "package": "second", "target": "4.2"}]
        native = {"candidates": [{"kind": "group", "update_group": "runtime"}],
                  "group_members": {"runtime": members}, "seed_manifest": "pinned"}
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with patch.object(publisher, "command_json", side_effect=[(0, {"plan": {"complete": True}}), (0, native)]):
                result = publisher.select_plan(publisher.ConsumerCheckout(runner, {"id": 42}, workspace, workspace), None,
                                               publisher.PlanOptions([], [], python_groups=True))
            selected = result[1][0]
            self.assertEqual(selected, {"kind": "python_group", "manifest": "backend/pyproject.toml", "update_group": "runtime", "members": members})
            changed = {**native, "group_members": {"runtime": [members[0], {**members[1], "target": "4.3"}]}}
            with patch.object(publisher, "command_json", side_effect=[(0, {"plan": {"complete": True}}), (0, changed)]):
                verified = publisher.select_plan(publisher.ConsumerCheckout(runner, {"id": 42}, workspace, workspace), selected,
                                                   publisher.PlanOptions([], [], seed_manifest=True, python_groups=True))
            self.assertNotEqual(verified[1], [selected])
            self.assertEqual(json.loads((workspace / "approved-selection.json").read_text()), native["candidates"][0])
            self.assertEqual(publisher.selection_args(selected), ["--update-group=runtime"])
        invalid = {**selected, "members": [members[0], {**members[1], "manifest": "other/pyproject.toml"}]}
        with self.assertRaises(publisher.SchedulerError):
            publisher.selection_args(invalid)

    def test_dependency_publication_token_cannot_write_workflows(self):
        runner = pins.Runner(8, 9, 7, "secret", "upkeep")
        with (patch.object(pins, "scoped_token", return_value="token") as mint,
              patch.object(pins, "command_json", return_value=(0, {"observation": {"outcome": "created"}})) as command,
              patch.object(pins, "revoke") as revoke):
            self.assertEqual(runner.invoke_publication({"id": 42}, ["upkeep", "github-publish"]), "created")
        mint.assert_called_once_with(7, 8, "secret", 42, {"contents": "write", "pull_requests": "write"})
        self.assertEqual(command.call_args.args[0], ["upkeep", "github-publish", "--persist-state"])
        revoke.assert_called_once_with("token")


if __name__ == "__main__":
    unittest.main()
