"""The human-beats-Max gate: on the decisions where the player's hand and Max disagree, does the
net rank the human's move above Max's move?

Input: decisions.jsonl rows (battle, decision, max_move, agree_max, score_player, score_max,
player_act). `decision` is the 0-based ordinal of the player's hand decision in its battle, so the
sample is the decision-th source 0 (player_hand) row of that battle in the shard's meta order.
The battle id is the battles.jsonl `file` stem, and battle_row is that row's line number.

max_move maps to a legal entry (kind, cell, fighter) as in samples.rs:
- Act(fighter, Kind): kind code Melee 0, LongStrike 1, Shot 2, Strike 3, Curse 4, Heal 5,
  Bless 6, matched on (kind, fighter), since a legal act's fighter column is its target;
- Move(Slot): kind 7, cell row * 6 + col (Front 0, Back 1, Reserve 2), own block;
- Pass: kind 8.

Kept rows: install in the chosen split (test by default, or val) and agree_max false. Subsets by
the sign of score_player - score_max: human better, Max better, tie. For each: the count, and how
often the net's policy logit of the human label (the sample's label) is above Max's entry.
The value head is not reported: the sample is the position before the move, and the position
after Max's move is not in the samples.

Writes gate.json and gate.md next to the checkpoint. No install or battle ids in the output.
"""

import argparse
import collections
import json
import os
import re
import sys
import time

import numpy as np
import torch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import data  # noqa: E402
import train  # noqa: E402

DEFAULT_DECISIONS = "/mnt/ai_models/razdor-stats/battles/decisions-all/decisions-v2.jsonl"
KIND_CODES = {"Melee": 0, "LongStrike": 1, "Shot": 2, "Strike": 3, "Curse": 4, "Heal": 5, "Bless": 6}
KIND_MOVE = 7
KIND_PASS = 8
ROW_CODES = {"Front": 0, "Back": 1, "Reserve": 2}
COLS = 6
PAD = 255
ACT_RE = re.compile(r"^MaxMove\(Some\(Act\((\d+), (\w+)\)\)\)$")
MOVE_RE = re.compile(r"^MaxMove\(Some\(Move\(Slot \{ row: (\w+), col: (\d+) \}\)\)\)$")
PASS_RE = re.compile(r"^MaxMove\(Some\(Pass\)\)$")
PLAYER_ACT_RE = re.compile(r"ActWith \{ target: (\d+), kind: (\d+) \}")
PLAYER_MOVE_RE = re.compile(r"MoveActive \{ to: Slot \{ row: (\w+), col: (\d+) \} \}")


def parse_max_move(text):
    """(kind, cell, fighter) of a max_move string. cell and fighter are None where the form does
    not name them. Raises ValueError for MaxMove(None) and for any other form."""
    m = ACT_RE.match(text)
    if m:
        fighter, name = int(m.group(1)), m.group(2)
        if name not in KIND_CODES:
            raise ValueError("unknown act kind " + name)
        return KIND_CODES[name], None, fighter
    m = MOVE_RE.match(text)
    if m:
        row, col = m.group(1), int(m.group(2))
        if row not in ROW_CODES or col >= COLS:
            raise ValueError("bad slot in a move")
        return KIND_MOVE, ROW_CODES[row] * COLS + col, None
    if PASS_RE.match(text):
        return KIND_PASS, None, None
    raise ValueError("unparsed max_move")


def match_entry(legal, n_legal, parsed):
    """The index of the legal entry (kind, cell, fighter) matches, or -1. `legal` is the row's
    [64, 3] uint8 legal array."""
    kind, cell, fighter = parsed
    rows = legal[:n_legal]
    if kind == KIND_MOVE:
        mask = (rows[:, 0] == KIND_MOVE) & (rows[:, 1] == cell)
    elif kind == KIND_PASS:
        mask = rows[:, 0] == KIND_PASS
    else:
        mask = (rows[:, 0] == kind) & (rows[:, 2] == fighter)
    hits = np.flatnonzero(mask)
    return int(hits[0]) if len(hits) else -1


