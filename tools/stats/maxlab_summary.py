#!/usr/bin/env python3
"""Summarises the «Максимум» lab (`razdor-maxlab`, docs/flows/battle-ai.md §8) as Markdown.

Input: the directory the lab wrote (`fallback.jsonl`, `h2h-*.jsonl`, one row per line), and the
battles' CSV (`battles-*.csv`, for the map and the install of each battle; `id` and `install_id`).

Output: `summary.md` in the directory (or `--out`). Sections: the fallback diagnostics' counts; per
configuration the games, wins and worth; the paired comparison of each configuration with the one
before it (wins, McNemar's exact test on the discordant games, worth deltas, a sign test on the
starts); the same wins per map and per install.

A game is a (battle, side) pair: each battle is played twice in a head-to-head, once per side.
A start is a battle; its two games are its orientations.

Usage: python3 -I tools/stats/maxlab_summary.py --dir DIR --csv CSV [--out FILE] [--base LABEL]

Head-to-heads against an opponent other than `orig` (`--b`) are reported as `config vs opponent`, not
paired with the `orig` games; `--base` pairs each `orig` configuration with the given one.
"""

from __future__ import annotations

import argparse
import csv
import glob
import json
import math
import os
import re
import statistics
from collections import defaultdict


def binom_two_sided(n: int, k: int) -> float:
    """Exact two-sided binomial test p-value of `k` successes in `n` fair trials."""
    if n == 0:
        return 1.0
    tail = sum(math.comb(n, i) for i in range(0, min(k, n - k) + 1)) / 2 ** n
    return min(1.0, 2 * tail)


def mcnemar_exact(only_x: int, only_y: int) -> float:
    """McNemar's exact test on the discordant pairs: `only_x` games won by X alone, `only_y` by Y alone."""
    return binom_two_sided(only_x + only_y, min(only_x, only_y))


def load_rows(paths: list[str]) -> tuple[list[dict], list[dict]]:
    """The rows of the JSONL files, as (rows, errors). A line that does not parse is an error."""
    rows, errors = [], []
    for path in paths:
        with open(path, encoding="utf-8") as f:
            for line in f:
                line = line.strip()
                if not line:
                    continue
                try:
                    row = json.loads(line)
                except json.JSONDecodeError as e:
                    errors.append({"battle": None, "error": f"unparsable line in {os.path.basename(path)}: {e}"})
                    continue
                (errors if "error" in row else rows).append(row)
    return rows, errors


def load_battles(csv_path: str) -> dict[str, dict]:
    """Battle id -> {map, install} from the battles' CSV."""
    with open(csv_path, encoding="utf-8", newline="") as f:
        return {r["id"]: {"map": r.get("map") or "unknown", "install": r.get("install_id") or "unknown"} for r in csv.DictReader(f)}


def config_order(label: str) -> tuple[int, int, str]:
    """Sort key of a configuration: `orig` first, then `max:N` by N, then its switches (`max:600:lost`)."""
    m = re.fullmatch(r"max:(\d+)(:[a-z:]+)?", label)
    if m:
        return (1, int(m.group(1)), m.group(2) or "")
    return (0, 0, "")


def games_by_config(rows: list[dict]) -> dict[str, dict[tuple[str, str], dict]]:
    """config -> {(battle, side): row}. A configuration played against another than `orig` is the
    label `config vs opponent`. A row of a game that is not in the head-to-head is ignored."""
    out: dict[str, dict[tuple[str, str], dict]] = defaultdict(dict)
    for r in rows:
        if "config" in r and "side" in r:
            opponent = r.get("opponent", "orig")
            label = r["config"] if opponent == "orig" else f"{r['config']} vs {opponent}"
            out[label][(r["battle"], r["side"])] = r
    return out


def mean_se(values: list[float]) -> tuple[float, float]:
    if not values:
        return 0.0, 0.0
    if len(values) == 1:
        return values[0], 0.0
    return statistics.fmean(values), statistics.stdev(values) / math.sqrt(len(values))


