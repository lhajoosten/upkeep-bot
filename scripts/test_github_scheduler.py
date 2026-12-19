"""Exercise scheduler permission, privacy and isolation behavior."""
import contextlib
import io
import json
import os
import subprocess
import unittest
from unittest.mock import patch

import github_scheduler as scheduler


class SchedulerTests(unittest.TestCase):
    def test_publication_skips_archived_approved_repositories(self):
        active = {"id": 1, "archived": False, "owner": {"login": "owner"}}
        archived = {"id": 2, "archived": True, "owner": {"login": "owner"}}
        foreign = {"id": 3, "archived": False, "owner": {"login": "other"}}
        unapproved = {"id": 4, "archived": False, "owner": {"login": "owner"}}
        repositories = [active, archived, foreign, unapproved]
        self.assertEqual(
            scheduler.publication_repositories(repositories, "owner", {1, 2}), [active, unapproved]
        )
        with self.assertRaises(scheduler.SchedulerError):
            scheduler.publication_repositories(repositories, "owner", {1, 3})
        with self.assertRaises(scheduler.SchedulerError):
            scheduler.publication_repositories(repositories, "owner", {1, 5})
        with self.assertRaises(scheduler.SchedulerError):
            scheduler.publication_repositories([archived], "owner", {2})

    def test_private_consumer_skips_online_monitor_and_revokes_before_scan(self):
        repo = {"id": 42, "private": True}
        calls = []
        with (
            patch.object(scheduler, "jwt", return_value="app"),
            patch.object(scheduler, "mint", return_value="single-repo-token") as mint,
            patch.object(scheduler, "list_items", return_value=[{"id": 42}]),
            patch.object(scheduler, "checkout", side_effect=lambda *args: calls.append("checkout")),
            patch.object(scheduler, "revoke", side_effect=lambda *args: calls.append("revoke")),
            patch.object(scheduler, "check", side_effect=lambda _, __, cmd, ___, *rest: calls.append(cmd) or "complete"),
            patch.object(scheduler, "pnpm_workspace_roots", return_value=[]),
            patch.object(scheduler, "check_cargo_workspaces", return_value=None),
        ):
            results = scheduler.run_consumer(repo, 7, 8, "key", "upkeep")
        mint.assert_called_once_with(7, "app", {"contents": "read"}, 42)
        self.assertEqual(calls, ["checkout", "revoke", "scan", "inventory", "workflow-pins"])
        self.assertEqual(set(results), {"scan", "inventory", "workflow-pins"})

    def test_rejects_wider_token_before_checkout(self):
        with (
            patch.object(scheduler, "jwt", return_value="app"),
            patch.object(scheduler, "mint", return_value="token"),
            patch.object(scheduler, "list_items", return_value=[{"id": 2}, {"id": 3}]),
            patch.object(scheduler, "checkout") as checkout,
            patch.object(scheduler, "revoke") as revoke,
        ):
            with self.assertRaises(scheduler.SchedulerError):
                scheduler.run_consumer({"id": 2, "private": False}, 7, 8, "key", "upkeep")
        revoke.assert_called_once_with("token")
        checkout.assert_not_called()

    def test_unexpected_token_permissions_are_revoked(self):
        with (
            patch.object(scheduler, "api", return_value={"token": "token", "permissions": {"contents": "write"}}),
            patch.object(scheduler, "revoke") as revoke,
        ):
            with self.assertRaises(scheduler.SchedulerError):
                scheduler.mint(7, "app", {"contents": "read"}, 2)
        revoke.assert_called_once_with("token")

    def test_checkout_failure_revokes_token(self):
        with (
            patch.object(scheduler, "jwt", return_value="app"),
            patch.object(scheduler, "mint", return_value="token"),
            patch.object(scheduler, "list_items", return_value=[{"id": 2}]),
            patch.object(scheduler, "checkout", side_effect=scheduler.SchedulerError("failed")),
            patch.object(scheduler, "revoke") as revoke,
            patch.object(scheduler, "check") as check,
        ):
            with self.assertRaises(scheduler.SchedulerError):
                scheduler.run_consumer({"id": 2, "private": False}, 7, 8, "key", "upkeep")
        revoke.assert_called_once_with("token")
        check.assert_not_called()

    def test_public_summary_omits_private_repository_names_and_errors(self):
        repos = [
            {"id": 1, "private": True, "archived": False, "owner": {"login": "owner"}, "full_name": "owner/private-name"},
            {"id": 2, "private": False, "archived": False, "owner": {"login": "owner"}, "full_name": "owner/public"},
        ]
        output = io.StringIO()
        with (
            patch.dict(os.environ, {"UPKEEP_APP_ID": "8", "UPKEEP_OWNER": "owner", "UPKEEP_BINARY": "upkeep", "UPKEEP_PRIVATE_KEY": "key"}),
            patch.object(scheduler, "jwt", return_value="jwt"),
            patch.object(scheduler, "api", return_value={"id": 8, "owner": {"login": "owner"}}),
            patch.object(scheduler, "list_items", return_value=[{"id": 7, "account": {"login": "owner"}}]),
            patch.object(scheduler, "installation_repositories", return_value=repos),
            patch.object(scheduler, "run_consumer", side_effect=[
                scheduler.SchedulerError("private-name secret diagnostic"), {"monitor": "updates_available"}]),
            contextlib.redirect_stdout(output),
        ):
            self.assertEqual(scheduler.main(), 1)
            self.assertNotIn("UPKEEP_PRIVATE_KEY", os.environ)
        self.assertNotIn("private-name", output.getvalue())
        self.assertNotIn("secret diagnostic", output.getvalue())
        self.assertIn("monitor updates_available: 1", output.getvalue())
        self.assertIn("consumer failed: 1", output.getvalue())

    def test_monitor_supplies_the_repository_target_label(self):
        def run(args, *, stdout, **kwargs):
            self.assertEqual(args, ["upkeep", "monitor", "--path", "/consumer", "--target", "42"])
            stdout.write(b'{"status":"updates_available"}')
            return subprocess.CompletedProcess(args, 0)
        from pathlib import Path
        with patch.object(scheduler.subprocess, "run", side_effect=run):
            self.assertEqual(scheduler.check("upkeep", Path("/consumer"), "monitor", "42"),
                             "updates_available")

    def test_workspace_discovery_only_finds_tracked_root_and_nested_definitions(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as directory:
            consumer = Path(directory)
            subprocess.run(["git", "init", "--quiet", directory], check=True)
            nested = consumer / "apps" / "web app"
            nested.mkdir(parents=True)
            for root in (consumer, nested):
                (root / "pnpm-workspace.yaml").write_text("packages: []\n")
            ignored = consumer / "untracked"
            ignored.mkdir()
            (ignored / "pnpm-workspace.yaml").write_text("packages: []\n")
            standalone = consumer / "standalone"
            standalone.mkdir()
            (standalone / "pnpm-lock.yaml").write_text("lockfileVersion: '9.0'\n")
            (consumer / "pnpm-lock.yaml").write_text("lockfileVersion: '9.0'\n")
            subprocess.run(["git", "-C", directory, "add", "pnpm-workspace.yaml", "pnpm-lock.yaml", "apps", "standalone"], check=True)
            self.assertEqual(set(scheduler.pnpm_workspace_roots(consumer)), {consumer, nested, standalone})

    def test_scan_reports_exclusions_and_pnpm_checks_skip_excluded_workspaces(self):
        from pathlib import Path
        consumer = Path("/consumer")
        exclusions = []
        def run(args, *, stdout, **kwargs):
            stdout.write(b'{"exclude_paths":["tests/fixtures"]}')
            return subprocess.CompletedProcess(args, 4)
        with patch.object(scheduler.subprocess, "run", side_effect=run):
            self.assertEqual(scheduler.check("upkeep", consumer, "scan", "42", exclusions), "partial")
        self.assertEqual(exclusions, [Path("tests/fixtures")])
        roots = [consumer / "tests/fixtures", consumer / "tests/fixtures-neighbor"]
        with (patch.object(scheduler, "pnpm_workspace_roots", return_value=roots),
              patch.object(scheduler, "check", return_value="complete") as check):
            self.assertEqual(scheduler.check_pnpm_workspaces("upkeep", consumer, "42", tuple(exclusions)), "complete")
        check.assert_called_once_with("upkeep", roots[1], "pnpm-inventory", "42")

    def test_pnpm_status_accounts_for_all_workspaces(self):
        from pathlib import Path
        consumer = Path("/consumer")
        roots = [consumer, consumer / "nested"]
        with patch.object(scheduler, "pnpm_workspace_roots", return_value=roots):
            for statuses, expected in ((["complete", "complete"], "complete"),
                                       (["partial", "complete"], "partial"),
                                       (["failed", "partial"], "failed")):
                with self.subTest(statuses=statuses), patch.object(scheduler, "check", side_effect=statuses) as check:
                    self.assertEqual(scheduler.check_pnpm_workspaces("upkeep", consumer, "42"), expected)
                    self.assertEqual(check.call_count, 2)
        with patch.object(scheduler, "pnpm_workspace_roots", return_value=[]):
            self.assertIsNone(scheduler.check_pnpm_workspaces("upkeep", consumer, "42"))

    def test_consumer_includes_dedicated_pnpm_inventory(self):
        repo = {"id": 42, "private": True}
        def verify_workspace(_, consumer, target, exclude_paths):
            self.assertTrue(consumer.is_dir())
            self.assertEqual(target, "42")
            self.assertEqual(exclude_paths, ())
            return "partial"
        with (
            patch.object(scheduler, "jwt", return_value="app"),
            patch.object(scheduler, "mint", return_value="token"),
            patch.object(scheduler, "list_items", return_value=[{"id": 42}]),
            patch.object(scheduler, "checkout", side_effect=lambda _, __, destination: destination.mkdir()),
            patch.object(scheduler, "revoke"),
            patch.object(scheduler, "check", return_value="complete"),
            patch.object(scheduler, "check_pnpm_workspaces", side_effect=verify_workspace),
            patch.object(scheduler, "check_cargo_workspaces", return_value="complete"),
        ):
            results = scheduler.run_consumer(repo, 7, 8, "key", "upkeep")
        self.assertEqual(results["pnpm-inventory"], "partial")
        self.assertEqual(results["cargo-inventory"], "complete")

    def test_cargo_workspace_status_uses_repository_relative_roots(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            subprocess.run(["git", "init", "-q", directory], check=True)
            for name in ("", "nested", "ignored"):
                root = repo / name
                root.mkdir(exist_ok=True)
                (root / "Cargo.lock").write_text("version = 4\n")
            subprocess.run(["git", "-C", directory, "add", "."], check=True)
            self.assertEqual(scheduler.workspace_roots(repo, ("Cargo.lock",)), [repo, repo / "ignored", repo / "nested"])
            with patch.object(scheduler, "workspace_roots", return_value=[repo, repo / "ignored", repo / "nested"]):
                with patch.object(scheduler.subprocess, "run", side_effect=[subprocess.CompletedProcess([], 0), subprocess.CompletedProcess([], 4)]) as check:
                    self.assertEqual(scheduler.check_cargo_workspaces("upkeep", repo, (Path("ignored"),)), "partial")
                    self.assertEqual(check.call_count, 2)
                    self.assertEqual(check.call_args_list[1].args[0], ["upkeep", "cargo-inventory", "--path", str(repo), "--workspace", "nested"])

    def test_jwt_signature_is_valid(self):
        key = subprocess.check_output(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048"],
                                      stderr=subprocess.DEVNULL).decode()
        token = scheduler.jwt(42, key)
        header, claims, signature = token.split(".")
        import base64
        parsed = json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))
        self.assertEqual(parsed["iss"], "42")
        self.assertLessEqual(parsed["exp"] - parsed["iat"], 600)
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as directory:
            pub = Path(directory) / "public.pem"
            sig = Path(directory) / "signature"
            pub.write_bytes(subprocess.check_output(["openssl", "pkey", "-pubout"], input=key.encode()))
            sig.write_bytes(base64.urlsafe_b64decode(signature + "=" * (-len(signature) % 4)))
            result = subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(pub), "-signature", str(sig)],
                                    input=f"{header}.{claims}".encode(), capture_output=True)
            self.assertEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
