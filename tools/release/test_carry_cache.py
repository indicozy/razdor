"""Tests of update_check's carry-over state cache (carry_cache_key, save/restore_carry_state) and of the
--jobs runner (run_jobs). Hermetic: temp folders only, the children are fakes. Run with the other tests:
`python3 -I -m unittest discover -s tools/release -p 'test_*.py'`."""

import json
import os
import shutil
import sys
import threading
import time
import unittest
import unittest.mock
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import update_check as uc  # noqa: E402
from testkit import HermeticTestCase  # noqa: E402

TAG = "v1.5.1"
FRM = uc.parse_version("1.5.1")


class CacheTests(HermeticTestCase):
    def setUp(self):
        super().setUp()
        self.dt = Path(self.root) / "dt"
        self.dt.mkdir()
        (self.dt / "a.ini").write_text("one", encoding="utf-8")
        self.mod = Path(self.root) / "mod"
        self.mod.mkdir()
        (self.mod / "m.txt").write_text("mod", encoding="utf-8")
        self.cache = Path(self.root) / "cache"
        self.base = Path(self.root) / "work" / TAG / "carry"
        self.exp_old = self.make_base()

    def make_base(self):
        (self.base / "app").mkdir(parents=True, exist_ok=True)
        (self.base / "app" / "razdor").write_bytes(b"old program")
        (self.base / "xvfb.log").write_text("display log", encoding="utf-8")
        (self.base / "game").mkdir(exist_ok=True)
        (self.base / "game" / "a.ini").write_text("game data", encoding="utf-8")
        return uc.sha256(self.base / "app" / "razdor")

    def key(self, **over):
        args = dict(tag=TAG, exp_old=self.exp_old, dt_dir=self.dt, mod_src=self.mod)
        args.update(over)
        return uc.carry_cache_key(args["tag"], args["exp_old"], args["dt_dir"], args["mod_src"])

    # keys

    def test_the_key_is_stable_for_the_same_inputs(self):
        self.assertEqual(self.key(), self.key())

    def test_the_key_changes_with_the_install_files(self):
        before = self.key()
        (self.dt / "a.ini").write_text("two!", encoding="utf-8")
        self.assertNotEqual(self.key(), before)

    def test_the_key_changes_with_the_mod_files(self):
        before = self.key()
        (self.mod / "m.txt").write_text("mod 2", encoding="utf-8")
        self.assertNotEqual(self.key(), before)

    def test_the_key_changes_without_and_with_a_mod(self):
        self.assertNotEqual(self.key(), self.key(mod_src=None))

    def test_the_key_changes_with_the_old_program_digest_and_the_tag(self):
        before = self.key()
        self.assertNotEqual(self.key(exp_old="0" * 64), before)
        self.assertNotEqual(self.key(tag="v1.5.0"), before)

    def test_the_key_changes_with_the_scene(self):
        before = self.key()
        with unittest.mock.patch.object(uc, "CARRY_SCENE", "scenarios:Other"):
            self.assertNotEqual(self.key(), before)

    # save and restore

    def save(self, rows, logs):
        before = {"game": {"a.ini": (9, "digest", "plain")}}
        key = self.key()
        uc.save_carry_state(self.cache, TAG, key, self.base, self.exp_old, "old text", before,
                            rows, logs, rows)
        return key, before

    def test_a_saved_state_restores_the_folders_and_its_rows(self):
        log = self.base / "logs" / "new.log"
        log.parent.mkdir(parents=True)
        log.write_text("log", encoding="utf-8")
        old_rows = [(f"{TAG} carry: the old run makes its data", uc.PASS, "made")]
        key, before = self.save(list(old_rows), [("new A", log)])
        tar_name, json_name = uc.carry_cache_names(TAG, key)
        self.assertTrue((self.cache / tar_name).is_file())
        self.assertTrue((self.cache / json_name).is_file())

        # the work folder is gone: the restore brings it back from the tar
        shutil.rmtree(self.base)
        rows, logs = [], []
        got = uc.restore_carry_state(self.cache, TAG, key, self.base, self.exp_old, rows, logs)
        self.assertEqual(got, ("old text", before))
        self.assertEqual((self.base / "game" / "a.ini").read_text(encoding="utf-8"), "game data")
        self.assertFalse((self.base / "xvfb.log").exists(), "the display log is not part of the state")
        self.assertEqual(rows, [(f"{TAG} carry: the old run makes its data", uc.PASS,
                                 f"made (from the state cache {tar_name})")])
        self.assertEqual(logs, [("new A", self.base / "logs" / "new.log")])

    def test_a_row_without_the_old_run_suffix_is_kept_as_it_is(self):
        rows_in = [(f"{TAG} carry: the game data", uc.PASS, "same digests")]
        key, _ = self.save(rows_in, [])
        rows, logs = [], []
        uc.restore_carry_state(self.cache, TAG, key, self.base, self.exp_old, rows, logs)
        self.assertEqual(rows, rows_in)
        self.assertEqual(logs, [])

    def test_a_key_mismatch_gives_no_state(self):
        key, _ = self.save([], [])
        rows, logs = [], []
        other = self.key(exp_old="1" * 64)  # another key: its files do not exist, so nothing is restored
        self.assertIsNone(uc.restore_carry_state(self.cache, TAG, other, self.base, self.exp_old, rows, logs))
        self.assertEqual(rows, [])

    def test_a_broken_tar_is_deleted_with_an_info_row(self):
        key, _ = self.save([], [])
        tar_name, json_name = uc.carry_cache_names(TAG, key)
        (self.cache / tar_name).write_bytes(b"not a tar file at all")
        rows, logs = [], []
        got = uc.restore_carry_state(self.cache, TAG, key, self.base, self.exp_old, rows, logs)
        self.assertIsNone(got)
        self.assertFalse((self.cache / tar_name).exists())
        self.assertFalse((self.cache / json_name).exists())
        self.assertEqual(len(rows), 1)
        label, status, detail = rows[0]
        self.assertEqual((label, status), (f"{TAG} carry: state cache", uc.INFO))
        self.assertIn(f"{tar_name} is broken", detail)
        self.assertIn("deleted, the old program runs", detail)
        self.assertEqual(logs, [])

    def test_a_program_that_does_not_match_its_digest_is_refused(self):
        key, _ = self.save([], [])
        rows, logs = [], []
        got = uc.restore_carry_state(self.cache, TAG, key, self.base, "0" * 64, rows, logs)
        self.assertIsNone(got)
        self.assertEqual(rows[0][1], uc.INFO)

    def test_only_the_newest_snapshot_of_a_tag_is_kept(self):
        first_key, _ = self.save([], [])
        (self.dt / "a.ini").write_text("changed install", encoding="utf-8")
        second_key, _ = self.save([], [])
        self.assertNotEqual(first_key, second_key)
        names = sorted(p.name for p in self.cache.iterdir())
        self.assertEqual(names, sorted(uc.carry_cache_names(TAG, second_key)))