def compare(x: dict[tuple[str, str], dict], y: dict[tuple[str, str], dict]) -> dict:
    """Paired comparison of configuration Y with X over the games both played.

    `only_x` / `only_y`: the games X alone won / Y alone won (McNemar's discordant pairs). The
    worth deltas are Y minus X (permille). The starts: a start's score is its wins over both
    orientations; `starts_y_better` / `starts_x_better` count the starts whose score differs, and
    the sign test is exact on those.
    """
    common = sorted(set(x) & set(y))
    only_x = only_y = both = neither = 0
    for key in common:
        wx, wy = x[key]["won"], y[key]["won"]
        if wx and wy:
            both += 1
        elif wx:
            only_x += 1
        elif wy:
            only_y += 1
        else:
            neither += 1
    kept_mean, kept_se = mean_se([y[k]["kept"] - x[k]["kept"] for k in common])
    taken_mean, taken_se = mean_se([y[k]["taken"] - x[k]["taken"] for k in common])
    starts = defaultdict(lambda: [0, 0])
    for battle, side in common:
        starts[battle][0] += int(x[(battle, side)]["won"])
        starts[battle][1] += int(y[(battle, side)]["won"])
    y_better = sum(1 for sx, sy in starts.values() if sy > sx)
    x_better = sum(1 for sx, sy in starts.values() if sx > sy)
    return {
        "games": len(common),
        "x_wins": only_x + both,
        "y_wins": only_y + both,
        "only_x": only_x,
        "only_y": only_y,
        "both": both,
        "neither": neither,
        "mcnemar_p": mcnemar_exact(only_x, only_y),
        "kept_delta": kept_mean,
        "kept_delta_se": kept_se,
        "taken_delta": taken_mean,
        "taken_delta_se": taken_se,
        "starts": len(starts),
        "starts_y_better": y_better,
        "starts_x_better": x_better,
        "sign_p": binom_two_sided(y_better + x_better, min(y_better, x_better)),
    }


def wins_by_group(games: dict[str, dict[tuple[str, str], dict]], group_of: dict[str, str]) -> dict[str, dict[str, tuple[int, int]]]:
    """group -> config -> (wins, games), over every game whose battle has a group."""
    out: dict[str, dict[str, list[int]]] = defaultdict(lambda: defaultdict(lambda: [0, 0]))
    for config, rows in games.items():
        for (battle, _side), r in rows.items():
            g = group_of.get(battle, "unknown")
            out[g][config][0] += int(r["won"])
            out[g][config][1] += 1
    return {g: {c: (w, n) for c, (w, n) in cs.items()} for g, cs in out.items()}


def fmt_p(p: float) -> str:
    return "1" if p >= 0.9995 else f"{p:.4f}"


def fallback_section(rows: list[dict], errors: list[dict]) -> list[str]:
    if not rows and not errors:
        return ["## Fallback (recorded «Максимум» moves)", "", "No rows.", ""]
    battles = {r["battle"] for r in rows}
    n = len(rows)

    def count(key: str) -> int:
        return sum(1 for r in rows if r.get(key) is True)

    unrecorded = sum({r["battle"]: r.get("unrecorded_turns", 0) for r in rows}.values())
    replay_ok = len({r["battle"] for r in rows if r.get("replays_to_result")})
    lines = [
        "## Fallback (recorded «Максимум» moves)",
        "",
        f"- Battles with «Максимум» on the enemy side analysed: {len(battles)} (error rows: {len(errors)}).",
        f"- Replays ending with the recorded result: {replay_ok} of {len(battles)}.",
        f"- «Максимум» decisions: {n}. Enemy turns with no recorded move (the original AI): {unrecorded}.",
        f"- The search sees a loss (value at most −2³⁹): {count('sees_loss')} ({100 * count('sees_loss') / max(n, 1):.1f}%); "
        f"the Campaign fallback to the original applies to {count('fallback_applied')}.",
        f"- The search's choice is the original's: {count('choice_is_original')}. "
        f"The recorded move is the search's choice: {count('recorded_eq_choice')}; the original's: {count('recorded_eq_original')}.",
        "",
    ]
    return lines


