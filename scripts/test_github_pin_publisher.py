"""Regression coverage for approved workflow draft publication."""
import contextlib
import hashlib
import io
import json
import os
import unittest
from pathlib import Path
from unittest.mock import patch

import github_pin_publisher as publisher

POLICY = {
    "repository_id": 42,
    "consumer_file": ".github/workflows/consumer.yml",
    "source_repository": "owner/tool",
    "source_path": ".github/workflows/ci.yml",
    "current_version": "1.0.0",
    "current_commit": "a" * 40,
    "target_version": "1.1.0",
    "target_commit": "b" * 40,
    "target_tree": "c" * 40,
}


def policy():
    return publisher.PinPolicy(**POLICY)


def inventory():
    return {
        "complete": True, "base_revision": "d" * 40,
        "files": {POLICY["consumer_file"]: {
            "input_sha256": "e" * 64,
            "pins": [{
                "status": "pinned", "commit": POLICY["current_commit"],
                "source": {"host": "github", "repository": POLICY["source_repository"],
                           "path": POLICY["source_path"]},
            }],
        }},
    }


class WorkflowPublicationTests(unittest.TestCase):
    def test_native_failure_categories_do_not_echo_arbitrary_diagnostics(self):
        self.assertEqual(publisher.native_failure(b"error: GitHub write rejected (commit, HTTP 422)\n"), "github_write_commit_422")
        self.assertEqual(publisher.native_failure(b"error: GitHub request returned HTTP 403\n"), "github_read_403")
        self.assertEqual(publisher.native_failure(b"private consumer https://secret.invalid"), "native_command")
        with self.assertRaises(publisher.PublicationFailure) as failure:
            with publisher.stage("publication_token"):
                raise publisher.GitHubRequestError(422)
        self.assertEqual(failure.exception.category, "publication_token_http_422")

    def test_policy_requires_unique_exact_pin_and_valid_approval(self):
        def config(*pins):
            return json.dumps({"version": 1, "pins": pins})
        self.assertEqual(publisher.policies(config(POLICY)), {42: [policy()]})
        for invalid in (
            {**POLICY, "target_tree": "not-a-tree"},
            {**POLICY, "source_path": ".github/workflows/../secrets"},
            {**POLICY, "current_version": "latest"},
            {**POLICY, "repository_id": True},
        ):
            with self.assertRaises(publisher.SchedulerError):
                publisher.policies(config(invalid))
        with self.assertRaises(publisher.SchedulerError):
            publisher.policies(config(POLICY, POLICY))
        with self.assertRaises(publisher.SchedulerError):
            publisher.policies(config(POLICY, {**POLICY, "consumer_file": ".github/workflows/other.yml"}))

    def test_group_policies_require_explicit_complete_compatible_transition(self):
        first = {**POLICY, "call_count": 2}
        second = {**POLICY, "consumer_file": ".github/workflows/other.yml", "call_count": 1}
        single = json.dumps({"version": 1, "pins": [POLICY]})

        def grouped(*pins):
            return json.dumps({"version": 2, "groups": [pins]})

        config = publisher.configured_policies("", grouped(first, second))
        self.assertEqual(config[42][0].pins, (publisher.PinPolicy(**first), publisher.PinPolicy(**second)))
        for invalid in (POLICY, {**second, "target_tree": "f" * 40}, first, {**second, "call_count": True}):
            with self.assertRaises(publisher.SchedulerError):
                publisher.configured_policies("", grouped(first, invalid))
        with self.assertRaises(publisher.SchedulerError):
            publisher.configured_policies(single, grouped(first, second))

    def test_group_evidence_prevents_unmapped_call_and_preview_requires_all_members(self):
        first = {**POLICY, "call_count": 2}
        group = publisher.PinGroup.from_items([first])
        doc = inventory()
        pins = doc["files"][POLICY["consumer_file"]]["pins"]
        pins.append(pins[0].copy())
        repo = {"full_name": "owner/consumer"}
        release = {"html_url": "https://github.com/owner/tool/releases/tag/v1.1.0"}
        with (
            patch.object(publisher, "release", return_value=release),
            patch.object(publisher, "workflow_bytes", return_value=b"on: workflow_call\n"),
        ):
            data = publisher.group_evidence(repo, doc, group)
            self.assertEqual(data["members"][0]["call_count"], 2)
            pins.append(pins[0].copy())
            self.assertIsNone(publisher.group_evidence(repo, doc, group))
        evidence = data["members"][0]["evidence"]
        member = {"file": POLICY["consumer_file"], "source_path": POLICY["source_path"],
                  "target_file_sha256": evidence["target_file_sha256"]}
        preview = {"members": [member, member], "approved_tree": POLICY["target_tree"],
                   "files": {POLICY["consumer_file"]: "a" * 64},
                   "evidence_sha256": "b" * 64, "result_sha256": "c" * 64}
        publisher.verify_preview(preview, data)
        preview["members"].pop()
        with self.assertRaises(publisher.SchedulerError):
            publisher.verify_preview(preview, data)

    def test_unapproved_or_ambiguous_current_pins_are_skipped(self):
        self.assertIsNotNone(publisher.eligible_pin(inventory(), policy()))
        doc = inventory()
        doc["files"][POLICY["consumer_file"]]["pins"][0]["commit"] = "f" * 40
        self.assertIsNone(publisher.eligible_pin(doc, policy()))
        doc = inventory()
        doc["files"][POLICY["consumer_file"]]["pins"].append(
            doc["files"][POLICY["consumer_file"]]["pins"][0])
        self.assertIsNone(publisher.eligible_pin(doc, policy()))

    def test_immutable_release_must_match_operator_approved_tree(self):
        metadata = {"tag_name": "v1.1.0", "immutable": True, "draft": False, "prerelease": False}
        resolved = {"sha": "b" * 40, "commit": {"tree": {"sha": "e" * 40}}}
        with patch.object(publisher, "api", side_effect=[metadata, resolved]):
            with self.assertRaises(publisher.SchedulerError):
                publisher.release("owner/tool", "1.1.0", "b" * 40, "c" * 40)

    def test_workflow_bytes_are_verified_without_executing_them(self):
        raw = b"name: reviewed\n"
        import base64
        response = {
            "type": "file", "path": POLICY["source_path"], "encoding": "base64",
            "size": len(raw), "content": base64.b64encode(raw).decode(),
            "sha": hashlib.sha1(f"blob {len(raw)}\0".encode() + raw, usedforsecurity=False).hexdigest(),
        }
        with patch.object(publisher, "api", return_value=response):
            self.assertEqual(publisher.target_workflow_hash(policy()), hashlib.sha256(raw).hexdigest())
        with patch.object(publisher, "api", return_value={**response, "sha": "f" * 40}):
            with self.assertRaises(publisher.SchedulerError):
                publisher.target_workflow_hash(policy())

    def test_write_token_is_scoped_and_stateful_native_publisher_is_used(self):
        runner = publisher.Runner(8, 9, 7, "key", "upkeep")
        repo = {"id": 42}
        def verify(args, env):
            self.assertIn("--persist-state", args)
            self.assertEqual(env["UPKEEP_GITHUB_REPOSITORY_ID"], "42")
            self.assertEqual(env["UPKEEP_GITHUB_TARGET_REF"], "refs/heads/main")
            self.assertEqual(env["UPKEEP_GITHUB_TOKEN"], "publication-token")
            return 0, {"observation": {"outcome": "created"}}
        with (
            patch.object(publisher, "scoped_token", return_value="publication-token") as token,
            patch.object(publisher, "command_json", side_effect=verify),
            patch.object(publisher, "revoke") as revoke,
        ):
            self.assertEqual(runner.publish(repo, ["upkeep", "workflow-pins"], Path("/approval.json")), "created")
        token.assert_called_once_with(7, 8, "key", 42, {"contents": "write", "pull_requests": "write", "workflows": "write"})
        revoke.assert_called_once_with("publication-token")

    def test_active_proposal_only_allows_reconciliation(self):
        runner = publisher.Runner(8, 9, 7, "key", "upkeep")
        repo = {"id": 42, "full_name": "owner/consumer", "default_branch": "main"}
        with (
            patch.object(publisher, "scoped_token", return_value="read-token") as token,
            patch.object(publisher, "open_proposals", return_value=[{}]),
            patch.object(publisher.Runner, "recovery_revision", return_value="d" * 40),
            patch.object(publisher, "checkout"),
            patch.object(publisher, "revoke") as revoke,
            patch.object(publisher, "command_json", return_value=(0, inventory())),
            patch.object(publisher, "evidence", return_value={"approved": True}),
            patch.object(publisher.Runner, "publish_pin", return_value="capacity") as publish,
        ):
            self.assertEqual(runner.run_consumer(repo, [policy()]), "capacity_deferred")
        token.assert_called_once_with(7, 8, "key", 42, {"contents": "read", "pull_requests": "read"})
        self.assertTrue(publish.call_args.args[0].occupied)
        revoke.assert_called_once_with("read-token")

    def test_existing_draft_recovers_original_parent_after_main_advances(self):
        proposal = {"draft": True, "user": {"id": 9}, "head": {"sha": "b" * 40}}
        commit = {"sha": "b" * 40, "parents": [{"sha": "a" * 40}]}
        with patch.object(publisher, "api", return_value=commit):
            self.assertEqual(publisher.recovery_base({"full_name": "owner/repo"}, "token", proposal, 9), "a" * 40)
        self.assertIsNone(publisher.recovery_base({"full_name": "owner/repo"}, "token", {**proposal, "draft": False}, 9))

    def test_dismissed_policy_does_not_starve_later_update(self):
        runner = publisher.Runner(8, 9, 7, "key", "upkeep")
        repo = {"id": 42, "full_name": "owner/consumer", "default_branch": "main"}
        with (
            patch.object(publisher, "scoped_token", return_value="read-token"),
            patch.object(publisher, "open_proposals", return_value=[]),
            patch.object(publisher, "checkout"),
            patch.object(publisher, "revoke"),
            patch.object(publisher, "command_json", return_value=(0, inventory())),
            patch.object(publisher, "evidence", return_value={"approved": True}),
            patch.object(publisher.Runner, "publish_pin", side_effect=["closed_review", "created"]) as publish,
        ):
            self.assertEqual(runner.run_consumer(repo, [policy(), policy()]), "created")
        self.assertEqual(publish.call_count, 2)
        self.assertFalse(publish.call_args.args[0].occupied)

    def test_private_diagnostics_are_not_emitted_and_unenrolled_repos_are_counted(self):
        active = [
            {"id": 42, "archived": False, "owner": {"login": "owner"}},
            {"id": 43, "archived": False, "owner": {"login": "owner"}},
        ]
        output = io.StringIO()
        with (
            patch.dict(os.environ, {"UPKEEP_APP_ID": "8", "UPKEEP_BOT_ID": "9", "UPKEEP_OWNER": "owner",
                                    "UPKEEP_BINARY": "upkeep", "UPKEEP_PRIVATE_KEY": "key",
                                    "UPKEEP_PIN_POLICIES": json.dumps({"version": 1, "pins": [POLICY]})}),
            patch.object(publisher, "discover_installation", return_value=7),
            patch.object(publisher, "installation_repositories", return_value=active),
            patch.object(publisher.Runner, "run_consumer", side_effect=publisher.SchedulerError("private diagnostic")),
            contextlib.redirect_stdout(output),
        ):
            self.assertEqual(publisher.run(), 1)
            self.assertNotIn("UPKEEP_PRIVATE_KEY", os.environ)
            self.assertNotIn("UPKEEP_PIN_POLICIES", os.environ)
        self.assertIn("Active repositories evaluated: 2", output.getvalue())
        self.assertIn("workflow publication not_enrolled: 1", output.getvalue())
        self.assertNotIn("private diagnostic", output.getvalue())


if __name__ == "__main__":
    unittest.main()