class JobsTests(HermeticTestCase):
    def setUp(self):
        super().setUp()
        self.jobs_root = Path(self.root) / "jobs"

    def test_the_rows_come_back_in_the_order_of_the_versions(self):
        frms = [(1, 5, 1), (1, 5, 0), (1, 4, 1), (1, 3, 0)]
        lock = threading.Lock()
        active = {"now": 0, "max": 0}

        def runner(args, job):
            with lock:
                active["now"] += 1
                active["max"] = max(active["max"], active["now"])
            # the earlier versions finish last
            time.sleep(0.05 * (len(frms) - frms.index(uc.parse_version(args[0]))))
            with lock:
                active["now"] -= 1
            (job / "rows.json").write_text(json.dumps({
                "rows": [[f"{args[0]} row", uc.PASS, "ok"]],
                "logs": [[f"{args[0]} log", str(job / "x.log")]],
            }), encoding="utf-8")
            return 0

        def args_for(frm, job):
            return [uc.vtag(frm)]

        rows, logs = uc.run_jobs(frms, args_for, 2, self.jobs_root, runner=runner)
        self.assertEqual([r[0] for r in rows], [f"{uc.vtag(f)} row" for f in frms])
        self.assertEqual([lg[0] for lg in logs], [f"{uc.vtag(f)} log" for f in frms])
        self.assertLessEqual(active["max"], 2)
        self.assertEqual(active["max"], 2)

    def test_a_child_without_a_rows_file_gives_an_error_row_with_its_stderr(self):
        frm = (1, 5, 1)

        def runner(args, job):
            (job / "child.stderr").write_text("warming up\nthe picture cache failed\n", encoding="utf-8")
            return 3

        rows, logs = uc.run_jobs([frm], lambda f, j: [uc.vtag(f)], 1, self.jobs_root, runner=runner)
        self.assertEqual(logs, [])
        self.assertEqual(len(rows), 1)
        label, status, detail = rows[0]
        self.assertEqual((label, status), (f"{uc.vtag(frm)} job", uc.ERROR))
        self.assertIn("exit 3", detail)
        self.assertIn("the picture cache failed", detail)

    def test_a_child_that_cannot_start_gives_an_error_row(self):
        frm = (1, 5, 1)

        def runner(args, job):
            raise OSError("no such interpreter")

        rows, _ = uc.run_jobs([frm], lambda f, j: [uc.vtag(f)], 1, self.jobs_root, runner=runner)
        self.assertEqual(rows[0][1], uc.ERROR)
        self.assertIn("could not start", rows[0][2])


class TelemetryOffTests(unittest.TestCase):
    """Release checks run the game with telemetry off, whatever the owner's shell says."""

    def test_game_and_carry_envs_turn_telemetry_off(self):
        with unittest.mock.patch.dict(os.environ, {"RAZDOR_TELEMETRY": "on"}):
            env = uc.game_env(":99", Path("/x/xdg"), Path("/x/saves"), Path("/x/log"), None)
            self.assertEqual(env["RAZDOR_TELEMETRY"], "off")
            env = uc.carry_env(":99", Path("/x/base"), Path("/x/log"))
            self.assertEqual(env["RAZDOR_TELEMETRY"], "off")


if __name__ == "__main__":
    unittest.main()
