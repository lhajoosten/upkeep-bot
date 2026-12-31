"""Verify recurring scope, private recovery evidence and exact publication replay."""
import hashlib
import json
import tempfile
import unittest
from dataclasses import asdict
from pathlib import Path
from unittest.mock import patch

import github_recurring_bundle as bundle
import github_recurring_candidates as selection
import github_recurring_policy as policy
import github_recurring_publisher as publisher
from github_scheduler import SchedulerError

SCOPE = policy.Scope("npm", "docker.io/library/node@sha256:" + "a" * 64, ["package.json"])
REPOSITORY = policy.Repository(42, True, (SCOPE,))
REPO = {"id": 42, "private": True, "default_branch": "main", "full_name": "fixture/test"}
CANDIDATE = {"kind": "individual", "manifest": "package.json", "group": "dependencies", "package": "widget", "target": "1.2.4"}
BASE = "b" * 40


class RecurringPolicyTests(unittest.TestCase):
    def test_scope_and_exact_registry_policy(self):
        data = {"version": 1, "consumers": [asdict(REPOSITORY), asdict(policy.Repository(43, False, ())) ]}
        parsed = policy.policies(json.dumps(data))
        self.assertEqual(parsed[42], REPOSITORY)
        fresh = SCOPE.seed_policy(REPOSITORY, BASE, CANDIDATE)
        self.assertEqual(fresh["approved_base"], BASE)
        self.assertEqual(fresh["minimum_days"], 7)
        self.assertTrue(fresh["allow_public_registry"])
        with self.assertRaises(SchedulerError):
            SCOPE.seed_policy(REPOSITORY, BASE, {**CANDIDATE, "manifest": "other/package.json"})
        with self.assertRaises(SchedulerError):
            policy.Scope("pnpm", SCOPE.resolver_image, ["package.json"]).validate()
        with self.assertRaises(SchedulerError):
            policy.Repository(42, True, (SCOPE, SCOPE)).validate()

    def test_python_group_approval_is_confined_to_one_project(self):
        scope = policy.Scope("python", "ghcr.io/astral-sh/uv@sha256:" + "a" * 64, ["backend/pyproject.toml"])
        repository = policy.Repository(42, True, (scope,))
        member = {"kind": "individual", "manifest": "backend/pyproject.toml", "group": "project", "package": "widget", "target": "2.0"}
        group = {"kind": "python_group", "manifest": member["manifest"], "update_group": "runtime", "members": [member]}
        approved = scope.seed_policy(repository, BASE, group)
        self.assertEqual(approved["candidate"], group)
        self.assertTrue(approved["python_groups"])
        for invalid in ({**group, "manifest": "other/pyproject.toml"}, {**group, "members": [member, member]}):
            with self.assertRaises(SchedulerError):
                scope.seed_policy(repository, BASE, invalid)
        with self.assertRaises(SchedulerError):
            SCOPE.seed_policy(REPOSITORY, BASE, group)

    def test_workspace_selection_is_batched_and_fails_closed_on_legacy_output(self):
        deps = [{"name": "demo", "version": v} for v in ("1.2.3", "0.2.3", "1.2.3")]
        cache = selection.MetadataCache(["upkeep", "inspect", "npm"], deps)
        with patch.object(selection, "native", return_value=b'{"1.2.3":["1.3.0","1.2.4"],"0.2.3":["0.2.4"]}') as native:
            self.assertEqual(cache.versions("demo", "1.2.3"), ["1.3.0", "1.2.4"])
            self.assertEqual(cache.versions("demo", "0.2.3"), ["0.2.4"])
            native.assert_called_once()
            self.assertEqual(native.call_args.args[0][-5:], ["--workspace-baseline", "0.2.3", "--workspace-baseline", "1.2.3", "demo"])
        cache = selection.MetadataCache(["upkeep", "inspect", "npm"], deps)
        with patch.object(selection, "native", return_value=b'[]'):
            self.assertEqual(cache.versions("demo", "1.2.3"), [])
            self.assertFalse(cache.complete)

    def test_declared_group_uses_a_shared_eligible_target(self):
        first = {"name": "first", "manifest": "package.json", "group": "dependencies", "version": "19.2.0", "constraint": "19.2.0", "catalog": None, "workspace": None}
        second = {**first, "name": "second"}
        members = [selection.member_identity(dep) for dep in (first, second)]
        class Metadata:
            def full(self, name):
                return False
            def versions(self, name, baseline):
                return ["19.3.2", "19.3.1"] if name == "first" else ["19.3.1"]
        def compatible(_dep, versions, _group):
            return versions[0] if versions else None
        result = selection.grouped_candidate("runtime", members, [first, second], Metadata(), compatible)
        self.assertEqual(result, {"kind": "pnpm_group", "manifest": "package.json", "group": "dependencies", "package": "first", "target": "19.3.1", "update_group": "runtime", "packages": ["first", "second"]})
        incomplete = Metadata()
        self.assertIsNone(selection.grouped_candidate("runtime", members, [first], incomplete, compatible))
        self.assertFalse(incomplete.complete)
        self.assertEqual(selection.grouped_candidate("runtime", members, [first, {**second, "constraint": "^19.2.0"}], Metadata(), compatible), result)
        scope = policy.Scope("pnpm", SCOPE.resolver_image, ["package.json"], "")
        self.assertEqual(scope.seed_policy(REPOSITORY, BASE, result)["candidate"], result)
        from github_uv_cache import approved_policy
        from github_dependency_publisher import Policy
        cache = {"repository_id": 42, "resolver_image": SCOPE.resolver_image, "candidate": result, "approved_base": BASE,
                 "pnpm_workspace": "", "approved_manifests": ["package.json"], "allow_public_registry": True}
        self.assertEqual(approved_policy(json.dumps(cache))["candidate"], result)
        Policy(cache_image="ghcr.io/lhajoosten/cache@sha256:" + "b" * 64, **cache).validate()

    def test_group_target_validates_every_range_and_tries_next_common_version(self):
        scope = policy.Scope("pnpm", SCOPE.resolver_image, ["frontend/package.json"], "frontend")
        dep = {"name": "first", "manifest": "frontend/package.json", "group": "dependencies",
               "version": "19.2.0", "constraint": "^19.2.0"}
        with patch.object(selection, "native", side_effect=[SchedulerError("incompatible"), b"{}"]) as native:
            target = selection.compatible_pnpm_target(("upkeep", Path("/checkout")), scope, dep,
                                                       ["19.4.0", "19.3.1"], ("runtime", ("first", "second")))
        self.assertEqual(target, "19.3.1")
        first, second = [call.args[0] for call in native.call_args_list]
        self.assertIn("19.4.0", first)
        self.assertIn("19.3.1", second)
        self.assertEqual(second[-4:], ["--update-group", "runtime", "--with-package", "second"])
        self.assertNotIn("--lockfile-only", second)

    def test_workspace_scope_mismatch_precedes_metadata(self):
        runner = publisher.Runner(8, 9, 7, "secret", "upkeep")
        scope = policy.Scope("pnpm", SCOPE.resolver_image, ["package.json"], "")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with (patch.object(selection, "workspace_inventory", return_value={"manifests": ["package.json", "other/package.json"]}),
                  patch.object(selection, "native") as native):
                self.assertEqual(selection.workspace_candidates(runner, scope, root, root), selection.Search([], False))
                native.assert_not_called()


