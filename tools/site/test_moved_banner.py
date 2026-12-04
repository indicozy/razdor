"""Tests of the moved notice (tools/site/moved_banner.py). Hermetic: temp folders only."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import moved_banner as mb

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "moved_banner.py")
PAGE = "<!doctype html><html><head><title>t</title></head><body class=\"x\"><main>hi</main></body></html>"


class MovedBannerTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self):
        self._tmp.cleanup()

    def write(self, rel, text):
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def test_inserts_the_bar_once_right_after_body(self):
        out = mb.add_notice(PAGE, "index.html")
        self.assertEqual(out.count(mb.MARK), 1)
        self.assertIn('<body class="x"><div id="razdor-moved"', out)
        self.assertIn("Сайт Razdor переехал на", out)
        self.assertIn('href="https://razdor.indicozy.dev/"', out)
        self.assertNotIn("The Razdor site", out)

    def test_idempotent(self):
        once = mb.add_notice(PAGE, "index.html")
        self.assertEqual(mb.add_notice(once, "index.html"), once)
        self.assertEqual(mb.run(self.root), 0)  # nothing to do on a folder that is already marked

    def test_english_pages_get_english_text_and_en_address(self):
        for name in ("en.html", "install-en.html"):
            out = mb.add_notice(PAGE, name)
            self.assertIn("The Razdor site has moved to", out, name)
            self.assertIn('href="https://razdor.indicozy.dev/en/"', out, name)
            self.assertIn('rel="canonical" href="https://razdor.indicozy.dev/en/"', out, name)
            self.assertNotIn("Сайт Razdor", out, name)

    def test_russian_pages_keep_russian_text(self):
        for name in ("index.html", "install.html"):
            out = mb.add_notice(PAGE, name)
            self.assertIn("Сайт Razdor переехал на", out, name)
            self.assertNotIn("/en/", out, name)

    def test_canonical_added_once(self):
        out = mb.add_notice(PAGE, "install.html")
        self.assertEqual(out.count('rel="canonical"'), 1)
        self.assertIn('<link rel="canonical" href="https://razdor.indicozy.dev/"></head>', out)
        again = mb.add_notice(out, "install.html")
        self.assertEqual(again.count('rel="canonical"'), 1)

    def test_existing_canonical_is_kept(self):
        page = PAGE.replace("<title>t</title>", '<title>t</title><link rel="canonical" href="https://example.invalid/">')
        out = mb.add_notice(page, "index.html")
        self.assertEqual(out.count('rel="canonical"'), 1)
        self.assertIn("https://example.invalid/", out)

    def test_page_without_body_is_left_alone(self):
        self.assertEqual(mb.add_notice("<html>x</html>", "index.html"), "<html>x</html>")

    def test_run_skips_subfolders_and_other_files(self):
        self.write("index.html", PAGE)
        self.write("en.html", PAGE)
        self.write("style.css", "body{}")
        wiki = self.write("wiki/index.html", PAGE)
        wiki_before = wiki.read_text(encoding="utf-8")
        self.assertEqual(mb.run(self.root), 2)
        self.assertEqual(wiki.read_text(encoding="utf-8"), wiki_before)
        self.assertEqual((self.root / "style.css").read_text(encoding="utf-8"), "body{}")
        self.assertIn(mb.MARK, (self.root / "index.html").read_text(encoding="utf-8"))

    def test_cli_needs_an_index_html(self):
        empty = self.root / "empty"
        empty.mkdir()
        self.write("empty/other.html", PAGE)
        r = subprocess.run([sys.executable, "-I", SCRIPT, str(empty)], capture_output=True)
        self.assertNotEqual(r.returncode, 0)

    def test_cli_marks_a_site_twice_with_the_same_result(self):
        self.write("site/index.html", PAGE)
        site = str(self.root / "site")
        for _ in range(2):
            r = subprocess.run([sys.executable, "-I", SCRIPT, site], capture_output=True)
            self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual((self.root / "site" / "index.html").read_text(encoding="utf-8").count(mb.MARK), 1)


if __name__ == "__main__":
    unittest.main()
