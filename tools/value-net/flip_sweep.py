#!/usr/bin/env python3
"""Flip sweep (v1): the rollout verdict, flipped to the net's verdict when the net disagrees
with it at confidence >= t.

The threshold t is chosen on split-0 validation rows (the same battles train.py holds out,
seed 1, 10% of battles). Each net is then scored once on split 1 (sp != 0), with a paired
battle bootstrap of rule minus rollout. The report goes to --out (markdown).

Rule: net sign = +1 if the win logit z >= 0 else -1; conf = max(p, 1 - p), p = sigmoid(z).
rule = net sign where net sign != rollout sign and conf >= t, else the rollout sign.
A rollout with no end (sign 0) disagrees with any net verdict.
"""
import argparse
import json
import os
import sys

import numpy as np
import torch

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import dataset  # noqa: E402
import data  # noqa: E402
import eval as ev  # noqa: E402

LAB = "/mnt/ai_models/razdor-scratch/value-net"
T_GRID = [round(0.50 + 0.01 * i, 2) for i in range(50)] + [0.995, 0.999]


def cluster_ids(ds, rows):
    """Battle ids as load() makes them: np.unique over (install, set, battle) of `rows`."""
    col = lambda n: np.asarray(ds.meta[:, ds.meta_names.index(n)])  # noqa: E731
    trip = np.stack([col("install")[rows], col("set").astype(np.int16)[rows].astype(np.int64),
                     col("battle")[rows]], axis=1)
    uniq, inv = np.unique(trip, axis=0, return_inverse=True)
    return uniq, inv.reshape(-1)


def rule_verdict(z, r, t):
    net = np.where(z >= 0, 1, -1)
    conf = 1.0 / (1.0 + np.exp(-np.abs(z)))  # = max(p, 1 - p), stable for large |z|
    flip = (net != r) & (conf >= t)
    return np.where(flip, net, r), flip


def sweep(z, r, sp):
    base = 100.0 * np.mean(r == sp)
    out = []
    for t in T_GRID:
        rule, flip = rule_verdict(z, r, t)
        ok = rule == sp
        out.append({"t": t, "flips": int(flip.sum()), "right": int((flip & ok).sum()),
                    "wrong": int((flip & ~ok).sum()), "agree": 100.0 * ok.mean(),
                    "gain": 100.0 * ok.mean() - base})
    return base, out


def choose(rows):
    best = max(r["gain"] for r in rows)
    # Ties go to the larger t (fewer flips).
    return max(r["t"] for r in rows if r["gain"] >= best - 1e-12)


def paired_ci(d, cl, reps=2000, seed=0):
    """95% interval of the mean of d (rule correct minus rollout correct), resampling battles."""
    uc, inv = np.unique(cl, return_inverse=True)
    s = np.bincount(inv, weights=d, minlength=len(uc))
    c = np.bincount(inv, minlength=len(uc)).astype(np.float64)
    idx = np.random.default_rng(seed).integers(0, len(uc), size=(reps, len(uc)))
    stat = s[idx].sum(1) / c[idx].sum(1)
    return tuple(100.0 * np.percentile(stat, [2.5, 97.5]))


