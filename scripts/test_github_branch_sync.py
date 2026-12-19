"""Exercise the scheduler boundaries for automatic receipt-bound synchronization."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import github_branch_sync as sync
import github_pin_publisher as publisher
import github_receipts as receipts
from github_scheduler import SchedulerError

REPO = {"id": 42, "full_name": "owner/consumer", "default_branch": "main"}
HEAD = "a" * 40
BASE = "b" * 40
SCOPE = "c" * 64
SOURCE = "upkeep/" + "d" * 32


def state(pending=False):
    entry = {"prior": {"id": 12, "source": SOURCE, "head": HEAD}, "pending": None}
    if pending:
        entry["sync"] = {"base": BASE, "head": "e" * 40}
    return {"version": 1, "entries": {SCOPE: entry}}


class BranchSyncTests(unittest.TestCase):
    def setUp(self):
        self.runner = publisher.Runner(8, 9, 7, "secret", "upkeep")

    def test_ready_reviews_and_closed_pending_intent_are_selected(self):
        proposals = [{"number": 13, "user": {"id": 9}, "draft": False},
                     {"number": 14, "user": {"id": 10}, "draft": True}]
        with (patch.object(sync.Runner, "token", return_value="read") as token,
              patch.object(sync, "read_receipts", return_value=state(True)),
              patch.object(sync, "open_proposals", return_value=proposals),
              patch.object(sync, "revoke") as revoke):
            self.assertEqual(sync.proposals(self.runner, REPO), [12, 13])
        token.assert_called_once_with(42, {"contents": "read", "pull_requests": "read"})
        revoke.assert_called_once_with("read")

    def test_sync_mints_scoped_write_token_and_never_uses_publication_flags(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "target.json"
            def invoke(args, env):
                self.assertEqual(args, ["upkeep", "github-sync", "--target", str(target), "--pull-request", "12"])
                self.assertEqual(env["UPKEEP_GITHUB_TOKEN"], "write")
                self.assertEqual(env["UPKEEP_GITHUB_REPOSITORY_ID"], "42")
                return 0, {"outcome": "synchronized"}
            with (patch.object(sync.Runner, "token", return_value="write") as token,
                  patch.object(sync, "command_json", side_effect=invoke),
                  patch.object(sync, "revoke") as revoke):
                self.assertEqual(sync.synchronize(self.runner, REPO, [12], target), ["synchronized"])
            token.assert_called_once_with(42, {"contents": "write", "pull_requests": "read", "workflows": "write"})
            revoke.assert_called_once_with("write")

    def test_pending_sync_blocks_new_publication_and_recovery_accepts_recorded_new_base(self):
        with self.assertRaises(receipts.SyncPending):
            receipts.count_pending(state(True))
        completed = state()
        completed["entries"][SCOPE]["prior"]["synchronized_base"] = BASE
        proposal = {"number": 12, "draft": True, "user": {"id": 9}, "head": {"sha": HEAD, "ref": SOURCE}}
        commit = {"sha": HEAD, "parents": [{"sha": "f" * 40}, {"sha": BASE}]}
        with (patch.object(publisher, "api", return_value=commit),
              patch.object(publisher, "read_receipts", return_value=completed)):
            self.assertEqual(publisher.recovery_base(REPO, "read", proposal, 9), BASE)
        with (patch.object(publisher, "api", return_value=commit),
              patch.object(publisher, "read_receipts", return_value=state())):
            with self.assertRaises(SchedulerError):
                publisher.recovery_base(REPO, "read", proposal, 9)
        with (patch.object(publisher, "read_receipts", return_value=state(True)),
              patch.object(publisher, "recovery_base") as recovery):
            self.assertIsNone(self.runner.recovery_revision(REPO, "read", [proposal]))
            recovery.assert_not_called()
