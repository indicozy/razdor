#!/usr/bin/env python3
"""Checks which website a built folder is, so the two sites never reach the wrong host.

The rule (the owner's decision, 2026-11-30):
- the Astro site (site/, built into site/dist) is deployed ONLY to the owner's VPS (razdor.indicozy.dev, through the
  pre-release site-latest that razdor-mirror pulls);
- the old hand-made HTML site (branch gh-pages: index.html, en.html, install.html, style.css...) is deployed ONLY to
  GitHub Pages (indicozy.github.io/razdor).

The Astro build carries the marker file site-kind.txt (content "astro") at its root, from site/public/.

Modes:
- pages DIR: DIR is the GitHub Pages site. Fails when DIR holds site-kind.txt, or an _astro folder (Astro's
  assets), or an index.html whose <meta name="generator"> names Astro.
- vps DIR: DIR is the VPS site. Fails unless DIR/site-kind.txt exists and its stripped content is "astro".

Exit 0 when the folder is the right kind; exit 1 with a ::error:: line otherwise.

Usage: python3 -I tools/site/site_target.py pages DIR | vps DIR
"""

import re
import sys
from pathlib import Path

MARKER = "site-kind.txt"
KIND = "astro"
# A <meta> tag whose name is "generator" and whose content mentions Astro (Astro writes "Astro v5.x").
GENERATOR_META = re.compile(r"<meta\b[^>]*\bname=[\"']generator[\"'][^>]*>", re.IGNORECASE)


def pages_errors(dir_: Path) -> list:
    errors = []
    if (dir_ / MARKER).exists():
        errors.append(f"{MARKER} is in {dir_}: the Astro site goes to the owner's VPS only, not to GitHub Pages")
    if (dir_ / "_astro").exists():
        errors.append(f"an _astro folder is in {dir_}: the Astro site goes to the owner's VPS only, not to GitHub Pages")
    index = dir_ / "index.html"
    if index.is_file():
        text = index.read_text(encoding="utf-8", errors="replace")
        if any("astro" in tag.lower() for tag in GENERATOR_META.findall(text)):
            errors.append(f"{index} names Astro as its generator: the Astro site goes to the owner's VPS only")
    return errors


def vps_errors(dir_: Path) -> list:
    marker = dir_ / MARKER
    if not marker.is_file():
        return [f"{MARKER} is missing in {dir_}: only the Astro site goes to the owner's VPS (the old HTML site goes to GitHub Pages only)"]
    if marker.read_text(encoding="utf-8", errors="replace").strip() != KIND:
        return [f"{MARKER} in {dir_} is not '{KIND}': only the Astro site goes to the owner's VPS"]
    return []


def check(mode: str, dir_: Path) -> list:
    if not dir_.is_dir():
        return [f"{dir_} is not a folder"]
    if mode == "pages":
        return pages_errors(dir_)
    return vps_errors(dir_)


def main(argv: list) -> int:
    if len(argv) != 3 or argv[1] not in ("pages", "vps"):
        print("usage: site_target.py pages|vps DIR", file=sys.stderr)
        return 2
    errors = check(argv[1], Path(argv[2]))
    for e in errors:
        print(f"::error::{e}")
    if errors:
        return 1
    print(f"info: {argv[2]} is the right site for {argv[1]}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
