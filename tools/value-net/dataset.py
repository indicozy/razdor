"""The value network's dataset (Razdor's lab, `docs/flows/value-net.md`): a reader and a summary.

The generator is Rust (`src/rules/battle/max_ai/value/gen.rs`, the ignored test
`generate_the_value_dataset`); it writes a folder:

- `manifest.json`: the config, the schema (every column's name and divisor), the labels' and
  the meta's names, the installs, the parts and the counters;
- `part-NN.features.i16`: each thread's positions, `features` little-endian i16 each;
- `part-NN.labels.i64`: the same positions' labels, little-endian i64;
- `meta.i64`: every position's meta and `mm_eval`, by part, then index.

`i64::MIN` (`manifest.no_label`) is a label the position does not have. A score is
`Battle::max_eval` for the side to move: ±`manifest.win` for a win or loss, plus the worth it
has left minus the other side's. Worths are in the search's units (tactical value × 1000 × the
share of HP, plus the HP). A feature stored with divisor `d` is `value / d`.

    python3 -I tools/value-net/dataset.py stats <folder> [--split train|heldout|all]

Needs numpy (the lab's venv has it).
"""

import argparse
import json
import os
import sys

import numpy as np


class Dataset:
    """A generated folder, memory-mapped; `part` gives a part's features and labels, `label`
    and `feature` a column over every position (aligned with `meta`'s rows)."""

    def __init__(self, folder):
        self.folder = folder
        with open(os.path.join(folder, "manifest.json"), encoding="utf-8") as f:
            self.manifest = json.load(f)
        m = self.manifest
        (self.no_label, self.win, self.records, self.width) = (m["no_label"], m["win"], m["records"], m["features"])
        self.names, self.labels, self.meta_names, self.sets, self.kinds = m["schema"]["names"], m["labels"], m["meta"], m["sets"], m["kinds"]
        self.divs = np.array(m["schema"]["divs"], dtype=np.int64)
        n, w, l, e = self.records, self.width, len(self.labels), len(self.meta_names)
        self.meta = np.memmap(os.path.join(folder, m["meta_file"]), dtype="<i8", mode="r", shape=(n, e))
        self._parts = []
        for part in m["parts"]:
            k = part["records"]
            self._parts.append(
                (
                    np.memmap(os.path.join(folder, part["features"]), dtype="<i2", mode="r", shape=(k, w)),
                    np.memmap(os.path.join(folder, part["labels"]), dtype="<i8", mode="r", shape=(k, l)),
                )
            )

    def part(self, p):
        """Part `p`: its features `[records, width]` and its labels `[records, labels]`."""
        return self._parts[p]

    def col(self, name):
        """A feature column's place."""
        return self.names.index(name)

    def label(self, name):
        """A label of every position (`meta`'s order); `mm_eval` is in the meta."""
        if name == "mm_eval":
            return np.array(self.meta[:, self.meta_names.index(name)])
        return np.concatenate([lab[:, self.labels.index(name)] for _, lab in self._parts])

    def feature(self, name):
        """A feature column of every position, as int64."""
        i = self.col(name)
        return np.concatenate([feats[:, i] for feats, _ in self._parts]).astype(np.int64)

    def matrix(self, columns=None):
        """The features of every position as one int32 array `[records, columns]` (several GB
        for a large dataset: take what a training step needs instead)."""
        if columns is None:
            return np.concatenate([np.asarray(feats) for feats, _ in self._parts], axis=0).astype(np.int32)
        columns = [self.col(c) if isinstance(c, str) else c for c in columns]
        return np.concatenate([np.asarray(feats[:, columns]) for feats, _ in self._parts], axis=0).astype(np.int32)

    def rows(self, split="all"):
        """A mask of the positions of a split: `train`, `heldout` or `all`."""
        if split == "all":
            return np.ones(self.records, dtype=bool)
        return np.array(self.meta[:, self.meta_names.index("split")] == (1 if split == "heldout" else 0))

    def outcome(self, name):
        """A score's outcome for the side to move: 1 a win, −1 a loss, 0 none (cut, or no label)."""
        v = self.label(name)
        o = np.where(v >= self.win // 2, 1, np.where(v <= -self.win // 2, -1, 0))
        return np.where(v == self.no_label, 0, o)


def stats(folder, split):
    ds = Dataset(folder)
    m, c = ds.manifest, ds.manifest["counts"]
    print(f"{folder}: {ds.records} positions, {ds.width} features, {len(ds.labels)} labels, format {m['format']}")
    print("config:", json.dumps(m["config"], ensure_ascii=False))
    for i, inst in enumerate(m["installs"]):
        print(f"  install {i}: {inst['name']}: {inst['unit_types']} unit types, battles per set {inst['battles']} ({', '.join(m['sets'])})")
    print(f"starts {c['starts']}; games {sum(c['games'])}; positions met {c['positions']}, kept {c['unique']}; numbers clamped to i16 {c['saturated']}")
    wall = c["wall_ns"] / 1e9
    print(f"wall {wall:.0f} s on {m['config']['threads']} threads (loading the starts {c['load_ns'] / 1e9:.0f} s): {ds.records / wall:.0f} positions per wall-second, {c['unique'] / max(1, c['starts']):.0f} per start")
    print(f"rollouts: {c['rollouts']}, {c['rollout_ns'] / 1e6 / max(1, c['rollouts']):.3f} ms and {c['rollout_steps'] / max(1, c['rollouts']):.1f} actions each, {c['rollout_unfinished']} unfinished")
    print(f"self-play games: {c['selfplay_games']}, {c['selfplay_ns'] / 1e6 / max(1, c['selfplay_games']):.1f} ms, {c['selfplay_decisions'] / max(1, c['selfplay_games']):.1f} decisions and {c['selfplay_nodes'] / max(1, c['selfplay_games']):.0f} positions each, {c['selfplay_unfinished']} unfinished; "
          f"{c['selfplay_ns'] / 1e6 / max(1, c['selfplay_decisions']):.2f} ms a decision")
    print(f"features: {c['features_ns'] / 1e3 / max(1, c['unique']):.1f} µs a position; first decisions searched: {c['searches']}")
    print("games by kind: " + "; ".join(f"{k}: {n} games, {s / max(1, n):.1f} actions each" for k, n, s in zip(ds.kinds, c["games"], c["game_steps"])))

    meta = np.array(ds.meta)
    col = lambda name: meta[:, ds.meta_names.index(name)]  # noqa: E731
    take = ds.rows(split)
    print(f"split {split}: {int(take.sum())} positions ({int((col('split')[take] == 1).sum())} held out)")

    def table(title, values, names):
        vals, counts = np.unique(values[take], return_counts=True)
        print(f"  {title}: " + ", ".join(f"{names[v] if 0 <= v < len(names) else v} {n}" for v, n in zip(vals.tolist(), counts.tolist())))

    table("by install", col("install"), [i["name"] for i in m["installs"]])
    table("by set", col("set"), ds.sets)
    kinds = col("kinds")[take]
    print("  by kind (a position can be in several): " + ", ".join(f"{k} {int(((kinds >> i) & 1).sum())}" for i, k in enumerate(ds.kinds)))
    occ, own, other = col("occurrences"), col("units_own"), col("units_other")
    print(f"  occurrences: mean {occ[take].mean():.2f}, max {occ[take].max()}; round 1..{col('round')[take].max()}; units own {own[take].min()}..{own[take].max()}, other {other[take].min()}..{other[take].max()}; "
          f"side to move is the player's in {100 * col('own_is_player')[take].mean():.1f}%")

    for name in ("rollout_eval", "selfplay_eval", "mm_eval"):
        known = (ds.label(name) != ds.no_label) & take
        o = ds.outcome(name)[known]
        print(f"  {name}: {int(known.sum())} positions ({100 * known.sum() / take.sum():.1f}% of the split); the side to move wins {100 * (o == 1).mean():.1f}%, loses {100 * (o == -1).mean():.1f}%, no end {100 * (o == 0).mean():.1f}%")
    both = (ds.label("rollout_eval") != ds.no_label) & (ds.label("selfplay_eval") != ds.no_label) & take
    a, b = ds.outcome("rollout_eval")[both], ds.outcome("selfplay_eval")[both]
    finished = (a != 0) & (b != 0)
    print(f"  rollout against self-play, {int(both.sum())} positions: the outcome agrees in {100 * (a == b).mean():.1f}%; both ended ({int(finished.sum())}): {100 * (a[finished] == b[finished]).mean():.1f}% "
          f"(the rollout wins what the self-play loses {int(((a == 1) & (b == -1)).sum())}, the other way {int(((a == -1) & (b == 1)).sum())})")
    mm = (ds.label("mm_eval") != ds.no_label) & both
    a2, c2 = ds.outcome("selfplay_eval")[mm], ds.outcome("mm_eval")[mm]
    print(f"  self-play from the position against the `mm` game that passed it, {int(mm.sum())}: agree in {100 * (a2 == c2).mean():.1f}%")
    for name in ("now_own_worth", "now_other_worth", "rollout_own_worth", "rollout_other_worth", "selfplay_own_worth", "selfplay_other_worth"):
        v = ds.label(name)[take]
        v = v[v != ds.no_label]
        print(f"  {name}: median {int(np.median(v))}, 5% {int(np.percentile(v, 5))}, 95% {int(np.percentile(v, 95))}, max {int(v.max())}")
    total = ds.label("now_own_worth") + ds.label("now_other_worth")
    margin = (ds.label("rollout_own_worth") - ds.label("rollout_other_worth")) / np.maximum(total, 1)
    sp_margin = (ds.label("selfplay_own_worth") - ds.label("selfplay_other_worth")) / np.maximum(total, 1)
    print(f"  worth margin at the end over the worth now: rollout {margin[take].mean():+.3f}, self-play {sp_margin[both].mean():+.3f}; their signs agree in {100 * np.mean(np.sign(margin[both]) == np.sign(sp_margin[both])):.1f}%; "
          f"worth now over the two sides' at the start: median {float(np.median(total[take] / np.maximum(np.exp2(ds.feature('g_start_strength_own_lg')[take] / 16) + np.exp2(ds.feature('g_start_strength_other_lg')[take] / 16), 1))):.2f}")
    searched = (ds.label("search_value") != ds.no_label) & both
    if searched.sum():
        depth = ds.label("search_depth")[searched]
        print(f"  search (the self-play's first decision), {int(searched.sum())} positions: depth {int(depth.min())}..{int(depth.max())} (mean {depth.mean():.2f}), {ds.label('search_nodes')[searched].mean():.0f} positions each; "
              f"its outcome agrees with the self-play's end in {100 * np.mean(np.sign(ds.outcome('search_value')[searched]) == np.sign(b[searched])):.1f}%, with the rollout's in {100 * np.mean(np.sign(ds.outcome('search_value')[searched]) == np.sign(a[searched])):.1f}%")
    for name in ("rollout_steps", "selfplay_steps"):
        v = ds.label(name)
        v = v[(v != ds.no_label) & take]
        print(f"  {name}: mean {v.mean():.1f}, median {int(np.median(v))}, 95% {int(np.percentile(v, 95))}, max {int(v.max())}")

    sample = np.concatenate([feats[: min(len(feats), 4096)] for feats, _ in ds._parts], axis=0)
    at = np.abs(sample).max(axis=0)
    head = [i for i, n in enumerate(ds.names) if n[0] in "gr"]
    cells = [i for i in range(ds.width) if i not in set(head)]
    print(f"  features over {len(sample)} sampled positions: global and rules columns {len(head)}, the largest |value| {int(at[head].max())} ({ds.names[head[int(at[head].argmax())]]}); "
          f"cell columns {len(cells)}, the largest |value| {int(at[cells].max())} ({ds.names[cells[int(at[cells].argmax())]]}); columns at i16's bound: {int((at >= 32767).sum())}")
    print("  a unit's numbers, the largest |value| in any cell (own and other): " + ", ".join(f"{what} ≤ {int(max(at[ds.col(f'{side}.front.c0.{what}')] for side in ('own', 'other')))}" for what in ("hp", "hp_max", "tactical_lg", "worth_lg", "stats_attack_blow", "stats_hits", "stats_magic_power", "stats_initiative", "power", "actions")))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=["stats"])
    parser.add_argument("folder")
    parser.add_argument("--split", default="all", choices=["train", "heldout", "all"])
    args = parser.parse_args()
    stats(args.folder, args.split)
    return 0


if __name__ == "__main__":
    sys.exit(main())
