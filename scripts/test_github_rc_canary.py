import datetime as dt
import unittest
from unittest.mock import patch

import github_rc_canary as rc


class Canary(unittest.TestCase):
    def grant(self):
        return dict(token="fixture", permissions=dict(rc.WRITE),
                    expires_at=(dt.datetime.now(dt.timezone.utc) + dt.timedelta(minutes=55)).isoformat())

    def listing(self):
        return dict(total_count=1, repositories=[dict(
            id=rc.REPO, private=True, default_branch="main",
            full_name="example/test", owner={"id": rc.OWNER})])

    @patch.object(rc, "NAME_HASH", rc.sha(b"example/test"))
    def test_scope_and_expiry(self):
        grant = self.grant()
        self.assertEqual(rc.validate(grant, self.listing())["id"], rc.REPO)
        for permissions in ({"contents": "write"}, {**rc.WRITE, "workflows": "read"},
                            {**rc.WRITE, "metadata": "write"}):
            with self.assertRaises(ValueError):
                rc.validate(dict(grant, permissions=permissions), self.listing())
        for expiration in ("2021-01-01T00:00:00Z", "2099-01-01T00:00:00Z", "invalid"):
            with self.assertRaises(ValueError):
                rc.validate(dict(grant, expires_at=expiration), self.listing())

    def test_wrong_target(self):
        with patch.object(rc, "NAME_HASH", rc.sha(b"example/test")):
            for edit in ({"id": 1}, {"private": False}, {"full_name": "other/test"},
                         {"owner": {"id": 1}}, {"default_branch": "other"}):
                listing = self.listing()
                listing["repositories"][0].update(edit)
                with self.assertRaises(ValueError):
                    rc.validate(self.grant(), listing)
            with self.assertRaises(ValueError):
                rc.validate(self.grant(), dict(self.listing(), total_count=2))

    def test_revoke_even_if_listing_fails(self):
        with patch.object(rc, "issue", return_value=self.grant()), \
                patch.object(rc.gh, "api", side_effect=RuntimeError), \
                patch.object(rc.gh, "revoke") as revoke:
            with self.assertRaises(RuntimeError):
                rc.run()
            revoke.assert_called_once_with("fixture")

    def test_token_request_is_bound_to_the_canary(self):
        with patch.object(rc.gh, "jwt", return_value="signed"), \
                patch.dict(rc.os.environ, {"UPKEEP_PRIVATE_KEY": "fixture"}), \
                patch.object(rc.gh, "api", side_effect=[
                    {"app_id": rc.APP, "account": {"id": rc.OWNER}, "id": 123,
                     "suspended_at": None}, self.grant()]) as api:
            rc.issue()
            self.assertNotIn("UPKEEP_PRIVATE_KEY", rc.os.environ)
            api.assert_called_with("/app/installations/123/access_tokens", "signed", "POST",
                                   {"repository_ids": [rc.REPO], "permissions": rc.WRITE})

    def test_exact_image_and_evidence(self):
        labels = {"org.opencontainers.image.revision": rc.LANDING,
                  "org.opencontainers.image.version": "1.0.0-rc.2"}
        image = {"Config": {"Labels": labels}, "RepoDigests": [rc.IMAGE],
                 "Os": "linux", "Architecture": "amd64"}
        with patch.object(rc, "execute", return_value=rc.json.dumps([image])):
            rc.check_image()
        for update in ({"RepoDigests": []}, {"Architecture": "arm64"}):
            with patch.object(rc, "execute", return_value=rc.json.dumps([{**image, **update}])):
                with self.assertRaises(ValueError):
                    rc.check_image()

    def test_app_key_and_token_never_go_to_preview_or_mount(self):
        with patch.object(rc, "execute", return_value=b"{}") as child, \
                rc.tempfile.TemporaryDirectory() as root:
            rc.invoke(rc.Path(root), "npm")
            args = child.call_args.args[0]
            self.assertIn("none", args)
            self.assertNotIn("UPKEEP_GITHUB_TOKEN", child.call_args.kwargs["env"])
            rc.invoke(rc.Path(root), "npm", "fixture-secret")
            args = child.call_args.args[0]
            self.assertNotIn("fixture-secret", " ".join(args))
            self.assertNotIn("UPKEEP_PRIVATE_KEY", child.call_args.kwargs["env"])
            self.assertIn(rc.IMAGE, args)
            self.assertTrue(all(x.endswith(",readonly") for x in args if x.startswith("type=bind")))

    def test_changed_author_body_branch_or_base_is_rejected(self):
        head = "f" * 40
        proposal = dict(title="t", body="b", head="upkeep/branch")
        review = dict(id=7, head=head, source=proposal["head"])
        pr = dict(state="open", draft=True, title="t", body="b", user=dict(id=rc.BOT, type="Bot"),
                  head=dict(sha=head, ref=proposal["head"], repo=dict(id=rc.REPO)),
                  base=dict(sha=rc.BASES["npm"], ref=rc.branch("npm"), repo=dict(id=rc.REPO)))
        receipt = dict(pull_request=7, review=review)

        def api(path):
            if path == "/pulls/7":
                return current
            return {"object": {"sha": rc.BASES["npm"] if path.endswith(rc.branch("npm")) else head}}

        current = pr
        rc.readback(api, proposal, receipt, "npm")
        for edit in (dict(draft=False), dict(user=dict(id=1)), dict(body="changed"),
                     dict(base=dict(pr["base"], sha="a" * 40)), dict(head=dict(pr["head"], ref="manual"))):
            current = dict(pr, **edit)
            with self.assertRaises(ValueError):
                rc.readback(api, proposal, receipt, "npm")

    def test_all_previews_before_creation_and_exact_replay(self):
        calls = []
        repo = {"full_name": "example/test"}

        def invoke(root, group, token=None):
            calls.append((group, bool(token)))
            if not token:
                return dict(expected_base=rc.BASES[group], patch_sha256=rc.EVIDENCE[group][1],
                            pull_request=dict(draft=True, base=rc.branch(group), head=group))
            return dict(observation=dict(review={"source": group},
                                         outcome="created" if calls.count((group, True)) == 1 else "existing"))

        with patch.object(rc.gh, "api", side_effect=[{"object": {"sha": h}} for h in [rc.BASE, *rc.BASES.values()]]), \
                patch.object(rc.gh, "checkout"), patch.object(rc, "execute", side_effect=[h.encode() for h in rc.BASES.values()]), \
                patch.object(rc, "readback") as check, patch.object(rc, "invoke", side_effect=invoke), \
                rc.tempfile.TemporaryDirectory() as root, patch("builtins.print"):
            rc.exercise(rc.Path(root), repo, "fixture")
            self.assertEqual(check.call_count, 6)
            self.assertEqual(calls, [("npm", False), ("uv", False), ("cargo", False), ("npm", True),
                                     ("npm", True), ("uv", True), ("uv", True), ("cargo", True), ("cargo", True)])
