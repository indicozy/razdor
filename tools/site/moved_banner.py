#!/usr/bin/env python3
"""Adds the "site moved" notice to the old hand-made site's pages (stdlib only).

GitHub Pages (https://indicozy.github.io/razdor/) and GitVerse Pages (https://indicozy.gitverse.site/razdor/)
keep serving the old hand-made site (the gh-pages branch). Its pages get a notice bar right after the opening
<body> tag, saying the site moved to https://razdor.indicozy.dev, and a canonical link to the new address
(when the page has none). The bar is in the page itself, with inline styles only, so it needs no CSS file.

- Only the *.html files directly in DIR are changed. Subfolders (the wiki/ folder) are never touched.
- A page whose name has `en` as a dash-separated word (en.html, install-en.html) gets the English text and
  the /en/ address; the others get the Russian text and the root address.
- A page that already has the bar (id="razdor-moved") is skipped, so running it twice changes nothing.
- A page without an opening <body> tag is left as it is.

Usage: python3 -I tools/site/moved_banner.py DIR   (rewrites the HTML files under DIR in place)
Exits 1 when DIR has no index.html.
"""

import re
import sys
from pathlib import Path

MARK = 'id="razdor-moved"'
TARGET_RU = "https://razdor.indicozy.dev/"
TARGET_EN = "https://razdor.indicozy.dev/en/"
TEXT_RU = "Сайт Razdor переехал на"
TEXT_EN = "The Razdor site has moved to"
LINK_TEXT = "razdor.indicozy.dev"

BODY_OPEN = re.compile(r"<body\b[^>]*>", re.IGNORECASE)
HEAD_CLOSE = re.compile(r"</head\s*>", re.IGNORECASE)
CANONICAL = re.compile(r"""<link\b[^>]*\brel=["']canonical["']""", re.IGNORECASE)

BAR_STYLE = (
    "display:block;position:static;width:100%;box-sizing:border-box;margin:0;"
    "padding:10px 16px;background:#7a1f12;color:#fff;font-family:Arial,Helvetica,sans-serif;"
    "font-size:16px;font-weight:bold;line-height:1.4;text-align:center"
)
LINK_STYLE = "color:#fff;text-decoration:underline"


def is_english(name: str) -> bool:
    """True for a page whose file name has `en` as a dash-separated word (en.html, install-en.html)."""
    return "en" in Path(name).stem.split("-")


def bar_html(name: str) -> str:
    """The notice bar for a page called `name` (a file name, no folder)."""
    en = is_english(name)
    target = TARGET_EN if en else TARGET_RU
    text = TEXT_EN if en else TEXT_RU
    link = f'<a href="{target}" style="{LINK_STYLE}">{LINK_TEXT}</a>'
    return f'<div {MARK} role="status" style="{BAR_STYLE}">{text} {link}</div>'


def add_notice(html: str, name: str) -> str:
    """The page with the notice bar and the canonical link (see the module doc). Unchanged when it is
    already marked or has no <body> tag."""
    if MARK in html:
        return html
    m = BODY_OPEN.search(html)
    if not m:
        return html
    target = TARGET_EN if is_english(name) else TARGET_RU
    out = html[: m.end()] + bar_html(name) + html[m.end():]
    if not CANONICAL.search(out) and HEAD_CLOSE.search(out):
        tag = f'<link rel="canonical" href="{target}">'
        out = HEAD_CLOSE.sub(lambda _: tag + "</head>", out, count=1)
    return out


def run(root: Path) -> int:
    """Marks every top-level HTML page of root in place; returns how many files changed."""
    changed = 0
    for path in sorted(root.glob("*.html")):
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        new = add_notice(text, path.name)
        if new != text:
            path.write_text(new, encoding="utf-8")
            changed += 1
    return changed


def main(argv: list) -> int:
    if len(argv) != 2:
        print("usage: moved_banner.py DIR", file=sys.stderr)
        return 2
    root = Path(argv[1])
    if not root.is_dir():
        print(f"crit: {root} is not a folder", file=sys.stderr)
        return 1
    if not (root / "index.html").is_file():
        print(f"crit: {root} has no index.html (not the old site)", file=sys.stderr)
        return 1
    print(f"info: moved notice added to {run(root)} pages of {root}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
