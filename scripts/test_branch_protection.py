"""Focused offline tests for GitHub branch-protection reconciliation."""

import json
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
            "dismissal_restrictions": {
                "url": "https://example.invalid/dismissal",
                "users_url": "https://example.invalid/dismissal/users",
                "teams_url": "https://example.invalid/dismissal/teams",
                "apps_url": "https://example.invalid/dismissal/apps",
                "users": [{"login": "reviewer", "id": 11, "url": "https://example.invalid/users/reviewer"}],
                "teams": [{"slug": "release-ops", "id": 22, "url": "https://example.invalid/teams/22"}],
                "apps": [{"slug": "review-app", "id": 33, "url": "https://example.invalid/apps/33"}],
            },
            "bypass_pull_request_allowances": {
                "url": "https://example.invalid/bypass",
                "users_url": "https://example.invalid/bypass/users",
                "teams_url": "https://example.invalid/bypass/teams",
                "apps_url": "https://example.invalid/bypass/apps",
                "users": [{"login": "release-bot", "id": 44}],
                "teams": [],
                "apps": [],
            },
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
            "users_url": "https://example.invalid/restrictions/users",
            "teams_url": "https://example.invalid/restrictions/teams",
            "apps_url": "https://example.invalid/restrictions/apps",
            "users": [{"login": "octocat", "id": 55, "avatar_url": "https://example.invalid/avatar"}],
            "teams": [{"slug": "release-ops", "id": 66}],
            "apps": [{"slug": "release-controller", "id": 77}],
        },
        "required_signatures": {"enabled": True},
    }


def get_protection(payload):
    """Model GitHub's GET shape, including wrapped booleans and identity objects."""
    result = json.loads(json.dumps(payload))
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
    for key in bool_keys:
        result[key] = {"enabled": result[key]}
    status = result["required_status_checks"]
    if status is not None:
        status["contexts"] = [check["context"] for check in status["checks"]]
        status["url"] = "https://example.invalid/status"
        status["contexts_url"] = "https://example.invalid/status/contexts"
    reviews = result["required_pull_request_reviews"]
    reviews["url"] = "https://example.invalid/reviews"
    for key in ("dismissal_restrictions", "bypass_pull_request_allowances"):
        if key in reviews and reviews[key] is not None:
            group = reviews[key]
            group.update(
                {
                    "url": "https://example.invalid/review-restrictions",
                    "users_url": "https://example.invalid/review-restrictions/users",
                    "teams_url": "https://example.invalid/review-restrictions/teams",
                    "apps_url": "https://example.invalid/review-restrictions/apps",
                }
            )
            group["users"] = [{"login": item, "id": 1} for item in group["users"]]
            group["teams"] = [{"slug": item, "id": 2} for item in group["teams"]]
            group["apps"] = [{"slug": item, "id": 3} for item in group["apps"]]
    if result["restrictions"] is not None:
        group = result["restrictions"]
        group.update(
            {
                "url": "https://example.invalid/restrictions",
                "users_url": "https://example.invalid/restrictions/users",
                "teams_url": "https://example.invalid/restrictions/teams",
                "apps_url": "https://example.invalid/restrictions/apps",
            }
        )
        group["users"] = [{"login": item, "id": 4} for item in group["users"]]
        group["teams"] = [{"slug": item, "id": 5} for item in group["teams"]]
        group["apps"] = [{"slug": item, "id": 6} for item in group["apps"]]
    return result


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
            payload["required_pull_request_reviews"]["dismissal_restrictions"],
            {"users": ["reviewer"], "teams": ["release-ops"], "apps": ["review-app"]},
        )
        self.assertEqual(
            payload["required_pull_request_reviews"]["bypass_pull_request_allowances"],
            {"users": ["release-bot"], "teams": [], "apps": []},
        )
        self.assertEqual(
            payload["restrictions"],
            {"users": ["octocat"], "teams": ["release-ops"], "apps": ["release-controller"]},
        )
        self.assertTrue(payload["block_creations"])
        self.assertTrue(payload["required_linear_history"])
        self.assertTrue(payload["allow_fork_syncing"])
        self.assertNotIn("required_signatures", payload)

    def test_invalid_get_identity_fails_closed(self):
        invalid_cases = []
        top_level = current_protection()
        top_level["restrictions"]["users"] = [{"id": 55}]
        invalid_cases.append(top_level)
        dismissal = current_protection()
        dismissal["required_pull_request_reviews"]["dismissal_restrictions"]["teams"] = [
            {"id": 22}
        ]
        invalid_cases.append(dismissal)
        bypass = current_protection()
        bypass["required_pull_request_reviews"]["bypass_pull_request_allowances"]["apps"] = [
            {"id": 33}
        ]
        invalid_cases.append(bypass)
        for invalid in invalid_cases:
            with self.subTest(invalid=invalid):
                with self.assertRaises(protection.PolicyError):
                    protection.build_protection_payload(invalid, [])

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
                return None
            if payloads:
                return get_protection(payloads[-1])
            return initial

        with patch.object(protection, "gh_api", side_effect=fake_api):
            result = protection.main(
                ["--repo", "example/project", "--check", "quality=15368", "--apply"]
            )
        self.assertEqual(result, 0)
        self.assertEqual(len(payloads), 1)
        self.assertEqual(repository_updates, [{"delete_branch_on_merge": True}])
        self.assertEqual(immutable_updates, ["PUT"])
        self.assertEqual(payloads[0]["restrictions"]["users"], ["octocat"])
        self.assertEqual(payloads[0]["restrictions"]["apps"], ["release-controller"])

    def test_apply_enables_immutable_releases_for_explicit_new_repository(self):
        policy = {
            "branch": "main",
            "repository_settings": {"delete_branch_on_merge": True},
            "release_immutability": {"enabled": True},
            "repositories": [],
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
                ["--repo", "example/project", "--no-checks", "--apply"]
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
