"""Unit tests for the battle verifier's script (no server, no verifier binary).

Run: python3 -I -m unittest discover -s tools/stats -p 'test_*.py'
(`-I` leaves the script folder off sys.path, so the test adds it itself.)
"""

import json
import os
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import verify_battles as vb  # noqa: E402


def page_reply(ids, next_cursor):
    return json.dumps({"rows": [{"id": i} for i in ids], "next": next_cursor}).encode("utf-8")


class Verdicts(unittest.TestCase):
    def test_ok_is_posted_as_ok(self):
        body = vb.verdict_body("b1", {"verdict": "ok", "reason": ""})
        self.assertEqual(body, {"schema": 1, "battle_id": "b1", "kind": "ok"})

    def test_suspicious_keeps_its_reason(self):
        body = vb.verdict_body("b2", {"verdict": "suspicious", "reason": "act 3 is illegal"})
        self.assertEqual(body["kind"], "suspicious")
        self.assertEqual(body["reason"], "act 3 is illegal")

    def test_suspicious_without_a_reason_gets_one(self):
        self.assertTrue(vb.verdict_body("b2", {"verdict": "suspicious"})["reason"])

    def test_unverified_is_posted_as_its_own_kind_without_a_prefix(self):
        body = vb.verdict_body("b3", {"verdict": "unverified", "reason": "a mod's battle"})
        self.assertEqual(body, {"schema": 1, "battle_id": "b3", "kind": "unverified", "reason": "a mod's battle"})

    def test_unverified_without_a_reason_gets_one(self):
        self.assertEqual(vb.verdict_body("b3", {"verdict": "unverified"})["reason"], "no reason given")

    def test_unknown_kind_is_not_posted(self):
        self.assertIsNone(vb.verdict_body("b4", {"verdict": "maybe"}))

    def test_a_suspicious_verdict_is_held_back_by_default(self):
        self.assertTrue(vb.held_back({"verdict": "suspicious", "reason": "x"}, post_suspicious=False))
        self.assertFalse(vb.held_back({"verdict": "suspicious", "reason": "x"}, post_suspicious=True))

    def test_ok_and_unverified_are_not_held_back(self):
        self.assertFalse(vb.held_back({"verdict": "ok", "reason": ""}, post_suspicious=False))
        self.assertFalse(vb.held_back({"verdict": "unverified", "reason": "mod"}, post_suspicious=False))


class Parsing(unittest.TestCase):
    def test_the_last_json_line_is_the_verdict(self):
        out = 'warning: something\n{"verdict": "ok", "reason": ""}\n'
        self.assertEqual(vb.parse_verdict(out), {"verdict": "ok", "reason": ""})

    def test_no_json_means_no_verdict(self):
        self.assertIsNone(vb.parse_verdict("panic: boom\n"))
        self.assertIsNone(vb.parse_verdict(""))

    def test_broken_json_is_skipped(self):
        self.assertIsNone(vb.parse_verdict('{"verdict": '))


class Paging(unittest.TestCase):
    def fake(self, pages):
        """A request function serving `pages` keyed by the `after` cursor (None for the first page)."""
        seen = []

        def call(server, token, method, path):
            seen.append(path)
            after = None
            if "&after=" in path:
                after = path.split("&after=", 1)[1]
            return pages[after]

        return call, seen

    def test_all_pages_are_followed_until_next_is_null(self):
        call, seen = self.fake({None: page_reply(["a", "b"], "c1"), "c1": page_reply(["c"], None)})
        ids = vb.pending("https://example.invalid/api", "t", call=call)
        self.assertEqual(ids, ["a", "b", "c"])
        self.assertEqual(len(seen), 2)
        self.assertTrue(seen[0].startswith("/v1/battles?pending=1&limit="))
        self.assertTrue(seen[1].endswith("&after=c1"))

    def test_the_limit_caps_the_ids_across_pages(self):
        call, _ = self.fake({None: page_reply(["a", "b"], "c1"), "c1": page_reply(["c", "d"], None)})
        self.assertEqual(vb.pending("https://example.invalid/api", "t", limit=3, call=call), ["a", "b", "c"])

    def test_the_limit_stops_paging_once_reached(self):
        call, seen = self.fake({None: page_reply(["a", "b"], "c1")})
        self.assertEqual(vb.pending("https://example.invalid/api", "t", limit=2, call=call), ["a", "b"])
        self.assertEqual(len(seen), 1)

    def test_an_empty_listing_is_no_battles(self):
        call, _ = self.fake({None: page_reply([], None)})
        self.assertEqual(vb.pending("https://example.invalid/api", "t", call=call), [])


class Main(unittest.TestCase):
    """`main` with the server and the verifier replaced: one pending battle, a suspicious verdict."""

    def run_main(self, argv, verdict):
        posts = []

        def fake_request(server, token, method, path, body=None):
            if method == "POST":
                posts.append(body)
                return b""
            if path.startswith("/v1/battles/"):
                return b"framed"
            raise AssertionError(f"unexpected {method} {path}")

        with tempfile.TemporaryDirectory() as scratch, mock.patch.dict(
            os.environ, {"RAZDOR_ADMIN_TOKEN": "t", "RAZDOR_VERIFY_SCRATCH": scratch}
        ), mock.patch.object(vb, "pending", return_value=["b1"]), mock.patch.object(
            vb, "request", side_effect=fake_request
        ), mock.patch.object(vb, "run_verifier", return_value=verdict):
            code = vb.main(argv)
        return code, posts

    def test_a_suspicious_battle_is_not_posted_by_default(self):
        code, posts = self.run_main([], {"verdict": "suspicious", "reason": "act 2 is illegal"})
        self.assertEqual(code, 0)
        self.assertEqual(posts, [])

    def test_a_suspicious_battle_is_posted_with_the_flag(self):
        code, posts = self.run_main(["--post-suspicious"], {"verdict": "suspicious", "reason": "act 2 is illegal"})
        self.assertEqual(code, 0)
        self.assertEqual(posts, [{"schema": 1, "battle_id": "b1", "kind": "suspicious", "reason": "act 2 is illegal"}])

    def test_an_ok_battle_is_posted(self):
        code, posts = self.run_main([], {"verdict": "ok", "reason": ""})
        self.assertEqual(code, 0)
        self.assertEqual(posts, [{"schema": 1, "battle_id": "b1", "kind": "ok"}])


if __name__ == "__main__":
    unittest.main()
