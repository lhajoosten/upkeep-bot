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
    def test_canonical_and_alias_must_resolve_to_the_same_repository_id(self):
        with patch.object(
            protection,
            "gh_api",
            side_effect=[
                {"full_name": "example/new-name", "id": 7},
                {"full_name": "example/new-name", "id": 7},
            ],
        ):
            resolved = protection.resolve_repository("example/new-name", ["example/old-name"])
        self.assertEqual(resolved[:2], ("example/new-name", 7))
        with patch.object(
            protection,
            "gh_api",
            side_effect=[
                {"full_name": "example/new-name", "id": 7},
                {"full_name": "example/old-name", "id": 8},
            ],
        ):
            with self.assertRaises(protection.PolicyError):
                protection.resolve_repository("example/new-name", ["example/old-name"])

    def test_live_checks_and_app_identity_are_preserved(self):
        payload = protection.build_protection_payload(
            current_protection(), [{"context": "replacement", "app_id": 42}]
        )
        self.assertEqual(
            payload["required_status_checks"],
            {
                "strict": True,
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
        self.assertNotIn("contexts", payload["required_status_checks"])
        no_checks = protection.build_protection_payload(None, [])
        self.assertIsNone(no_checks["required_status_checks"])

    def test_apply_reads_back_and_verifies_restrictions(self):
        initial = current_protection()
        payloads = []
        repository_updates = []
        immutable_updates = []

        def fake_api(endpoint, *, method="GET", data=None):
            if endpoint == "repos/example/project":
                if method == "PATCH":
                    repository_updates.append(data)
                    return {"full_name": "example/project", "id": 101, **data}
                return {
                    "full_name": "example/project",
                    "id": 101,
                    "delete_branch_on_merge": bool(repository_updates),
                }
            if endpoint == "repos/example/project/immutable-releases":
                if method == "PUT":
                    immutable_updates.append(method)
                    return None
                return {"enabled": bool(immutable_updates), "enforced_by_owner": False}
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
        self.assertEqual(repository_updates, [{"delete_branch_on_merge": True}])
        self.assertEqual(immutable_updates, [])
        self.assertEqual(payloads[0]["restrictions"]["users"], ["octocat"])
        self.assertEqual(payloads[0]["restrictions"]["apps"], ["release-controller"])

    def test_immutable_release_opt_in_requires_apply_and_ready_policy(self):
        calls = []
        unready = {
            "repositories": [
                {"repository": "example/project", "checks": [], "immutable_releases_ready": False}
            ],
            "release_immutability": {"enabled": True},
        }
        with (
            patch.object(protection, "load_policy", return_value=unready),
            patch.object(protection, "gh_api", side_effect=lambda *args, **kwargs: calls.append(args)),
        ):
            result = protection.main(
                ["--repo", "example/project", "--no-checks", "--apply", "--apply-immutable-releases"]
            )
        self.assertEqual(result, 1)
        self.assertEqual(calls, [])

    def test_explicit_immutable_apply_writes_and_verifies(self):
        policy = {
            "branch": "main",
            "repository_settings": {"delete_branch_on_merge": True},
            "release_immutability": {"enabled": True, "ready": True},
            "repositories": [
                {
                    "repository": "example/project",
                    "checks": [],
                    "immutable_releases_ready": True,
                }
            ],
        }
        protection_payload = None
        repo_setting = False
        immutable = False

        def fake_api(endpoint, *, method="GET", data=None):
            nonlocal protection_payload, repo_setting, immutable
            if endpoint == "repos/example/project":
                if method == "PATCH":
                    self.assertEqual(data, {"delete_branch_on_merge": True})
                    repo_setting = True
                return {"full_name": "example/project", "id": 101, "delete_branch_on_merge": repo_setting}
            if endpoint == "repos/example/project/immutable-releases":
                if method == "PUT":
                    immutable = True
                    return None
                return {"enabled": immutable, "enforced_by_owner": False}
            if method == "PUT":
                protection_payload = data
                return None
            if protection_payload is None:
                return None
            bool_keys = {
                "enforce_admins",
                "required_conversation_resolution",
                "allow_force_pushes",
                "allow_deletions",
                "block_creations",
                "required_linear_history",
                "lock_branch",
                "allow_fork_syncing",
            }
            return {
                key: ({"enabled": value} if key in bool_keys else value)
                for key, value in protection_payload.items()
            }

        with (
            patch.object(protection, "load_policy", return_value=policy),
            patch.object(protection, "gh_api", side_effect=fake_api),
        ):
            result = protection.main(
                ["--repo", "example/project", "--no-checks", "--apply", "--apply-immutable-releases"]
            )
        self.assertEqual(result, 0)
        self.assertTrue(repo_setting)
        self.assertTrue(immutable)

    def test_immutable_release_readback_requires_enabled_status(self):
        protection.verify_immutable_releases({"enabled": True, "enforced_by_owner": False})
        with self.assertRaises(protection.PolicyError):
            protection.verify_immutable_releases({"enabled": False, "enforced_by_owner": False})


if __name__ == "__main__":
    unittest.main()
