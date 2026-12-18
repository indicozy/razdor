"""Unit tests for the pure helpers of build.py. Run from this directory:

    python3 -m unittest test_build -v

build.py is only standard library and guards its main with `if __name__ == "__main__"`, so importing it
has no side effects; it is loaded by path so the test does not depend on the working directory.
"""
import importlib.util
import os
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("build", os.path.join(HERE, "build.py"))
build = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(build)


class StrayCopiesTest(unittest.TestCase):
    def test_stray_found(self):
        # The old copy names a map with literal quotes (unresolved); the new copy has the same title and resolves.
        entry_files = [("old.DTm", '"Lake.final.DTm"'), ("new.final.DTm", "Lake.DTm"), ("Lake.DTm", "")]
        links = {"old.DTm": None, "new.final.DTm": "Lake.DTm", "Lake.DTm": None}
        titles = {"old.DTm": "East Province", "new.final.DTm": "East Province", "Lake.DTm": "Lake"}
        self.assertEqual(build.stray_copies(entry_files, links, titles), {"old.DTm"})

    def test_not_stray_when_another_chapter_links_to_it(self):
        # The same broken copy, but the chapter before it names it, so the chain needs it.
        entry_files = [("first.DTm", "old.DTm"), ("old.DTm", '"Lake.final.DTm"'), ("new.final.DTm", "Lake.DTm"),
                       ("Lake.DTm", "")]
        links = {"first.DTm": "old.DTm", "old.DTm": None, "new.final.DTm": "Lake.DTm", "Lake.DTm": None}
        titles = {"first.DTm": "Start", "old.DTm": "East Province", "new.final.DTm": "East Province",
                  "Lake.DTm": "Lake"}
        self.assertEqual(build.stray_copies(entry_files, links, titles), set())

    def test_not_stray_when_no_same_title_twin_resolves(self):
        # Both copies of the title are broken: nothing in the campaign plays on from them, so neither is dropped.
        entry_files = [("a.DTm", '"Lake.DTm"'), ("b.DTm", '"Lake.final.DTm"'), ("Lake.DTm", "")]
        links = {"a.DTm": None, "b.DTm": None, "Lake.DTm": None}
        titles = {"a.DTm": "East Province", "b.DTm": "East Province", "Lake.DTm": "Lake"}
        self.assertEqual(build.stray_copies(entry_files, links, titles), set())

    def test_title_match_ignores_case_and_spaces(self):
        entry_files = [("old.DTm", '"x.DTm"'), ("new.DTm", "x.DTm"), ("x.DTm", "")]
        links = {"old.DTm": None, "new.DTm": "x.DTm", "x.DTm": None}
        titles = {"old.DTm": "Dark  Hike", "new.DTm": "dark hike", "x.DTm": "X"}
        self.assertEqual(build.stray_copies(entry_files, links, titles), {"old.DTm"})

    def test_empty_title_is_never_a_twin(self):
        entry_files = [("old.DTm", '"x.DTm"'), ("new.DTm", "x.DTm"), ("x.DTm", "")]
        links = {"old.DTm": None, "new.DTm": "x.DTm", "x.DTm": None}
        titles = {"old.DTm": "", "new.DTm": "", "x.DTm": ""}
        self.assertEqual(build.stray_copies(entry_files, links, titles), set())

    def test_campaign_end_twin_counts(self):
        # A same-title twin with an empty next-map field is the campaign's end, which also makes the broken copy stray.
        entry_files = [("old.DTm", '"Lake.DTm"'), ("end.DTm", "")]
        links = {"old.DTm": None, "end.DTm": None}
        titles = {"old.DTm": "Finale", "end.DTm": "Finale"}
        self.assertEqual(build.stray_copies(entry_files, links, titles), {"old.DTm"})


if __name__ == "__main__":
    unittest.main()
