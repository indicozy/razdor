#!/usr/bin/env python3
"""Compares the player's hand decisions in battles with the two battle AIs (analysis only).

For every decision the player made by hand, `razdor-decisions` (src/bin/razdor-decisions.rs) says what
the original AI and «Максимум» would have done in the same position, whether the player's act agrees
with each, and how each of the three positions plays out (rollout scores). This script drives it in
three steps:

- `fetch`: picks the battles from the battle CSV (`--csv`, the server's export: game dt, no autobattle,
  and `--hard`: a foe win, a player loss or 5+ turns), spreads `--limit` of them evenly over the sorted
  ids, and downloads each one (`GET /v1/battles/{id}`: the metadata, then the record, framed) into
  `<out>/battles/<id>.bin`. Existing files are kept. Needs the admin token in
  `~/.config/razdor/admin-token`; the token is only sent in the request header and never printed.
- `run`: runs `razdor-decisions` over the downloaded files, `--chunk` files per process, and writes
  `<out>/decisions.jsonl` (one JSON row per decision, `{"battle": id, "error": ...}` for a battle that
  cannot be analysed). A process that dies is retried one file at a time, and a file that still fails
  gets an error row, so every file is accounted for. The install is `RAZDOR_DT_DIR` in the environment.
- `summary`: aggregates `decisions.jsonl` into `<out>/summary.md`: battles analysed and failed (by
  reason), agreement with each AI overall, per act kind and per rules split, the rollout outcome of the
  disagreements, and the largest margins. The report holds battle ids, never install ids.

Nothing here posts to the server, and nothing is committed: the output folder is private.

Usage: python3 -I tools/stats/battle_decisions.py fetch --out DIR [--csv FILE] [--hard] [--limit N]
       python3 -I tools/stats/battle_decisions.py run --out DIR [--binary FILE] [--nodes N] [--chunk N]
       python3 -I tools/stats/battle_decisions.py summary --out DIR
"""

import argparse
import csv
import json
import os
import re
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.request

DEFAULT_CSV = "/mnt/ai_models/razdor-stats/battles/battles-2026-11-30.csv"
DEFAULT_BINARY = "/mnt/ai_models/razdor-stats/battles/bin/razdor-decisions"
DEFAULT_SERVER = "https://razdor.indicozy.dev/api"
TOKEN_FILE = os.path.expanduser("~/.config/razdor/admin-token")
ADMIN_HEADER = "x-razdor-admin"
CHUNK = 20
ACT_KINDS = ("attack", "spell", "move", "pass", "own_cell", "other")
BATTLE_ID = re.compile(r"[A-Za-z0-9_-]+")


def read_token():
    """The admin token from its file (whitespace stripped). Never printed."""
    try:
        with open(TOKEN_FILE, encoding="utf-8") as f:
            token = f.read().strip()
    except OSError:
        sys.exit(f"the admin token file is missing: {TOKEN_FILE}")
    if not token:
        sys.exit(f"the admin token file is empty: {TOKEN_FILE}")
    return token