def val_rows(folder, ds):
    """The validation rows of train.py: battles drawn with seed 1 from the 1M split-0 sample."""
    rows = data.select_rows(folder, 0, 1000000)
    _, cl = cluster_ids(ds, rows)
    clusters = np.unique(cl)
    n_val = max(1, int(round(0.1 * len(clusters))))
    val_c = np.random.default_rng(1).choice(clusters, size=n_val, replace=False)
    sp = ds.outcome("selfplay_eval")[rows]
    keep = np.isin(cl, val_c) & (sp != 0)
    return rows[keep], n_val


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", default=f"{LAB}/data/v1")
    ap.add_argument("--ckpt", default=f"{LAB}/ckpt/v1")
    ap.add_argument("--names", nargs="+", default=["S32", "S64"])
    ap.add_argument("--out", default=f"{LAB}/logs/flip-v1.md")
    ap.add_argument("--reps", type=int, default=2000)
    args = ap.parse_args()
    torch.set_num_threads(4)
    dev = torch.device("cpu")  # as eval.py: predict() builds the shift tensors on CPU
    ds = dataset.Dataset(args.data)
    cks = {nm: torch.load(os.path.join(args.ckpt, f"{nm}.pt"), weights_only=True) for nm in args.names}
    for nm, ck in cks.items():
        if ck["net"] != "S":
            raise SystemExit(f"{nm}: this script expects the S (no rollout input) nets, got {ck['net']}")

    # Validation: reproduce the train.py split and check the checkpoints' val accuracy.
    vrows, n_val = val_rows(args.data, ds)
    Dv = data.load(args.data, rollout_extra=False, rows=vrows)
    nv = len(vrows)
    vbattles = len(np.unique(Dv["cluster"]))
    lines = [f"# Flip sweep v1 ({os.path.basename(args.data.rstrip('/'))})", "",
             "## Reproduction", "",
             f"Validation rows: {nv} in {vbattles} battles (chosen battles: {n_val}); "
             "train.py logged 101902 positions in 409 battles.", ""]
    if nv != 101902 or n_val != 409:
        lines.append("MISMATCH: the validation split differs from the logged one.")
    for nm, ck in cks.items():
        z = ev.predict(Dv, nm, ck, dev, np.arange(nv))[:, 0]
        acc = 100.0 * np.mean((z > 0) == (Dv["sp"] > 0))
        lines.append(f"- {nm}: val accuracy {acc:.4f}% (checkpoint {100 * ck['val_acc']:.4f}%, "
                     f"diff {acc - 100 * ck['val_acc']:+.4f} pp)")
    lines.append("")
    print("\n".join(lines), flush=True)

    # 1. Validation sweep.
    lines += ["## 1. Validation sweep (split 0 val rows)", ""]
    chosen = {}
    for nm, ck in cks.items():
        z = ev.predict(Dv, nm, ck, dev, np.arange(nv))[:, 0]
        base, rows = sweep(z, Dv["ro"], Dv["sp"])
        t = choose(rows)
        chosen[nm] = t
        lines += [f"### {nm}", "", f"Rollout agreement {base:.2f}%. Chosen t = {t:.3f} "
                  f"(gain {[r['gain'] for r in rows if r['t'] == t][0]:+.2f} pp).", "",
                  "| t | flips | right | wrong | agreement % | gain pp |", "|---|---|---|---|---|---|"]
        lines += [f"| {r['t']:.3f} | {r['flips']} | {r['right']} | {r['wrong']} | {r['agree']:.2f} | "
                  f"{r['gain']:+.2f} |" for r in rows]
        lines.append("")
    del Dv

    # 2. Split 1, scored once.
    rows1 = data.select_rows(args.data, 1)
    D1 = data.load(args.data, rollout_extra=False, rows=rows1)
    _, cl1 = cluster_ids(ds, rows1)
    idx = np.flatnonzero(D1["sp"] != 0)
    sp, r, cl = D1["sp"][idx], D1["ro"][idx], cl1[idx]
    lines += ["## 2. Split 1, scored once", "",
              f"Scored rows (sp != 0): {len(idx)} in {len(np.unique(cl))} battles; "
              f"paired battle bootstrap, {args.reps} reps, seed 0.", ""]
    for nm, ck in cks.items():
        t = chosen[nm]
        z = ev.predict(D1, nm, ck, dev, idx)[:, 0]
        rule, flip = rule_verdict(z, r, t)
        ok_rule, ok_ro = rule == sp, r == sp
        d = ok_rule.astype(np.float64) - ok_ro
        lo, hi = paired_ci(d, cl, args.reps)
        lines += [f"### {nm} (t = {t:.3f})", "",
                  f"- Rollout agreement {100 * ok_ro.mean():.2f}%, rule agreement {100 * ok_rule.mean():.2f}%",
                  f"- Rule minus rollout: {100 * d.mean():+.2f} pp, 95% interval [{lo:+.2f}, {hi:+.2f}] pp",
                  f"- Flips: {int(flip.sum())}, right {int((flip & ok_rule).sum())}, "
                  f"wrong {int((flip & ~ok_rule).sum())}, of which on rollout-no-end rows (sign 0): "
                  f"{int((flip & (r == 0)).sum())}", ""]

    # 3. Rollout disagreements on split 1.
    wrong = r != sp
    wb = cl[wrong]
    uc, counts = np.unique(wb, return_counts=True)
    order = np.argsort(-counts, kind="stable")
    top = order[:10]
    uniq, _ = cluster_ids(ds, rows1)
    inst_names = [i["name"] for i in json.load(open(os.path.join(args.data, "manifest.json")))["installs"]]
    lines += ["## 3. Rollout disagreements on split 1", "",
              f"Rollout-wrong positions (ro != sp, sp != 0): {int(wrong.sum())} in {len(uc)} battles.",
              f"Top-10 battles hold {100 * counts[top].sum() / max(1, wrong.sum()):.2f}% of them.", "",
              "| # | install | set | battle | positions | share % |", "|---|---|---|---|---|---|"]
    for k, j in enumerate(top, 1):
        inst, sidx, bid = uniq[uc[j]]
        lines.append(f"| {k} | {inst_names[int(inst)]} | {ds.sets[int(sidx)]} | {int(bid)} | "
                     f"{int(counts[j])} | {100 * counts[j] / wrong.sum():.2f} |")
    lines.append("")
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w") as f:
        f.write("\n".join(lines) + "\n")
    print(f"wrote {args.out}", flush=True)


if __name__ == "__main__":
    main()
