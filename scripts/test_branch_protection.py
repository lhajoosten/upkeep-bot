"""Focused offline tests for GitHub branch-protection reconciliation."""

import unittest
from unittest.mock import patch

import branch_protection as protection


def current_protection():
    return {
        "required_status_checks": {
            "strict": False,
            "contexts": ["quality"],
            "checks": [{"context": "quality", "app_id": 15368}],
        },
        "required_pull_request_reviews": {
            "url": "https://example.invalid/reviews",
            "required_approving_review_count": 2,
            "require_code_owner_reviews": True,
            "dismiss_stale_reviews": True,
            "require_last_push_approval": True,
        },
        "enforce_admins": {"enabled": True},
        "required_conversation_resolution": {"enabled": False},
        "allow_force_pushes": {"enabled": False},
        "allow_deletions": {"enabled": False},
        "block_creations": {"enabled": True},
        "required_linear_history": {"enabled": True},
        "lock_branch": {"enabled": False},
        "allow_fork_syncing": {"enabled": True},
        "restrictions": {
            "url": "https://example.invalid/restrictions",
            "users": ["octocat"],
            "teams": [],
            "apps": ["release-controller"],
        },
        "required_signatures": {"enabled": True},
    }


class BranchProtectionTests(unittest.TestCase):
    def test_live_checks_and_app_identity_are_preserved(self):
        payload = protection.build_protection_payload(
            current_protection(), [{"context": "replacement", "app_id": 42}]
        )
        self.assertEqual(
            payload["required_status_checks"],
            {
                "strict": True,
                "contexts": ["quality"],
                "checks": [{"context": "quality", "app_id": 15368}],
            },
        )

    def test_stricter_review_and_repository_restrictions_are_preserved(self):
        payload = protection.build_protection_payload(current_protection(), [])
        self.assertEqual(payload["required_pull_request_reviews"]["required_approving_review_count"], 2)
        self.assertTrue(payload["required_pull_request_reviews"]["require_code_owner_reviews"])
        self.assertTrue(payload["required_pull_request_reviews"]["dismiss_stale_reviews"])
        self.assertTrue(payload["required_pull_request_reviews"]["require_last_push_approval"])
        self.assertEqual(
            payload["restrictions"],
            {"users": ["octocat"], "teams": [], "apps": ["release-controller"]},
        )
        self.assertTrue(payload["block_creations"])
        self.assertTrue(payload["required_linear_history"])
        self.assertTrue(payload["allow_fork_syncing"])
        self.assertNotIn("required_signatures", payload)

    def test_unprotected_repository_uses_explicit_checks_and_can_have_none(self):
        checks = [{"context": "quality", "app_id": 15368}]
        payload = protection.build_protection_payload(None, checks)
        self.assertEqual(payload["required_status_checks"]["checks"], checks)
        self.assertTrue(payload["required_status_checks"]["strict"])
        no_checks = protection.build_protection_payload(None, [])
        self.assertIsNone(no_checks["required_status_checks"])

    def test_apply_reads_back_and_verifies_restrictions(self):
        initial = current_protection()
        payloads = []

        def fake_api(endpoint, *, method="GET", data=None):
            if endpoint == "repos/example/project":
                return {"full_name": "example/project", "id": 101}
            if method == "PUT":
                payloads.append(data)
                # GitHub GET wraps several boolean settings and adds resource URLs.
                return None
            if payloads:
                return {
                    **payloads[-1],
                    "required_status_checks": {
                        **payloads[-1]["required_status_checks"],
                        "url": "https://example.invalid/status",
                    },
                    "required_pull_request_reviews": {
                        **payloads[-1]["required_pull_request_reviews"],
                        "url": "https://example.invalid/reviews",
                    },
                    "enforce_admins": {"enabled": payloads[-1]["enforce_admins"]},
                    "required_conversation_resolution": {
                        "enabled": payloads[-1]["required_conversation_resolution"]
                    },
                    "allow_force_pushes": {"enabled": payloads[-1]["allow_force_pushes"]},
                    "allow_deletions": {"enabled": payloads[-1]["allow_deletions"]},
                    "block_creations": {"enabled": payloads[-1]["block_creations"]},
                    "required_linear_history": {"enabled": payloads[-1]["required_linear_history"]},
                    "lock_branch": {"enabled": payloads[-1]["lock_branch"]},
                    "allow_fork_syncing": {"enabled": payloads[-1]["allow_fork_syncing"]},
                    "restrictions": {
                        **payloads[-1]["restrictions"],
                        "url": "https://example.invalid/restrictions",
                    },
                }
            return initial

        with patch.object(protection, "gh_api", side_effect=fake_api):
            result = protection.main(
                ["--repo", "example/project", "--check", "quality=15368", "--apply"]
            )
        self.assertEqual(result, 0)
        self.assertEqual(len(payloads), 1)
        self.assertEqual(payloads[0]["restrictions"]["users"], ["octocat"])
        self.assertEqual(payloads[0]["restrictions"]["apps"], ["release-controller"])


if __name__ == "__main__":
    unittest.main()