def select_battles(csv_path, hard, limit):
    """The battle ids to fetch: game dt, no autobattle, the hard filter, an even spread by sorted id."""
    rows = []
    with open(csv_path, newline="", encoding="utf-8") as f:
        for row in csv.DictReader(f):
            if row.get("game") != "dt":
                continue
            try:
                tags = json.loads(row.get("tags") or "[]")
            except json.JSONDecodeError:
                tags = []
            if "autobattle" in tags:
                continue
            if hard and not (row.get("winner") == "foe" or int(row.get("player_losses") or 0) > 0 or int(row.get("turns") or 0) >= 5):
                continue
            if not BATTLE_ID.fullmatch(row.get("id") or ""):
                continue
            rows.append(row["id"])
    rows = sorted(set(rows))
    if limit is None or limit >= len(rows):
        return rows
    return [rows[i * len(rows) // limit] for i in range(limit)]


def fetch(args):
    token = read_token()
    ids = select_battles(args.csv, args.hard, args.limit)
    battles = os.path.join(args.out, "battles")
    os.makedirs(battles, mode=0o700, exist_ok=True)
    got = kept = failed = 0
    for battle_id in ids:
        path = os.path.join(battles, battle_id + ".bin")
        if os.path.exists(path):
            kept += 1
            continue
        req = urllib.request.Request(f"{args.server.rstrip('/')}/v1/battles/{battle_id}", headers={ADMIN_HEADER: token})
        try:
            with urllib.request.urlopen(req, timeout=60) as resp:
                body = resp.read()
        except (urllib.error.URLError, OSError) as e:
            failed += 1
            print(f"fetch {battle_id} failed: {getattr(e, 'code', type(e).__name__)}", file=sys.stderr)
            continue
        with open(path + ".part", "wb") as f:
            f.write(body)
        os.replace(path + ".part", path)
        got += 1
    print(f"selected {len(ids)}: downloaded {got}, kept {kept}, failed {failed}")


def run_binary(binary, files, nodes):
    cmd = [binary] + (["--nodes", str(nodes)] if nodes is not None else []) + files
    return subprocess.run(cmd, capture_output=True, text=True, check=False)


def run(args):
    battles = os.path.join(args.out, "battles")
    files = sorted(os.path.join(battles, n) for n in os.listdir(battles) if n.endswith(".bin"))
    if not files:
        sys.exit(f"no battle files in {battles}: run fetch first")
    out_path = os.path.join(args.out, "decisions.jsonl")
    rows_written = errors = retried = 0
    with open(out_path, "w", encoding="utf-8") as out:
        for start in range(0, len(files), args.chunk):
            chunk = files[start:start + args.chunk]
            began = time.monotonic()
            done = run_binary(args.binary, chunk, args.nodes)
            if done.returncode != 0:
                # The process died: each file of the chunk runs alone, so one bad file costs one row.
                retried += 1
                results = []
                for path in chunk:
                    one = run_binary(args.binary, [path], args.nodes)
                    if one.returncode != 0:
                        name = os.path.splitext(os.path.basename(path))[0]
                        tail = (one.stderr or "").strip().splitlines()[-1:] or ["no output"]
                        results.append(json.dumps({"battle": name, "error": f"razdor-decisions exited {one.returncode}: {tail[0][:200]}"}))
                    else:
                        results.append(one.stdout.rstrip("\n"))
                stdout = "\n".join(r for r in results if r)
            else:
                stdout = done.stdout.rstrip("\n")
            for line in stdout.splitlines():
                if not line.strip():
                    continue
                out.write(line + "\n")
                rows_written += 1
                if '"error"' in line:
                    errors += 1
            print(f"chunk {start // args.chunk + 1}: {len(chunk)} files, {time.monotonic() - began:.1f} s")
    print(f"wrote {out_path}: {rows_written} rows, {errors} error rows, {retried} chunks retried one file at a time")


# ---- summary -------------------------------------------------------------------------------------

def read_rows(path):
    decisions, failures = [], []
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            row = json.loads(line)
            (failures if "error" in row else decisions).append(row)
    return decisions, failures


def share(n, d):
    return n / d if d else None


def group(rows):
    """Agreement and disagreement outcomes of a set of decisions."""
    n = len(rows)
    dis_o = [r for r in rows if not r["agree_original"]]
    dis_m = [r for r in rows if not r["agree_max"]]

    def outcome(dis, key):
        better = sum(1 for r in dis if r["score_player"] > r[key])
        worse = sum(1 for r in dis if r["score_player"] < r[key])
        diff = statistics.mean(r["score_player"] - r[key] for r in dis) if dis else None
        return {"n": len(dis), "better": share(better, len(dis)), "worse": share(worse, len(dis)), "mean_diff": diff}

    return {
        "n": n,
        "agree_original": share(sum(1 for r in rows if r["agree_original"]), n),
        "agree_max": share(sum(1 for r in rows if r["agree_max"]), n),
        "vs_original": outcome(dis_o, "score_original"),
        "vs_max": outcome(dis_m, "score_max"),
    }


def normalize_reason(reason):
    return re.sub(r"\d+", "N", reason)[:100]


def pct(x):
    return "-" if x is None else f"{100 * x:.1f}%"


def num(x):
    return "-" if x is None else f"{x:+.0f}"


def cell(text):
    return str(text).replace("|", "/").replace("\n", " ")


def top_table(title, rows):
    lines = [f"### {title}", "", "| battle | decision | round | unit | player act | original move | max move | P | O | M |", "|---|---|---|---|---|---|---|---|---|---|"]
    for r in rows:
        lines.append(
            f"| {cell(r['battle'])} | {r['decision']} | {r['round']} | {cell(r['unit'])} | {cell(r['player_act'])} | {cell(r['original_move'])} | {cell(r['max_move'])} "
            f"| {r['score_player']} | {r['score_original']} | {r['score_max']} |"
        )
    if not rows:
        lines.append("| (none) | | | | | | | | | |")
    return lines + [""]


def summarize(decisions, failures, fetched):
    """The Markdown report's text (`summary.md`) for the rows of one run."""
    failed_ids = {r["battle"] for r in failures}
    analysed = max(fetched - len(failed_ids), 0)
    battles_with_decisions = {r["battle"] for r in decisions}
    overall = group(decisions)
    lines = ["# Battle decisions: the player against the battle AIs", "", "Analysis only. Battle ids only.", ""]
    lines += ["## Battles", "", "| | |", "|---|---|", f"| battles fetched | {fetched} |", f"| analysed (replayed) | {analysed} |",
              f"| failed | {len(failed_ids)} |", f"| with hand decisions | {len(battles_with_decisions)} |", f"| hand decisions | {len(decisions)} |", ""]
    if failures:
        reasons = {}
        for r in failures:
            reasons.setdefault(normalize_reason(r["error"]), set()).add(r["battle"])
        lines += ["### Failed battles, by reason", "", "| battles | reason |", "|---|---|"]
        for reason, ids in sorted(reasons.items(), key=lambda kv: -len(kv[1])):
            lines.append(f"| {len(ids)} | {cell(reason)} |")
        lines.append("")

    lines += ["## Agreement with the AIs", "", f"Player's act equals the original AI's move: **{pct(overall['agree_original'])}**; "
              f"equals «Максимум»'s move: **{pct(overall['agree_max'])}** (of {overall['n']} decisions).", "",
              "| act kind | decisions | agree original | agree max | disagree with original: player better | mean diff | disagree with max: player better | mean diff |",
              "|---|---|---|---|---|---|---|---|"]
    for kind in ACT_KINDS:
        rs = [r for r in decisions if r["act_kind"] == kind]
        if not rs:
            continue
        g = group(rs)
        lines.append(f"| {kind} | {g['n']} | {pct(g['agree_original'])} | {pct(g['agree_max'])} | {pct(g['vs_original']['better'])} "
                     f"(of {g['vs_original']['n']}) | {num(g['vs_original']['mean_diff'])} | {pct(g['vs_max']['better'])} (of {g['vs_max']['n']}) | {num(g['vs_max']['mean_diff'])} |")
    lines.append("")

    lines += ["## Disagreements: how the player's position scored", "",
              "Rollout score: the position played out by the original AI on both sides, scored for the player's side (higher is better).", "",
              "| disagreement with | count | player scored higher | player scored lower | mean difference (player minus AI) |", "|---|---|---|---|---|"]
    for name, key in (("original AI", "vs_original"), ("«Максимум»", "vs_max")):
        o = overall[key]
        lines.append(f"| {name} | {o['n']} | {pct(o['better'])} | {pct(o['worse'])} | {num(o['mean_diff'])} |")
    lines.append("")

    lines += ["## By rules", "", "| rules | decisions | agree original | agree max | disagree with original: player better | disagree with max: player better |", "|---|---|---|---|---|---|"]
    for label, pick in (("no experiments", lambda r: not r.get("experiments")), ("with experiments", lambda r: bool(r.get("experiments")))):
        rs = [r for r in decisions if pick(r)]
        if not rs:
            lines.append(f"| {label} | 0 | - | - | - | - |")
            continue
        g = group(rs)
        lines.append(f"| {label} | {g['n']} | {pct(g['agree_original'])} | {pct(g['agree_max'])} | {pct(g['vs_original']['better'])} | {pct(g['vs_max']['better'])} |")
    lines.append("")

    both = [r for r in decisions if not r["agree_original"] and not r["agree_max"] and r["score_player"] > r["score_original"] and r["score_player"] > r["score_max"]]
    both.sort(key=lambda r: -min(r["score_player"] - r["score_original"], r["score_player"] - r["score_max"]))
    worst = [r for r in decisions if not r["agree_original"]]
    worst.sort(key=lambda r: r["score_player"] - r["score_original"])
    lines += top_table("Top 15: the player beat both AIs (ranked by the smaller margin)", both[:15])
    lines += top_table("Top 15: the player did worst against the original AI", worst[:15])
    return "\n".join(lines) + "\n"


def summary(args):
    decisions, failures = read_rows(os.path.join(args.out, "decisions.jsonl"))
    fetched = len([n for n in os.listdir(os.path.join(args.out, "battles")) if n.endswith(".bin")])
    text = summarize(decisions, failures, fetched)
    path = os.path.join(args.out, "summary.md")
    with open(path + ".part", "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(path + ".part", path)
    print(f"wrote {path}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("fetch", help="download the selected battles")
    p.add_argument("--out", required=True)
    p.add_argument("--csv", default=DEFAULT_CSV)
    p.add_argument("--server", default=DEFAULT_SERVER)
    p.add_argument("--hard", action="store_true", help="only foe wins, player losses or 5+ turns")
    p.add_argument("--limit", type=int, default=None, help="how many battles, spread evenly over the sorted ids")
    p.set_defaults(func=fetch)

    p = sub.add_parser("run", help="run razdor-decisions over the downloaded battles")
    p.add_argument("--out", required=True)
    p.add_argument("--binary", default=DEFAULT_BINARY)
    p.add_argument("--nodes", type=int, default=None, help="positions searched per decision (the binary's default otherwise)")
    p.add_argument("--chunk", type=int, default=CHUNK, help="files per process")
    p.set_defaults(func=run)

    p = sub.add_parser("summary", help="write summary.md from decisions.jsonl")
    p.add_argument("--out", required=True)
    p.set_defaults(func=summary)

    args = parser.parse_args(argv)
    args.func(args)


if __name__ == "__main__":
    main()
