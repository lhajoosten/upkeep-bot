import json
from pathlib import Path
import tempfile
import unittest

from source_handoff import digest, verify


class SourceHandoff(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.run_record = root / "observation"
        self.approval = root / "approval"
        self.output = root / "download"
        self.output.mkdir()
        self.ledger = root / "ledger"
        self.ledger.mkdir()
        self.identity = dict(repository_id="repo", ref="refs/heads/main", base="a"*40,
                             producer="b"*40, workflow="prepare", run="17", attempt="2",
                             trust="protected", tool_sha256="c"*64, resolver_image="sha256:"+"d"*64)
        self.run_record.write_text(json.dumps(self.identity))
        (self.output / "plan.json").write_text("{}")
        (self.output / "update.patch").write_bytes(b"diff")
        self.report = dict(base_revision="a"*40, resolver_image=self.identity["resolver_image"],
                           patch_sha256=digest(b"diff"))
        self.approve()

    def approve(self):
        (self.output / "report.json").write_text(json.dumps(self.report))
        hashes = {p.name: digest(p.read_bytes()) for p in self.output.iterdir()}
        self.approval.write_text(json.dumps(dict(identity=self.identity, sha256=hashes)))

    def check(self):
        return verify(self.approval, self.run_record, self.output, self.ledger)

    def test_runs_are_claimed_once_across_attempts(self):
        self.assertFalse(self.check()["writes"])
        self.assertRaises(FileExistsError, self.check)
        self.identity["attempt"] = "3"
        self.run_record.write_text(json.dumps(self.identity))
        self.approve()
        self.assertRaises(FileExistsError, self.check)

    def test_wrong_target_attempt_and_substitution_leave_no_claim(self):
        for field in self.identity:
            self.run_record.write_text(json.dumps({**self.identity, field: "other"}))
            self.assertRaises(ValueError, self.check)
        self.run_record.write_text(json.dumps(self.identity))
        for path in self.output.iterdir():
            data = path.read_bytes()
            path.write_bytes(b"changed")
            self.assertRaises(ValueError, self.check)
            path.write_bytes(data)
        self.assertEqual(list(self.ledger.iterdir()), [])

    def test_approval_cannot_repair_contradictory_or_untrusted_inputs(self):
        for field in self.report:
            old = self.report[field]
            self.report[field] = "wrong"
            self.approve()
            self.assertRaises(ValueError, self.check)
            self.report[field] = old
        for field, value in (("trust", "local"), ("base", "a"), ("attempt", "0"), ("run", "")):
            old = self.identity[field]
            self.identity[field] = value
            self.run_record.write_text(json.dumps(self.identity))
            self.approve()
            self.assertRaises(ValueError, self.check)
            self.identity[field] = old
        self.assertEqual(list(self.ledger.iterdir()), [])

    def test_deny_alias_and_duplicate_record_keys(self):
        self.run_record.write_text('{"run":"17","run":"18"}')
        self.assertRaises(ValueError, self.check)
        self.run_record.write_text(json.dumps(self.identity))
        (self.output / "alias").hardlink_to(self.output / "plan.json")
        self.assertRaises(ValueError, self.check)
