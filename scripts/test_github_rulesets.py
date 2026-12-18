"""Regression tests for the GitHub ruleset reconciliation policy."""
import copy
import unittest

from github_rulesets import PolicyError, changes, upkeep_rulesets


class RulesetTests(unittest.TestCase):
    def setUp(self):
        self.main = {
            "id": 10,
            "name": "Require scoped PR titles on main",
            "target": "branch",
            "bypass_actors": [],
            "enforcement": "active",
            "conditions": {"ref_name": {"include": ["refs/heads/main"], "exclude": []}},
            "rules": [
                {"type": "deletion"},
                {"type": "non_fast_forward"},
                {"type": "pull_request", "parameters": {
                    "allowed_merge_methods": ["squash"],
                    "required_approving_review_count": 1,
                    "required_review_thread_resolution": False,
                }},
                {"type": "required_status_checks", "parameters": {
                    "required_status_checks": [{"context": "quality", "integration_id": 15368}],
                    "strict_required_status_checks_policy": True,
                }},
            ],
        }
        self.release = {
            "id": 11, "name": "Rolling Release proposal branch writes",
            "target": "branch", "enforcement": "active",
            "conditions": {"ref_name": {"include": ["refs/heads/release/next"], "exclude": []}},
            "bypass_actors": [{"actor_id": 22, "actor_type": "Integration", "bypass_mode": "always"}],
            "rules": [{"type": "creation"}, {"type": "update"}, {"type": "deletion"}],
        }

    def test_preserves_other_rules_and_existing_approvals(self):
        original = copy.deepcopy([self.main, self.release])
        plan = changes([self.main, self.release], 33)
        self.assertEqual([identifier for identifier, _ in plan], [10, None, None, None])
        updated = plan[0][1]
        self.assertEqual(updated["rules"][2]["parameters"]["required_approving_review_count"], 1)
        self.assertTrue(updated["rules"][2]["parameters"]["required_review_thread_resolution"])
        self.assertEqual(updated["rules"][3], self.main["rules"][3])
        self.assertEqual([self.main, self.release], original)
        self.assertEqual(plan[1][1]["bypass_actors"], [
            {"actor_id": 33, "actor_type": "Integration", "bypass_mode": "always"}])
        self.assertEqual(plan[2][1]["bypass_actors"], [])
        self.assertIn({"type": "non_fast_forward"}, plan[2][1]["rules"])
        state = plan[3][1]
        self.assertEqual(state["conditions"]["ref_name"]["include"], ["refs/heads/upkeep/state"])
        self.assertEqual(state["rules"], [{"type": "deletion"}])
        self.assertEqual(state["bypass_actors"], [])

    def test_idempotent_after_readback(self):
        plan = changes([self.main, self.release], 33)
        live = [{"id": identifier or pos + 100, **desired} for pos, (identifier, desired) in enumerate(plan)]
        self.assertEqual(changes([*live, self.release], 33), [])

    def test_refuses_to_replace_different_existing_upkeep_rule(self):
        existing = upkeep_rulesets(44)[0]
        with self.assertRaises(PolicyError):
            changes([self.main, self.release, {"id": 12, **existing}], 33)


if __name__ == "__main__":
    unittest.main()