def player_act_key(text):
    """(form, (kind, cell, fighter)) of a player_act string, in match_entry's terms: ActWith
    {target, kind} is an act on that fighter, MoveActive {to} a move to that own cell, Pass the
    pass. None for anything else (or no text)."""
    text = text or ""
    m = PLAYER_ACT_RE.search(text)
    if m:
        return "act", (int(m.group(2)), None, int(m.group(1)))
    m = PLAYER_MOVE_RE.search(text)
    if m and m.group(1) in ROW_CODES and int(m.group(2)) < COLS:
        return "move", (KIND_MOVE, ROW_CODES[m.group(1)] * COLS + int(m.group(2)), None)
    if text.strip() == "Pass":
        return "pass", (KIND_PASS, None, None)
    return None


def entry_is(entry, key):
    """True when a legal entry (kind, cell, fighter) is the given key; None fields are not
    compared."""
    kind, cell, fighter = key
    return (int(entry[0]) == kind and (cell is None or int(entry[1]) == cell)
            and (fighter is None or int(entry[2]) == fighter))


class Join:
    """battle id -> (shard, battle_row), and the source-0 rows of each battle in meta order."""

    def __init__(self, root, shards):
        self.loc, ambiguous = {}, set()
        self.groups = []
        for sid, shard in enumerate(shards):
            d = os.path.join(root, shard)
            with open(os.path.join(d, "battles.jsonl"), encoding="utf-8") as f:
                for row, line in enumerate(l for l in f if l.strip()):
                    stem = os.path.splitext(os.path.basename(json.loads(line)["file"]))[0]
                    if stem in self.loc:
                        ambiguous.add(stem)
                    self.loc[stem] = (sid, row)
            meta = np.load(os.path.join(d, "meta.npy"))
            src0 = np.flatnonzero(meta[:, data.M_SOURCE] == 0)
            brs = meta[src0, data.M_ROW].astype(np.int64)
            order = np.argsort(brs, kind="stable")
            self.groups.append((brs[order], src0[order]))
        for stem in ambiguous:
            self.loc.pop(stem, None)

    def find(self, battle, decision):
        """(shard, local row) of the decision-th source 0 row of the battle, or None."""
        hit = self.loc.get(battle)
        if hit is None or decision < 0:
            return None
        sid, br = hit
        brs, rows = self.groups[sid]
        lo, hi = np.searchsorted(brs, [br, br + 1])
        if lo + decision >= hi:
            return None
        return sid, int(rows[lo + decision])


def subset_of(sp, sm):
    if sp > sm:
        return "human_better"
    if sp < sm:
        return "max_better"
    return "tie"


def load_decisions(path):
    with open(path, encoding="utf-8") as f:
        for line in f:
            if line.strip():
                yield json.loads(line)


def join_decisions(corpus, samples, decisions_path, index, split, only_disagree):
    """Joins the decisions of one split to the kept rows of `corpus` (see Join). Returns
    (counts, picked): picked is a list of (global row, decision record) for each joined decision,
    in file order. A decision whose battle's game the corpus does not keep is counted as
    not_in_games. Records with agree_max are counted as agree_max, and are skipped before the join
    when only_disagree is set (the gate); eval joins them too."""
    shards = sorted(d for d in os.listdir(samples) if os.path.isfile(os.path.join(samples, d, "feat.npy")))
    join = Join(samples, shards)
    want = data.SPLITS[split]
    # Global row of each kept (shard, local) position.
    keys = (corpus.shard.astype(np.int64) << 32) | corpus.local.astype(np.int64)
    key_order = np.argsort(keys)
    keys_sorted = keys[key_order]

    counts = collections.Counter()
    picked = []
    for rec in load_decisions(decisions_path):
        counts["decisions"] += 1
        battle = rec["battle"]
        hit = index.get(battle)
        if hit is None:
            counts["not_in_index"] += 1
            continue
        if data.split_of_bucket(hit[1]) != want:
            continue
        counts["in_split"] += 1
        if corpus.games is not None and hit[2] not in corpus.games:
            counts["not_in_games"] += 1
            continue
        if rec.get("agree_max"):
            counts["agree_max"] += 1
            if only_disagree:
                continue
        counts["kept"] += 1
        found = join.find(battle, int(rec["decision"]))
        if found is None:
            counts["join_miss"] += 1
            continue
        key = (found[0] << 32) | found[1]
        pos = np.searchsorted(keys_sorted, key)
        if pos >= len(keys_sorted) or keys_sorted[pos] != key:
            counts["join_miss"] += 1
            continue
        counts["joined"] += 1
        picked.append((int(key_order[pos]), rec))
    return counts, picked


