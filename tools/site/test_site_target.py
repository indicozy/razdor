"""Tests of the site-kind check (tools/site/site_target.py). Hermetic: temporary folders only."""

import tempfile
import unittest
from pathlib import Path

import site_target


class PagesTest(unittest.TestCase):
    def test_the_old_html_site_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            (d / "index.html").write_text('<html><head><meta name="generator" content="hand"></head></html>', encoding="utf-8")
            (d / "style.css").write_text("a{}", encoding="utf-8")
            self.assertEqual(site_target.check("pages", d), [])
            self.assertEqual(site_target.main(["x", "pages", tmp]), 0)

    def test_the_marker_file_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "site-kind.txt").write_text("astro\n", encoding="utf-8")
            errors = site_target.check("pages", Path(tmp))
            self.assertEqual(len(errors), 1)
            self.assertIn("VPS only", errors[0])
            self.assertEqual(site_target.main(["x", "pages", tmp]), 1)

    def test_an_astro_folder_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "_astro").mkdir()
            self.assertEqual(len(site_target.check("pages", Path(tmp))), 1)

    def test_an_astro_generator_tag_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "index.html").write_text(
                '<html><head><meta name="generator" content="Astro v5.4.0"></head></html>', encoding="utf-8"
            )
            errors = site_target.check("pages", Path(tmp))
            self.assertEqual(len(errors), 1)
            self.assertIn("generator", errors[0])

    def test_astro_named_outside_a_generator_tag_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "index.html").write_text("<html><body>built with astro, see the blog</body></html>", encoding="utf-8")
            self.assertEqual(site_target.check("pages", Path(tmp)), [])

    def test_a_missing_folder_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(site_target.main(["x", "pages", str(Path(tmp) / "nope")]), 1)


class VpsTest(unittest.TestCase):
    def test_the_astro_marker_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "site-kind.txt").write_text("astro\n", encoding="utf-8")
            self.assertEqual(site_target.check("vps", Path(tmp)), [])
            self.assertEqual(site_target.main(["x", "vps", tmp]), 0)

    def test_a_marker_without_newline_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "site-kind.txt").write_text("astro", encoding="utf-8")
            self.assertEqual(site_target.check("vps", Path(tmp)), [])

    def test_a_missing_marker_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "index.html").write_text("<html></html>", encoding="utf-8")
            errors = site_target.check("vps", Path(tmp))
            self.assertEqual(len(errors), 1)
            self.assertIn("missing", errors[0])
            self.assertEqual(site_target.main(["x", "vps", tmp]), 1)

    def test_a_wrong_marker_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "site-kind.txt").write_text("html\n", encoding="utf-8")
            self.assertEqual(len(site_target.check("vps", Path(tmp))), 1)


if __name__ == "__main__":
    unittest.main()
