"""Check private cache policy and anonymous visibility boundary."""
import io
import json
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest.mock import Mock, patch

import github_uv_cache as cache


POLICY = {"repository_id": 42, "approved_base": "b" * 40,
          "resolver_image": "ghcr.io/astral-sh/uv@sha256:" + "a" * 64,
          "candidate": {"kind": "individual", "manifest": "pyproject.toml", "group": "dependency-group:dev",
                        "package": "widget", "target": "2.0"}}


class CacheTests(unittest.TestCase):
    def test_seed_policy_is_bound_to_an_exact_root_python_candidate_and_resolver(self):
        self.assertEqual(cache.approved_policy(json.dumps(POLICY)), POLICY)
        for invalid in ({**POLICY, "resolver_image": "node:latest"},
                        {**POLICY, "candidate": {**POLICY["candidate"], "manifest": "../src/pyproject.toml"}},
                        {**POLICY, "candidate": {**POLICY["candidate"], "kind": "group"}}):
            with self.assertRaises(cache.SchedulerError):
                cache.approved_policy(json.dumps(invalid))

    def test_nested_manifest_has_an_exact_path_and_no_symlink_parents(self):
        policy = {**POLICY, "candidate": {**POLICY["candidate"], "manifest": "backend/pyproject.toml"}}
        self.assertEqual(cache.approved_policy(json.dumps(policy)), policy)
        for raw in ("/backend/pyproject.toml", "backend/../pyproject.toml", "backend//pyproject.toml", "backend\\pyproject.toml"):
            with self.assertRaises(cache.SchedulerError):
                cache.manifest_path(raw)
        with tempfile.TemporaryDirectory() as directory:
            checkout = Path(directory)
            (checkout / "real").mkdir()
            (checkout / "backend").symlink_to(checkout / "real", target_is_directory=True)
            with self.assertRaises(cache.SchedulerError):
                cache.project_directory(checkout, cache.manifest_path("backend/pyproject.toml"))

    def test_only_approved_nonrouting_uv_packaging_settings_are_accepted(self):
        cache.validate_uv_settings({"package": False})
        cache.validate_uv_settings({"build-backend": {"module-root": ""}})
        for invalid in ({"index": [{"url": "https://other.invalid"}]},
                        {"build-backend": {"module-root": "../other"}}, {"package": "false"}):
            with self.assertRaises(cache.SchedulerError):
                cache.validate_uv_settings(invalid)

    def test_registry_and_artifact_origins_must_be_public_pypi(self):
        package = {"source": {"registry": cache.PYPI}, "wheels": [{"url": "https://files.pythonhosted.org/packages/widget.whl"}]}
        cache.validate_package_source(package)
        for invalid in ({**package, "source": {"registry": "https://other.invalid"}},
                        {**package, "wheels": [{"url": "https://files.pythonhosted.org@other.invalid/widget.whl"}]},
                        {**package, "source": {"git": "https://other.invalid"}}):
            with self.assertRaises(cache.SchedulerError):
                cache.validate_package_source(invalid)

    def test_npm_cache_accepts_only_public_registry_lock_entries(self):
        cache.validate_npm_source({"resolved": "https://registry.npmjs.org/widget/-/widget-1.0.0.tgz", "integrity": "sha512-x"})
        for invalid in ({"resolved": "https://other.invalid/pkg.tgz", "integrity": "sha512-x"},
                        {"resolved": "https://registry.npmjs.org@other.invalid/pkg.tgz", "integrity": "sha512-x"},
                        {"resolved": "https://registry.npmjs.org/widget/-/widget-1.0.0.tgz"}):
            with self.assertRaises(cache.SchedulerError):
                cache.validate_npm_source(invalid)

    def test_npm_seed_runs_both_lock_resolution_and_materialization_without_scripts(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with (patch.object(cache, "run_seed") as run, patch.object(cache, "validate_npm_inputs")):
                cache.seed_npm("sha256:" + "a" * 64, workspace, workspace)
            self.assertEqual(run.call_count, 2)
            self.assertIn("--package-lock-only", run.call_args_list[0].args[0])
            for call in run.call_args_list:
                self.assertIn("--ignore-scripts", call.args[0])
                self.assertIn("https://registry.npmjs.org", call.args[0])

    def test_pnpm_group_seeds_all_range_selectors_after_applying_exact_edits(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            project = Mock(version="12.30.0", cli="upkeep", dependency={"manifest": "package.json"},
                           range_selectors=("first@2.1.3", "second@2.1.3"))
            events = []
            project.apply_edit.side_effect = lambda _: events.append("edit")
            with (patch.object(cache, "run_seed", side_effect=lambda args: events.append(args)) as run,
                  patch.object(cache, "clean_pnpm_cache"), patch.object(cache, "write_json")):
                cache.seed_pnpm("sha256:" + "a" * 64, project, workspace / "project", workspace / "cache")
            preflight = run.call_args_list[0].args[0]
            self.assertEqual(preflight[-3:], ["--preparation", "--resolver-version", "12.30.0"])
            self.assertEqual(events[2], "edit")
            self.assertEqual(run.call_args_list[2].args[0][-2:], ["first@2.1.3", "second@2.1.3"])
            self.assertIn("--no-save", run.call_args_list[2].args[0])
            self.assertEqual(run.call_args_list[3].args[0], preflight)
            self.assertIn("--frozen-lockfile", run.call_args_list[-1].args[0])
            for call in (run.call_args_list[1], run.call_args_list[2], run.call_args_list[-1]):
                self.assertIn("PNPM_CONFIG_SKILLS_DIRS=[]", call.args[0])

    def test_pnpm_seed_checks_selected_tool_before_running_container(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            project = Mock(version="12.29.0", cli="upkeep")
            with patch.object(cache, "run_seed", side_effect=cache.SchedulerError("unsupported tool")) as run:
                with self.assertRaises(cache.SchedulerError):
                    cache.seed_pnpm("sha256:" + "a" * 64, project, workspace / "project", workspace / "cache")
            run.assert_called_once_with(["upkeep", "pnpm-inventory", "--path", str(workspace / "project"),
                                         "--preparation", "--resolver-version", "12.29.0"])
            project.apply_edit.assert_not_called()
            self.assertFalse((workspace / "cache").exists())

    def test_pnpm_seed_keeps_older_resolvers_for_workspaces_without_skill_settings(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            project = Mock(version="12.29.0", cli="upkeep", range_selectors=())
            with (patch.object(cache, "run_seed") as run, patch.object(cache, "clean_pnpm_cache"),
                  patch.object(cache, "write_json")):
                cache.seed_pnpm("sha256:" + "a" * 64, project, workspace / "project", workspace / "cache")
            calls = [call.args[0] for call in run.call_args_list if call.args[0][0] == "docker"]
            self.assertEqual(len(calls), 3)
            for call in calls:
                self.assertNotIn("PNPM_CONFIG_SKILLS_DIRS=[]", call)

    def test_cache_input_cannot_follow_a_symlink(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            target = path / "target.toml"
            target.write_text("version=1")
            (path / "link.toml").symlink_to(target)
            with self.assertRaises(cache.SchedulerError):
                cache.bounded_toml(path / "link.toml")

    def test_root_only_discovery_excludes_other_tracked_python_projects(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with (patch.object(cache.subprocess, "check_output", return_value=b"pyproject.toml\0nested/pyproject.toml\0"),
                  patch.object(cache, "command_json", return_value=(0, {"manifests": ["pyproject.toml"]})) as scan):
                config = cache.project_config(cache.Runner(1, 2, 3, "key", "upkeep"), workspace, workspace, "pyproject.toml")
            self.assertEqual(json.loads(config.read_text())["exclude_paths"], ["nested/pyproject.toml"])
            self.assertIn("scan", scan.call_args.args[0])
            with (patch.object(cache.subprocess, "check_output", return_value=b"pyproject.toml\0nested/pyproject.toml\0"),
                  patch.object(cache, "command_json", return_value=(0, {"manifests": ["pyproject.toml", "nested/pyproject.toml"]}))):
                with self.assertRaises(cache.SchedulerError):
                    cache.project_config(cache.Runner(1, 2, 3, "key", "upkeep"), workspace, workspace, "pyproject.toml")

    def test_python_group_projection_cannot_extend_project_scope_or_routing(self):
        rules = {"runtime": {"ecosystem": "python", "packages": ["first", "second"], "manifests": ["backend/pyproject.toml"]}}
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with (patch.object(cache.subprocess, "check_output", return_value=b"backend/pyproject.toml\0other/pyproject.toml\0"),
                  patch.object(cache, "command_json", side_effect=[(0, rules), (0, {"manifests": ["backend/pyproject.toml"]})]) as command):
                config = cache.project_config(cache.Runner(1, 2, 3, "key", "upkeep"), workspace, workspace, "backend/pyproject.toml", True)
            self.assertEqual(json.loads(config.read_text()), {"version": 1, "managers": ["python"],
                "exclude_paths": ["other/pyproject.toml"], "updates": {"groups": rules}})
            self.assertIn("group-policy", command.call_args_list[0].args[0])

    def test_python_group_seed_selects_all_independent_targets(self):
        candidate = {"members": [{"package": "first", "target": "2.1"}, {"package": "second", "target": "4.3"}]}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.object(cache, "run_seed") as run:
                cache.seed_uv("sha256:" + "a" * 64, root, root, candidate)
            self.assertEqual(run.call_args.args[0][-4:], ["--upgrade-package", "first==2.1", "--upgrade-package", "second==4.3"])

    def test_group_cache_preparation_requests_verified_json_and_rechecks_targets(self):
        member = {"kind": "individual", "manifest": "backend/pyproject.toml", "group": "project", "package": "widget", "target": "2.0"}
        candidate = {"kind": "python_group", "manifest": member["manifest"], "update_group": "runtime", "members": [member]}
        policy = {**POLICY, "candidate": candidate, "python_groups": True, "allow_public_registry": True}
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with (patch.object(cache, "project_directory", return_value=workspace), patch.object(cache, "validate_inputs"),
                  patch.object(cache, "project_config", return_value=workspace / "config.json"),
                  patch.object(cache, "select_plan", return_value=(workspace / "plan.json", [candidate], "manifest")),
                  patch.object(cache, "pull", return_value="sha256:" + "a" * 64), patch.object(cache, "seed"),
                  patch.object(cache, "verify_seed") as verify):
                cache.prepare_registry_cache(cache.Runner(1, 2, 3, "key", "upkeep"), {"private": True}, policy, workspace, workspace)
            self.assertIn("--report", verify.call_args.args[0])
            self.assertIn("--update-group=runtime", verify.call_args.args[0])

    def test_group_target_drift_stops_before_cache_resolution(self):
        member = {"kind": "individual", "manifest": "backend/pyproject.toml", "group": "project", "package": "widget", "target": "2.0"}
        candidate = {"kind": "python_group", "manifest": member["manifest"], "update_group": "runtime", "members": [member]}
        changed = {**candidate, "members": [{**member, "target": "2.1"}]}
        policy = {**POLICY, "candidate": candidate, "python_groups": True, "allow_public_registry": True}
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            with (patch.object(cache, "project_directory", return_value=workspace), patch.object(cache, "validate_inputs"),
                  patch.object(cache, "project_config", return_value=workspace / "config.json"),
                  patch.object(cache, "select_plan", return_value=(workspace / "plan.json", [changed], "manifest")),
                  patch.object(cache, "pull") as pull):
                with self.assertRaises(cache.SchedulerError):
                    cache.prepare_registry_cache(cache.Runner(1, 2, 3, "key", "upkeep"), {"private": True}, policy, workspace, workspace)
            pull.assert_not_called()

    def test_anonymous_access_must_be_explicitly_denied(self):
        forbidden = urllib.error.HTTPError("https://ghcr.io/token", 403, "Forbidden", {}, None)
        with patch.object(cache.urllib.request, "build_opener") as make_opener:
            make_opener.return_value.open.side_effect = forbidden
            cache.verify_no_anonymous_pull()
            make_opener.return_value.open.side_effect = [io.BytesIO(b'{"token":"anonymous"}'), io.BytesIO(b'{}')]
            with self.assertRaises(cache.SchedulerError):
                cache.verify_no_anonymous_pull()

    def test_private_payload_never_pushed_when_bootstrap_is_public(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            data = workspace / "data"
            data.mkdir()
            (data / "private-cache").write_text("private payload")
            with (patch.object(cache, "docker"),
                  patch.object(cache, "push_image", return_value="sha256:" + "a" * 64) as push,
                  patch.object(cache, "verify_no_anonymous_pull", side_effect=cache.SchedulerError("public"))):
                with self.assertRaises(cache.SchedulerError):
                    cache.publish_cache(data, workspace / "image", "42")
            push.assert_called_once_with(workspace / "image", "bootstrap")
            self.assertFalse((workspace / "image/seed/private-cache").exists())


if __name__ == "__main__":
    unittest.main()