def run_gate(args):
    device = train.pick_device(args.device)
    net, ck = train.load_checkpoint(args.ckpt, device)
    scale = ck["scale"].numpy()
    corpus = data.Corpus(args.samples, args.index, games=args.games)
    lay = corpus.layout
    if lay.fields != ck["fields"] or lay.glob_names != ck["glob_names"]:
        raise ValueError("the samples' schema differs from the checkpoint's")
    index = data.load_index(args.index)
    counts, picked = join_decisions(corpus, args.samples, args.decisions, index, args.split,
                                    only_disagree=True)

    rows = np.array([p[0] for p in picked], dtype=np.int64)
    feat_legal = corpus.fetch(rows)[1] if len(rows) else np.zeros((0, 64, 3), np.uint8)
    n_legal = corpus.meta[rows, data.M_NLEG] if len(rows) else np.zeros(0, np.int32)
    keep, max_idx, label = [], [], []
    for i, (row, rec) in enumerate(picked):
        try:
            parsed = parse_max_move(rec["max_move"])
        except ValueError:
            counts["max_unparsed"] += 1
            continue
        mi = match_entry(feat_legal[i], int(n_legal[i]), parsed)
        if mi < 0:
            counts["max_entry_miss"] += 1
            continue
        pa = player_act_key(rec.get("player_act"))
        lab = int(corpus.meta[row, data.M_LABEL])
        if pa is not None and 0 <= lab < int(n_legal[i]):
            # The sample's label entry should be the move the player actually made.
            counts["label_checked"] += 1
            counts["label_checked_" + pa[0]] += 1
            if entry_is(feat_legal[i][lab], pa[1]):
                counts["label_matches_player_act"] += 1
                counts["label_matches_" + pa[0]] += 1
        counts["entry_matched"] += 1
        keep.append(i)
        max_idx.append(mi)
        label.append(lab)

    # Policy logits of the human label and of Max's entry, batched.
    results = {"human_better": [], "max_better": [], "tie": []}
    t0 = time.time()
    sel = np.array(keep, dtype=np.int64)
    rows_k = rows[sel] if len(sel) else sel
    logit_lab = np.full(len(sel), np.nan)
    logit_max = np.full(len(sel), np.nan)
    with torch.no_grad():
        for s in range(0, len(sel), args.batch):
            chunk = rows_k[s:s + args.batch]
            b = train.to_device(corpus.batch(chunk, scale), device)
            _, logits = net(b["g"], b["u"], b["occ"], b["cell"], b["kind"], b["n_legal"], b["active"])
            lg = logits.cpu().numpy()
            for j in range(len(chunk)):
                k = s + j
                lab_i = label[k]
                if lab_i >= 0:
                    logit_lab[k] = lg[j, lab_i]
                logit_max[k] = lg[j, max_idx[k]]
    rate = round(len(sel) / max(time.time() - t0, 1e-9), 1)

    for k, i in enumerate(keep):
        rec = picked[i][1]
        sub = subset_of(rec["score_player"], rec["score_max"])
        results[sub].append((label[k], max_idx[k], logit_lab[k], logit_max[k]))

    subsets = {}
    for name, items in results.items():
        n = len(items)
        with_label = [r for r in items if r[0] >= 0]
        above = sum(1 for r in with_label if r[2] > r[3])
        same = sum(1 for r in with_label if r[0] == r[1])
        subsets[name] = {
            "count": n,
            "with_label": len(with_label),
            "human_label_above_max": above,
            "human_label_above_max_rate": round(above / len(with_label), 4) if with_label else None,
            "label_same_entry_as_max": same,
        }

    entries = counts["entry_matched"] + counts["max_entry_miss"] + counts["max_unparsed"]
    report = {
        "split": args.split,
        "checkpoint": os.path.basename(args.ckpt),
        "decisions_file": os.path.basename(args.decisions),
        "counts": dict(counts),
        "join_miss_rate": round(counts["join_miss"] / max(counts["kept"], 1), 6),
        "max_entry_miss_rate": round((counts["max_entry_miss"] + counts["max_unparsed"]) / max(entries, 1), 6),
        "label_matches_player_act_rate": round(counts["label_matches_player_act"] / max(counts["label_checked"], 1), 6),
        "subsets": subsets,
        "value_head": "not reported: the sample is the position before the move, and the position after Max's move is not in the samples",
        "policy_rows_per_s": rate,
    }
    out = args.out or os.path.dirname(os.path.abspath(args.ckpt))
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "gate.json"), "w", encoding="utf-8") as f:
        json.dump(report, f, indent=2)
    write_markdown(os.path.join(out, "gate.md"), report)
    return report