def configs_section(games: dict[str, dict[tuple[str, str], dict]]) -> list[str]:
    lines = [
        "## Per configuration",
        "",
        "| config | games | wins | win rate | turn limit | worth kept (‰) | worth taken (‰) | search nodes / game |",
        "|---|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for config in sorted(games, key=config_order):
        rows = list(games[config].values())
        n = len(rows)
        wins = sum(int(r["won"]) for r in rows)
        tl = sum(int(r.get("turn_limit", False)) for r in rows)
        kept = statistics.fmean(r["kept"] for r in rows) if rows else 0
        taken = statistics.fmean(r["taken"] for r in rows) if rows else 0
        nodes = statistics.fmean(r.get("nodes", 0) for r in rows) if rows else 0
        lines.append(f"| {config} | {n} | {wins} | {100 * wins / max(n, 1):.1f}% | {tl} | {kept:.0f} | {taken:.0f} | {nodes:.0f} |")
    lines.append("")
    return lines


def pairs_section(games: dict[str, dict[tuple[str, str], dict]], base: str | None = None) -> list[str]:
    """Each configuration against the one before it in order, or with `base` against each of the others
    (the games against `orig` only: `vs` labels are not paired)."""
    configs = sorted((c for c in games if " vs " not in c), key=config_order)
    if base is None:
        pairs = list(zip(configs, configs[1:]))
        title = "## Paired comparison (each configuration against the one before it)"
    else:
        pairs = [(base, y) for y in configs if y != base and base in games]
        title = f"## Paired comparison (each configuration against {base})"
    lines = [
        title,
        "",
        "Games are (battle, side) pairs. McNemar: exact two-sided test on the discordant games. "
        "Worth deltas: Y minus X, permille, mean ± standard error. Starts: a battle's score is its wins "
        "over both sides; the sign test is exact on the starts whose scores differ.",
        "",
        "| X | Y | games | X wins | Y wins | only X | only Y | McNemar p | kept Δ (‰) | taken Δ (‰) | starts | Y better | X better | sign p |",
        "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for x, y in pairs:
        c = compare(games[x], games[y])
        lines.append(
            f"| {x} | {y} | {c['games']} | {c['x_wins']} | {c['y_wins']} | {c['only_x']} | {c['only_y']} | "
            f"{fmt_p(c['mcnemar_p'])} | {c['kept_delta']:+.1f} ± {c['kept_delta_se']:.1f} | "
            f"{c['taken_delta']:+.1f} ± {c['taken_delta_se']:.1f} | {c['starts']} | {c['starts_y_better']} | "
            f"{c['starts_x_better']} | {fmt_p(c['sign_p'])} |"
        )
    lines.append("")
    if "orig" in games:
        lines.append("Each configuration against `orig` (the same games):")
        lines.append("")
        lines.append("| X | Y | games | McNemar p | kept Δ (‰) | taken Δ (‰) |")
        lines.append("|---|---|---:|---:|---:|---:|")
        for y in configs:
            if y == "orig":
                continue
            c = compare(games["orig"], games[y])
            lines.append(
                f"| orig | {y} | {c['games']} | {fmt_p(c['mcnemar_p'])} | {c['kept_delta']:+.1f} ± {c['kept_delta_se']:.1f} | "
                f"{c['taken_delta']:+.1f} ± {c['taken_delta_se']:.1f} |"
            )
        lines.append("")
    return lines


def group_section(title: str, key: str, games: dict[str, dict[tuple[str, str], dict]], groups: dict[str, dict[str, tuple[int, int]]]) -> list[str]:
    configs = sorted(games, key=config_order)
    lines = [f"## Wins per {key}", "", "Wins / games for each configuration.", ""]
    lines.append("| " + key + " | " + " | ".join(configs) + " |")
    lines.append("|---|" + "---:|" * len(configs))
    for g in sorted(groups, key=lambda g: (-sum(n for _, n in groups[g].values()), g)):
        cells = []
        for c in configs:
            w, n = groups[g].get(c, (0, 0))
            cells.append(f"{w}/{n}" if n else "-")
        lines.append(f"| {g} | " + " | ".join(cells) + " |")
    lines.append("")
    return lines


def summary(directory: str, csv_path: str, base: str | None = None) -> str:
    battles = load_battles(csv_path)
    map_of = {b: v["map"] for b, v in battles.items()}
    install_of = {b: v["install"] for b, v in battles.items()}
    fallback_path = os.path.join(directory, "fallback.jsonl")
    f_rows, f_errors = load_rows([fallback_path]) if os.path.exists(fallback_path) else ([], [])
    h2h_paths = sorted(glob.glob(os.path.join(directory, "h2h-*.jsonl")))
    h_rows, h_errors = load_rows(h2h_paths)
    games = games_by_config(h_rows)
    starts = {r["battle"] for r in h_rows if "config" in r}
    lines = [
        "# «Максимум» lab: summary",
        "",
        f"Directory: `{os.path.basename(os.path.normpath(directory))}`. Head-to-head files: {len(h2h_paths)}; "
        f"starts: {len(starts)}; error rows: {len(h_errors)}.",
        "",
    ]
    lines += fallback_section(f_rows, f_errors)
    lines += configs_section(games)
    lines += pairs_section(games, base)
    lines += group_section("Map", "map", games, wins_by_group(games, map_of))
    lines += group_section("Install", "install", games, wins_by_group(games, install_of))
    return "\n".join(lines) + "\n"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--dir", required=True, help="the lab's output directory")
    ap.add_argument("--csv", required=True, help="the battles' CSV (battles-*.csv)")
    ap.add_argument("--out", help="the Markdown file (default: summary.md in --dir)")
    ap.add_argument("--base", help="pair every configuration against this one (e.g. max:600), not each with the one before it")
    args = ap.parse_args()
    out = args.out or os.path.join(args.dir, "summary.md")
    with open(out, "w", encoding="utf-8") as f:
        f.write(summary(args.dir, args.csv, args.base))
    print(out)


if __name__ == "__main__":
    main()
