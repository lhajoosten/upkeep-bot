"""Verify fixed-scope registry failure diagnostics never expose raw details."""
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

import github_registry_cases as registry
from github_pin_publisher import PublicationFailure
from github_scheduler import GitHubRequestError, SchedulerError


class FakePublisher:
    app_id = registry.APP_ID
    bot_id = registry.BOT_ID
    upkeep = "/unused"

    def __init__(self, outcomes):
        self.outcomes = list(outcomes)
        self.calls = []

    def invoke_publication(self, repo, args):
        self.calls.append((repo, args))
        outcome = self.outcomes.pop(0)
        if isinstance(outcome, BaseException):
            raise outcome
        return outcome


class RegistryDiagnosticTests(unittest.TestCase):
    def test_publish_stage_keeps_safe_publication_category_only(self):
        with self.assertRaises(registry.CanaryStageFailure) as caught:
            with registry.diagnostic_stage("native_publish"):
                raise PublicationFailure("native_command")
        line = registry.safe_failure_message(caught.exception)
        self.assertEqual(line, "private registry failed closed stage=native_publish category=native_command error_type=PublicationFailure")
        self.assertNotIn("token", line)

    def test_github_http_status_is_reported_without_response_body(self):
        with self.assertRaises(registry.CanaryStageFailure) as caught:
            with registry.diagnostic_stage("mint_scoped_token"):
                raise GitHubRequestError(403)
        line = registry.safe_failure_message(caught.exception)
        self.assertEqual(line, "private registry failed closed stage=mint_scoped_token error_type=GitHubRequestError http_status=403")

    def test_actual_rc3_monitor_and_prepare_nonzero_paths_report_exit_code(self):
        runner = FakePublisher([])
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            config, plan, cache = root / "config.json", root / "plan.json", root / "cache"
            with patch.object(registry, "command_json", return_value=(4, {})):
                with self.assertRaises(registry.CanaryStageFailure) as monitor_error:
                    registry.verified_lockfile_plan(runner, root, root, config)
                inputs = registry.LockfileInputs(runner, root, root, config, plan, cache, "sha256:" + "b" * 64)
                with self.assertRaises(registry.CanaryStageFailure) as prepare_error:
                    registry.prepare_lockfile_report(inputs)
        expected = "private registry failed closed stage=preview_preparation reason=rc3_exit exit_code=4"
        self.assertEqual(registry.safe_failure_message(monitor_error.exception), expected)
        self.assertEqual(registry.safe_failure_message(prepare_error.exception), expected)

    def test_structured_refusal_reason_is_mapped_without_message_text(self):
        with self.assertRaises(registry.CanaryStageFailure) as caught:
            with registry.diagnostic_stage("patch_digest"):
                raise SchedulerError("approved patch digest does not match prepared bytes")
        self.assertEqual(registry.safe_failure_message(caught.exception),
                         "private registry failed closed stage=patch_digest reason=approved_digest_mismatch")

    def test_unknown_exception_message_and_hostile_category_are_not_logged(self):
        with self.assertRaises(registry.CanaryStageFailure) as caught:
            with registry.diagnostic_stage("native_readback"):
                raise SchedulerError("private-file=manifest.json bearer=secret-value")
        line = registry.safe_failure_message(caught.exception)
        self.assertEqual(line, "private registry failed closed stage=native_readback error_type=SchedulerError")
        self.assertNotIn("manifest.json", line)
        self.assertNotIn("secret-value", line)

        error = registry.CanaryStageFailure("native_publish", {"category": "token=secret-value"})
        self.assertEqual(registry.safe_failure_message(error),
                         "private registry failed closed stage=native_publish category=publication_failure")
        self.assertNotIn("secret-value", registry.safe_failure_message(error))

    def test_publish_lockfile_reports_the_native_token_category_without_raw_error(self):
        runner = FakePublisher([PublicationFailure("publication_token_http_403")])
        repo = {"id": registry.REPO_ID, "full_name": registry.REPO}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            context = registry.RunContext("publish", "a" * 64, runner, repo, root, root, registry.BASE_SHA)
            prepared = registry.PreparedLockfile(
                preview={"patch_sha256": "a" * 64}, rendered={"title": "fixed"},
                patch=root / "candidate.patch", report=root / "report.json", resolver_input="sha256:" + "b" * 64)
            with self.assertRaises(registry.CanaryStageFailure) as caught:
                registry.publish_lockfile(context, prepared)
        self.assertEqual(registry.safe_failure_message(caught.exception),
                         "private registry failed closed stage=native_publish category=publication_token_http_403 error_type=PublicationFailure")
        self.assertEqual(len(runner.calls), 1)

    def test_digest_mismatch_blocks_publication_and_reports_safe_refusal(self):
        runner = FakePublisher(["created"])
        repo = {"id": registry.REPO_ID, "full_name": registry.REPO}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            context = registry.RunContext("publish", "c" * 64, runner, repo, root, root, registry.BASE_SHA)
            prepared = registry.PreparedLockfile(
                preview={"patch_sha256": "a" * 64}, rendered={"title": "fixed"},
                patch=root / "candidate.patch", report=root / "report.json", resolver_input="sha256:" + "b" * 64)
            with self.assertRaises(registry.CanaryStageFailure) as caught:
                registry.publish_lockfile(context, prepared)
        self.assertEqual(registry.safe_failure_message(caught.exception),
                         "private registry failed closed stage=patch_digest reason=approved_digest_mismatch")
        self.assertEqual(runner.calls, [])

    def test_readback_failure_is_staged_and_redacted_after_replay(self):
        runner = FakePublisher(["created", "existing"])
        repo = {"id": registry.REPO_ID, "full_name": registry.REPO}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            context = registry.RunContext("publish", "a" * 64, runner, repo, root, root, registry.BASE_SHA)
            prepared = registry.PreparedLockfile(
                preview={"patch_sha256": "a" * 64}, rendered={"title": "fixed"},
                patch=root / "candidate.patch", report=root / "report.json", resolver_input="sha256:" + "b" * 64)
            with patch.object(registry, "verify_app_pr", side_effect=SchedulerError("private PR body data")):
                with self.assertRaises(registry.CanaryStageFailure) as caught:
                    registry.publish_lockfile(context, prepared)
        self.assertEqual(registry.safe_failure_message(caught.exception),
                         "private registry failed closed stage=native_readback error_type=SchedulerError")
        self.assertEqual(len(runner.calls), 2)

    def test_unknown_stage_is_reduced_to_preflight(self):
        error = registry.CanaryStageFailure("private-repo-name", {"error_type": "Exception"})
        self.assertEqual(registry.safe_failure_message(error),
                         "private registry failed closed stage=preflight error_type=Exception")


if __name__ == "__main__":
    unittest.main()