class RecoveryTests(unittest.TestCase):
    def setUp(self):
        self.runner = publisher.Runner(8, 9, 7, "secret", "upkeep")

    def test_receipt_pending_count_and_blob_identity(self):
        state = {"version": 1, "entries": {"a" * 64: {"prior": None, "pending": "c" * 64}}}
        raw = json.dumps(state).encode()
        import base64
        response = {"content": base64.b64encode(raw).decode(), "encoding": "base64", "size": len(raw),
                    "sha": hashlib.sha1(f"blob {len(raw)}\0".encode() + raw).hexdigest()}
        ref = {"ref": "refs/heads/upkeep/state", "object": {"type": "commit", "sha": BASE}}
        with patch("github_receipts.api", side_effect=[ref, response]):
            self.assertEqual(publisher.pending_intents(REPO, "read"), 1)
        with patch("github_receipts.api", side_effect=[ref, {**response, "sha": "0" * 40}]):
            with self.assertRaises(SchedulerError):
                publisher.pending_intents(REPO, "read")
        with self.assertRaises(SchedulerError):
            publisher.count_pending({"version": 1, "entries": {"a" * 64: {"prior": None, "pending": None}}})

    def test_bundle_detects_tampered_patch_and_revoked_scope(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = Path(directory)
            patch_path = evidence / "candidate.patch"
            patch_path.write_bytes(b"reviewed patch")
            report = evidence / "prepared.json"
            report.write_text(json.dumps({"base_revision": BASE, "patch_sha256": bundle.digest(patch_path)}))
            descriptor = bundle.Descriptor(42, BASE, asdict(SCOPE), CANDIDATE, bundle.digest(report), bundle.digest(patch_path))
            descriptor.verify(REPOSITORY, evidence)
            with self.assertRaises(SchedulerError):
                descriptor.verify(policy.Repository(42, True, ()), evidence)
            patch_path.write_bytes(b"different patch")
            with self.assertRaises(SchedulerError):
                descriptor.verify(REPOSITORY, evidence)

    def test_bundle_is_never_pushed_if_privacy_is_unverified(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with (patch.object(bundle, "verify_no_anonymous_pull", side_effect=SchedulerError("public package")),
                  patch.object(bundle, "push_image") as push):
                with self.assertRaises(SchedulerError):
                    bundle.publish_bundle(policy.ScopeRevision(REPOSITORY, SCOPE, BASE), CANDIDATE, root, root / "cache")
                push.assert_not_called()
                self.assertFalse((root / "bundle").exists())

    def test_pending_reconciles_exact_original_after_revoking_read_token(self):
        events = []
        descriptor = bundle.Descriptor(42, BASE, asdict(SCOPE), CANDIDATE, "c" * 64, "d" * 64)
        with (patch.object(publisher.Runner, "token", return_value="read"),
              patch.object(publisher, "open_proposals", return_value=[{}]),
              patch.object(publisher, "pending_intents", return_value=1),
              patch.object(publisher, "recovery_bundle", return_value=descriptor),
              patch.object(publisher.Runner, "recovery_revision", return_value=BASE),
              patch.object(publisher, "checkout", side_effect=lambda *args: events.append("checkout")),
              patch.object(publisher, "revoke", side_effect=lambda *args: events.append("revoked")),
              patch.object(publisher.Publication, "preview", side_effect=lambda *args: events.append("preview") or ["exact"]),
              patch.object(publisher.Publication, "publish", side_effect=lambda *args: events.append("publish") or "reconciled") as publish,
              patch.object(publisher, "publish_new") as new):
            self.assertEqual(publisher.run_consumer(self.runner, REPO, REPOSITORY), "reconciled")
            self.assertEqual(events, ["checkout", "revoked", "preview", "publish"])
            publish.assert_called_once_with(["exact"], True)
            new.assert_not_called()

    def test_pending_without_a_matching_base_never_creates_a_new_draft(self):
        descriptor = bundle.Descriptor(42, BASE, asdict(SCOPE), CANDIDATE, "c" * 64, "d" * 64)
        with (patch.object(publisher.Runner, "token", return_value="read"),
              patch.object(publisher, "open_proposals", return_value=[]),
              patch.object(publisher, "pending_intents", return_value=1),
              patch.object(publisher, "recovery_bundle", return_value=descriptor),
              patch.object(publisher, "base_ref", return_value="e" * 40),
              patch.object(publisher, "revoke"),
              patch.object(publisher, "publish_new") as new,
              patch.object(publisher.Publication, "publish") as publish):
            self.assertEqual(publisher.run_consumer(self.runner, REPO, REPOSITORY), "recovery_required")
            new.assert_not_called()
            publish.assert_not_called()

    def test_occupied_repository_does_not_spend_registry_or_cache_budget(self):
        with (patch.object(publisher.Runner, "token", return_value="read"),
              patch.object(publisher, "open_proposals", return_value=[{}]),
              patch.object(publisher, "pending_intents", return_value=0),
              patch.object(publisher, "revoke"),
              patch.object(publisher, "publish_new") as new):
            self.assertEqual(publisher.run_consumer(self.runner, REPO, REPOSITORY), "capacity_deferred")
            new.assert_not_called()

    def test_new_base_and_candidate_publish_only_after_durable_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            publication = publisher.Publication(self.runner, REPO, root / "checkout", root)
            events = []
            second = {**CANDIDATE, "target": "1.2.5"}
            advanced = "e" * 40
            with (patch.object(publisher, "current_revision", return_value=advanced),
                  patch.object(publisher, "discover", return_value=selection.Search([CANDIDATE, second], True)),
                  patch.object(publisher, "prepare_attempt", side_effect=lambda pub, revision, candidate, attempt: events.append(("prepare", revision.base, candidate["target"])) or attempt / "cache"),
                  patch.object(publisher.Publication, "preview", return_value=["verified"]),
                  patch.object(publisher, "verify_idle", return_value=None),
                  patch.object(publisher, "publish_bundle", side_effect=lambda *args: events.append("persisted")),
                  patch.object(publisher.Publication, "publish", side_effect=lambda *args: events.append("publish") or ("closed_review" if events.count("publish") == 1 else "created"))):
                self.assertEqual(publisher.publish_new(publication, REPOSITORY), "created")
            self.assertEqual(events, [("prepare", advanced, "1.2.4"), "persisted", "publish", ("prepare", advanced, "1.2.5"), "persisted", "publish"])

    def test_refresh_selects_one_exact_enrolled_candidate(self):
        refresh = policy.Refresh(42, 17, BASE, "npm", None, CANDIDATE)
        self.assertEqual(refresh.project(REPOSITORY, "e" * 40), SCOPE)
        self.assertEqual(publisher.refresh_selection([REPO, {"id": 43}], {42: REPOSITORY}, refresh), [REPO])
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            publication = publisher.Publication(self.runner, REPO, root / "checkout", root)
            with (patch.object(publisher, "prepare_attempt", return_value=root / "cache"),
                  patch.object(publisher.Publication, "preview", return_value=["verified"]),
                  patch.object(publisher, "verify_idle", return_value=None),
                  patch.object(publisher, "publish_bundle"),
                  patch.object(publisher.Publication, "publish", return_value="created") as publish):
                self.assertEqual(publisher.publish_attempt(publication, policy.ScopeRevision(REPOSITORY, SCOPE, BASE), CANDIDATE, root, refresh), "created")
                publish.assert_called_once_with(["verified", "--refresh-review", str(root / "refresh.json")])
                self.assertEqual(json.loads((root / "refresh.json").read_text()), refresh.approval())

    def test_bundle_push_failure_never_invokes_native_publication(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            publication = publisher.Publication(self.runner, REPO, root / "checkout", root)
            with (patch.object(publisher, "prepare_attempt", return_value=root / "cache"),
                  patch.object(publisher.Publication, "preview", return_value=["verified"]),
                  patch.object(publisher, "verify_idle", return_value=None),
                  patch.object(publisher, "publish_bundle", side_effect=SchedulerError("push denied")),
                  patch.object(publisher.Publication, "publish") as publish):
                with self.assertRaises(publisher.PublicationFailure) as failure:
                    publisher.publish_attempt(publication, policy.ScopeRevision(REPOSITORY, SCOPE, BASE), CANDIDATE, root)
                self.assertEqual(failure.exception.category, "recurring_bundle")
                publish.assert_not_called()
