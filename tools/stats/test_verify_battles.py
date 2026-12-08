"""Unit tests for the battle verifier's script (no server, no verifier binary).

Run: python3 -I -m unittest discover -s tools/stats -p 'test_*.py'
(`-I` leaves the script folder off sys.path, so the test adds it itself.)
"""

import contextlib
import io
import json
import os
import sys
import tempfile
import unicodedata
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
    def test_each_json_line_is_mapped_by_its_file_name(self):
        out = (
            "warning: something\n"
            '{"file": "/scratch/b1.bin", "verdict": "ok", "reason": ""}\n'
            '{"file": "/scratch/b2.bin", "verdict": "unverified", "reason": "a mod"}\n'
        )
        self.assertEqual(
            vb.parse_verdicts(out),
            {
                "b1.bin": {"file": "/scratch/b1.bin", "verdict": "ok", "reason": ""},
                "b2.bin": {"file": "/scratch/b2.bin", "verdict": "unverified", "reason": "a mod"},
            },
        )

    def test_no_json_means_no_verdicts(self):
        self.assertEqual(vb.parse_verdicts("panic: boom\n"), {})
        self.assertEqual(vb.parse_verdicts(""), {})

    def test_broken_json_and_lines_without_a_file_are_skipped(self):
        self.assertEqual(vb.parse_verdicts('{"verdict": \n{"verdict": "ok"}\n'), {})

    def test_the_tally_key_turns_digits_into_hashes_and_cuts_at_80(self):
        self.assertEqual(vb.tally_key("round 12 of 30"), "round ## of ##")
        self.assertEqual(vb.tally_key("x" * 100), "x" * 80)
        self.assertEqual(vb.tally_key(""), "no reason given")


class RunBatch(unittest.TestCase):
    def test_installs_are_passed_as_a_flag_before_the_files(self):
        done = mock.Mock(returncode=0, stdout="", stderr="")
        with mock.patch.object(vb.subprocess, "run", return_value=done) as run:
            vb.run_batch("razdor-verify", ["/s/a.bin", "/s/b.bin"], installs="/installs")
        run.assert_called_once()
        self.assertEqual(run.call_args[0][0], ["razdor-verify", "--installs", "/installs", "/s/a.bin", "/s/b.bin"])

    def test_no_installs_means_no_flag(self):
        done = mock.Mock(returncode=0, stdout="", stderr="")
        with mock.patch.object(vb.subprocess, "run", return_value=done) as run:
            vb.run_batch("razdor-verify", ["/s/a.bin"])
        self.assertEqual(run.call_args[0][0], ["razdor-verify", "/s/a.bin"])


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

    def test_the_unverified_listing_uses_the_verdict_query(self):
        call, seen = self.fake({None: page_reply(["u1"], None)})
        rows = vb.list_rows("https://example.invalid/api", "t", "verdict=unverified", call=call)
        self.assertEqual([r["id"] for r in rows], ["u1"])
        self.assertTrue(seen[0].startswith("/v1/battles?verdict=unverified&limit="))


def fake_batches(verdict_for, log=None):
    """A `run_batch` replacement: one JSON line per file, `verdict_for(battle_id)` (None = left out)."""

    def run(binary, paths, installs=None):
        if log is not None:
            log.append(list(paths))
        out = {}
        for p in paths:
            assert os.path.exists(p), "the batch's files must exist while the verifier runs"
            battle_id = os.path.basename(p)[: -len(".bin")]
            verdict = verdict_for(battle_id)
            if verdict is not None:
                out[os.path.basename(p)] = dict(verdict, file=p)
        return out, ""

    return run