def write_markdown(path, rep):
    c = rep["counts"]
    lines = [
        f"# Gate: human vs Max on disagreements ({rep['split']})", "",
        f"Checkpoint `{rep['checkpoint']}`, decisions `{rep['decisions_file']}`.", "",
        "| step | count |", "|---|---|",
    ]
    for key in ("decisions", "not_in_index", "in_split", "not_in_games", "agree_max", "kept", "join_miss",
                "joined", "max_unparsed", "max_entry_miss", "entry_matched"):
        lines.append(f"| {key} | {c.get(key, 0)} |")
    lines += ["", f"Join miss rate: {rep['join_miss_rate']} (of the kept decisions).",
              f"Max entry miss rate: {rep['max_entry_miss_rate']}.",
              f"Label equals the player's act (where both parse): {rep['label_matches_player_act_rate']}.",
              "", "| subset | count | with label | human label above Max | rate | same entry |",
              "|---|---|---|---|---|---|"]
    for name, s in rep["subsets"].items():
        lines.append(f"| {name} | {s['count']} | {s['with_label']} | {s['human_label_above_max']} | "
                     f"{s['human_label_above_max_rate']} | {s['label_same_entry_as_max']} |")
    lines += ["", f"Value head: {rep['value_head']}.", f"Rows per second: {rep['policy_rows_per_s']}.", ""]
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--samples", required=True)
    ap.add_argument("--index", default=train.DEFAULT_INDEX)
    ap.add_argument("--decisions", default=DEFAULT_DECISIONS)
    ap.add_argument("--ckpt", required=True, help="best.pt from train.py")
    ap.add_argument("--split", default="test", choices=["val", "test"])
    ap.add_argument("--games", type=data.parse_games, default=data.parse_games(data.DEFAULT_GAMES),
                    help="comma list of the index's game names to keep")
    ap.add_argument("--out", default=None, help="output directory (default: the checkpoint's)")
    ap.add_argument("--batch", type=int, default=512)
    ap.add_argument("--device", default="cpu", help="cpu (default) or cuda")
    args = ap.parse_args(argv)
    rep = run_gate(args)
    print(json.dumps({"split": rep["split"], "counts": rep["counts"],
                      "join_miss_rate": rep["join_miss_rate"], "subsets": rep["subsets"],
                      "policy_rows_per_s": rep["policy_rows_per_s"]}), flush=True)


if __name__ == "__main__":
    main()