class Main(unittest.TestCase):
    """`main` with the server and the verifier replaced."""

    def run_main(self, argv, listing, verdict_for, batches=None, env=None):
        posts = []
        gets = []

        def fake_request(server, token, method, path, body=None):
            if method == "POST":
                posts.append(body)
                return b""
            if path.startswith("/v1/battles/"):
                gets.append(path)
                return b"framed"
            raise AssertionError(f"unexpected {method} {path}")

        base = {"RAZDOR_ADMIN_TOKEN": "t"}
        base.update(env or {})
        out = io.StringIO()
        with tempfile.TemporaryDirectory() as scratch, mock.patch.dict(
            os.environ, dict(base, RAZDOR_VERIFY_SCRATCH=scratch)
        ), mock.patch.object(vb, "list_rows", return_value=listing), mock.patch.object(
            vb, "request", side_effect=fake_request
        ), mock.patch.object(
            vb, "run_batch", side_effect=batches or fake_batches(verdict_for)
        ), contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            code = vb.main(argv)
            leftover = os.listdir(scratch)
        self.assertEqual(leftover, [], "batch files are removed after each batch")
        return code, posts, out.getvalue()

    def test_a_suspicious_battle_is_not_posted_by_default(self):
        code, posts, _ = self.run_main(
            [], [{"id": "b1"}], lambda _: {"verdict": "suspicious", "reason": "act 2 is illegal"}
        )
        self.assertEqual(code, 0)
        self.assertEqual(posts, [])

    def test_a_suspicious_battle_is_posted_with_the_flag(self):
        code, posts, _ = self.run_main(
            ["--post-suspicious"], [{"id": "b1"}], lambda _: {"verdict": "suspicious", "reason": "act 2 is illegal"}
        )
        self.assertEqual(code, 0)
        self.assertEqual(posts, [{"schema": 1, "battle_id": "b1", "kind": "suspicious", "reason": "act 2 is illegal"}])

    def test_an_ok_battle_is_posted(self):
        code, posts, _ = self.run_main([], [{"id": "b1"}], lambda _: {"verdict": "ok", "reason": ""})
        self.assertEqual(code, 0)
        self.assertEqual(posts, [{"schema": 1, "battle_id": "b1", "kind": "ok"}])

    def test_batches_hold_at_most_100_files_and_all_are_verified(self):
        ids = [{"id": f"b{i}"} for i in range(250)]
        log = []
        code, posts, out = self.run_main([], ids, lambda _: {"verdict": "ok", "reason": ""}, batches=fake_batches(lambda _: {"verdict": "ok", "reason": ""}, log))
        self.assertEqual(code, 0)
        self.assertEqual([len(b) for b in log], [100, 100, 50])
        self.assertEqual(len(posts), 250)
        self.assertIn("verdicts: ok 250, suspicious 0, unverified 0, held 0, failed 0", out)

    def test_installs_from_the_environment_reach_the_verifier(self):
        seen = []

        def run(binary, paths, installs=None):
            seen.append(installs)
            return {}, ""

        self.run_main([], [{"id": "b1"}], lambda _: None, batches=run, env={"RAZDOR_VERIFY_INSTALLS": "/games"})
        self.assertEqual(seen, ["/games"])

    def test_a_battle_missing_from_the_output_counts_as_failed(self):
        code, posts, out = self.run_main(
            [], [{"id": "b1"}, {"id": "b2"}], lambda b: None if b == "b2" else {"verdict": "ok", "reason": ""}
        )
        self.assertEqual(code, 0)
        self.assertEqual(posts, [{"schema": 1, "battle_id": "b1", "kind": "ok"}])
        self.assertIn("verdicts: ok 1, suspicious 0, unverified 0, held 0, failed 1", out)

    def test_results_are_mapped_by_file_name_whatever_the_order(self):
        def run(binary, paths, installs=None):
            lines = {}
            for p in reversed(paths):
                name = os.path.basename(p)
                lines[name] = {"file": p, "verdict": "ok" if name == "b1.bin" else "unverified", "reason": "mod"}
            return lines, ""

        _, posts, _ = self.run_main([], [{"id": "b1"}, {"id": "b2"}], lambda _: None, batches=run)
        self.assertEqual(posts, [{"schema": 1, "battle_id": "b1", "kind": "ok"}, {"schema": 1, "battle_id": "b2", "kind": "unverified", "reason": "mod"}])

    def test_the_reasons_tally_is_printed_before_the_verdicts_line(self):
        verdicts = {"b1": "a mod in round 3", "b2": "a mod in round 4", "b3": "Максимум on the enemy side"}
        _, _, out = self.run_main(
            [],
            [{"id": "b1"}, {"id": "b2"}, {"id": "b3"}],
            lambda b: {"verdict": "unverified", "reason": verdicts[b]},
        )
        lines = out.splitlines()
        self.assertEqual(lines[0], "unverified reasons:")
        self.assertEqual(lines[1], "  2 a mod in round #")
        self.assertEqual(lines[2], "  1 Максимум on the enemy side")
        self.assertTrue(lines[-1].startswith("verdicts: "))

    def test_no_tally_without_unverified_verdicts(self):
        _, _, out = self.run_main([], [{"id": "b1"}], lambda _: {"verdict": "ok", "reason": ""})
        self.assertNotIn("unverified reasons:", out)

    def test_the_recheck_lists_the_unverified_battles(self):
        queries = []

        def fake_list(server, token, query, limit=None, call=None):
            queries.append(query)
            return []

        with mock.patch.dict(os.environ, {"RAZDOR_ADMIN_TOKEN": "t"}), mock.patch.object(
            vb, "list_rows", side_effect=fake_list
        ), contextlib.redirect_stdout(io.StringIO()):
            vb.main(["--recheck-unverified"])
        self.assertEqual(queries, ["verdict=unverified"])

    def test_the_recheck_posts_ok_and_a_changed_reason(self):
        listing = [{"id": "b1", "reason": "old reason 5"}, {"id": "b2", "reason": "a mod"}]
        verdict = {"b1": {"verdict": "ok", "reason": ""}, "b2": {"verdict": "unverified", "reason": "a new mod"}}
        code, posts, out = self.run_main(
            ["--recheck-unverified"], listing, lambda b: verdict[b]
        )
        self.assertEqual(code, 0)
        self.assertEqual(
            posts,
            [{"schema": 1, "battle_id": "b1", "kind": "ok"}, {"schema": 1, "battle_id": "b2", "kind": "unverified", "reason": "a new mod"}],
        )
        self.assertIn("unchanged 0", out)

    def test_the_recheck_skips_an_unverified_with_the_same_idea(self):
        listing = [{"id": "b1", "reason": "round 4 is a mod"}]
        code, posts, out = self.run_main(
            ["--recheck-unverified"], listing, lambda _: {"verdict": "unverified", "reason": "round 9 is a mod"}
        )
        self.assertEqual(posts, [])
        self.assertIn("unchanged 1", out)

    def test_the_recheck_posts_an_unverified_when_the_row_has_no_reason(self):
        code, posts, _ = self.run_main(
            ["--recheck-unverified"], [{"id": "b1"}], lambda _: {"verdict": "unverified", "reason": "a mod"}
        )
        self.assertEqual(posts, [{"schema": 1, "battle_id": "b1", "kind": "unverified", "reason": "a mod"}])

    def test_a_long_reason_is_cut_to_the_server_limit_with_an_ellipsis(self):
        body = vb.verdict_body("b4", {"verdict": "unverified", "reason": "x" * 260})
        self.assertEqual(len(body["reason"]), 256)
        self.assertTrue(body["reason"].endswith("…"))

    def test_control_characters_in_a_reason_become_spaces(self):
        body = vb.verdict_body("b4", {"verdict": "suspicious", "reason": "round 2\nact\t3"})
        self.assertEqual(body["reason"], "round 2 act 3")
        self.assertFalse(any(unicodedata.category(c) == "Cc" for c in body["reason"]))

    def test_a_256_character_reason_is_unchanged(self):
        reason = "y" * 256
        self.assertEqual(vb.post_reason(reason), reason)

    def test_an_empty_reason_becomes_no_reason(self):
        self.assertEqual(vb.post_reason(""), "no reason given")
        self.assertEqual(vb.post_reason(" \n\t "), "no reason given")

    def test_an_ok_body_has_no_reason(self):
        self.assertNotIn("reason", vb.verdict_body("b5", {"verdict": "ok", "reason": "a long one " * 40}))

    def test_the_recheck_holds_back_a_suspicious_verdict(self):
        code, posts, _ = self.run_main(
            ["--recheck-unverified"], [{"id": "b1", "reason": "x"}], lambda _: {"verdict": "suspicious", "reason": "act 2"}
        )
        self.assertEqual(posts, [])


if __name__ == "__main__":
    unittest.main()
