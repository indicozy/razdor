"""Measure the value nets on the held-out split (plan M1, step B3): split 1 only, and its
random custom battles subset. Compares the nets with the rollout and the search value, prints
the table and writes it as markdown.

    python3 -I tools/value-net/eval.py --data <folder> --ckpt <dir> --names S32 S64 R --out <md>

Agreement = the score's win/loss against the self-play outcome, over the held-out positions
where the self-play has an end (a rollout or search with no end counts as a disagreement). The
95% interval resamples battles (clusters) 1000 times. The gate is in `gate()`.
"""

import argparse
import json
import os
import sys

import numpy as np
import torch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import data  # noqa: E402
import train  # noqa: E402
from model import ValueNet  # noqa: E402

B = 1000
RANDOM_SET = "random custom battles"


def cluster_ci(correct, cluster, seed=0):
    """A 95% interval of the mean of `correct`, resampling clusters (battles)."""
    uc, inv = np.unique(cluster, return_inverse=True)
    s = np.bincount(inv, weights=correct.astype(np.float64), minlength=len(uc))
    c = np.bincount(inv, minlength=len(uc)).astype(np.float64)
    if len(uc) < 2:
        return (float("nan"), float("nan"))
    idx = np.random.default_rng(seed).integers(0, len(uc), size=(B, len(uc)))
    acc = s[idx].sum(1) / c[idx].sum(1)
    return tuple(np.percentile(acc, [2.5, 97.5]))


def auc(p, y):
    """Mann-Whitney AUC of score p for the positive rows y (ties broken by order)."""
    pos, neg = y > 0, y <= 0
    npos, nneg = int(pos.sum()), int(neg.sum())
    if npos == 0 or nneg == 0:
        return float("nan")
    order = np.argsort(p, kind="mergesort")
    ranks = np.empty(len(p))
    ranks[order] = np.arange(1, len(p) + 1)
    return (ranks[pos].sum() - npos * (npos + 1) / 2) / (npos * nneg)


def logloss(p, y):
    p = np.clip(p, 1e-7, 1 - 1e-7)
    return float(-np.mean(y * np.log(p) + (1 - y) * np.log(1 - p)))


def predict(D, name, ck, dev, rows):
    """The net's win logit, margin and rollout logit on `rows` (int indices)."""
    gdim, hidden = ck["gdim"], ck["hidden"]
    model = ValueNet(hidden, gdim, fields=ck["fields"])
    model.load_state_dict(ck["state"])
    model.eval()
    shift_g = torch.tensor(ck["shift_G"], dtype=torch.int64)
    shift_u = torch.tensor(ck["shift_U"], dtype=torch.int64)
    out = []
    with torch.no_grad():
        for s in range(0, len(rows), 2048):
            part = rows[s:s + 2048]
            g, u, occ, _ = train.batch_tensors(D, part, dev, gdim, shift_g, shift_u)
            out.append(model(g, u, occ).cpu().numpy())
    return np.concatenate(out, axis=0)


def table_rows(D, sel, nets):
    """Metric rows for one subset `sel` (bool over positions). Returns (rows, extras)."""
    sp = D["sp"][sel]
    y = (sp > 0).astype(np.float64)
    cl = D["cluster"][sel]
    rows = []
    results = {}

    def add(name, correct, p=None, mpred=None):
        lo, hi = cluster_ci(correct, cl)
        r = {"method": name, "n": int(len(correct)), "agree": 100 * correct.mean(), "lo": 100 * lo, "hi": 100 * hi}
        if p is not None:
            r.update(auc=auc(p, y), brier=float(np.mean((p - y) ** 2)), logloss=logloss(p, y))
        else:
            # A hard 0/1 predictor: its Brier score is 1 - agreement.
            r.update(brier=float(1 - correct.mean()), hard=True)
        mm = D["m_ok"][sel] & D["ro_ok"][sel]
        if mpred is not None:
            r["margin_mae"] = float(np.mean(np.abs(np.clip(mpred, -1, 1) - D["margin"][sel])[mm]))
            r["margin_n"] = int(mm.sum())
        rows.append(r)
        results[name] = r

    ro = D["ro"][sel]
    add("rollout", (ro == sp), mpred=D["ro_margin"][sel])
    add("search_value", (D["se"][sel] == sp))
    return rows, results, sel


def fmt(r):
    if "auc" in r:
        extra = f"AUC {r['auc']:.4f} | Brier {r['brier']:.4f} | logloss {r['logloss']:.4f}"
    elif r.get("hard"):
        extra = f"AUC - | Brier {r['brier']:.4f} (hard 0/1 = 1 - agreement) | logloss -"
    else:
        extra = "AUC - | Brier - | logloss -"
    mae = f"{r['margin_mae']:.4f}" if "margin_mae" in r else "-"
    return f"| {r['method']} | {r['n']} | {r['agree']:.2f}% [{r['lo']:.2f}, {r['hi']:.2f}] | {extra} | {mae} |"


def gate(res, names):
    """Plan B3: S passes if its agreement ≥ the rollout's − 1.0 point on both sets; R passes if
    ≥ the rollout's + 1.0 point on both sets and its interval is above the rollout's on the full set."""
    lines, verdict = [], None
    for nm in names:
        if nm.startswith("S"):
            ok = all(res[s][nm]["agree"] >= res[s]["rollout"]["agree"] - 1.0 for s in res)
            lines.append(f"- {nm} (replace): {'PASS' if ok else 'fail'}")
            if ok and verdict is None:
                verdict = f"S ({nm}) passes: M2 uses it (variant replace)"
        else:
            full = res["full"][nm]
            ok = all(res[s][nm]["agree"] >= res[s]["rollout"]["agree"] + 1.0 for s in res)
            ok = ok and full["lo"] > res["full"]["rollout"]["hi"]
            lines.append(f"- {nm} (correct): {'PASS' if ok else 'fail'}")
            if ok and verdict is None:
                verdict = f"R ({nm}) passes: M2 uses it (variant correct)"
    if verdict is None:
        verdict = "M1 FAILS: stop, recommendation candidate A (max:600:lost); do not start M2"
    return lines, verdict


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", required=True)
    ap.add_argument("--ckpt", required=True)
    ap.add_argument("--names", nargs="+", required=True)
    ap.add_argument("--out", required=True)
    args = ap.parse_args()
    torch.set_num_threads(4)
    dev = torch.device("cpu")
    D = data.load(args.data, rollout_extra=True, rows=data.select_rows(args.data, 1))
    rand = D["set_names"].index(RANDOM_SET)
    held = (D["split"] == 1) & (D["sp"] != 0)
    subsets = {"full": held, "random": held & (D["set"] == rand)}
    cks = {nm: torch.load(os.path.join(args.ckpt, f"{nm}.pt"), weights_only=True) for nm in args.names}
    lines = [f"# M1 measurement (B3) on {os.path.basename(args.data.rstrip('/'))}", "",
             f"Held-out split 1: {int(held.sum())} positions with a self-play end, in {len(np.unique(D['cluster'][held]))} battles; "
             f"held-out random custom battles: {int(subsets['random'].sum())} positions in "
             f"{len(np.unique(D['cluster'][subsets['random']]))} battles (few battles: the intervals there are wide). "
             "The rollout and search rows are the baselines.", ""]
    res = {}
    for label, sel in subsets.items():
        rows, results, _ = table_rows(D, sel, args.names)
        for nm in args.names:
            rows_idx = np.flatnonzero(sel)
            pred = predict(D, nm, cks[nm], dev, rows_idx)
            z, m, _ = pred[:, 0], pred[:, 1], pred[:, 2]
            p = 1 / (1 + np.exp(-z))
            win_ok = ((z > 0) == (D["sp"][sel] > 0))
            r = {"method": nm, "n": int(sel.sum()), "agree": 100 * win_ok.mean(),
                 "lo": 100 * cluster_ci(win_ok, D["cluster"][sel])[0], "hi": 100 * cluster_ci(win_ok, D["cluster"][sel])[1],
                 "auc": auc(p, (D["sp"][sel] > 0).astype(np.float64)),
                 "brier": float(np.mean((p - (D["sp"][sel] > 0)) ** 2)),
                 "logloss": logloss(p, (D["sp"][sel] > 0).astype(np.float64))}
            mm = D["m_ok"][sel] & D["ro_ok"][sel]
            r["margin_mae"] = float(np.mean(np.abs(np.clip(m, -1, 1) - D["margin"][sel])[mm]))
            r["margin_n"] = int(mm.sum())
            rows.append(r)
            results[nm] = r
        res[label] = results
        lines += [f"## {label}", "", "| score | n | agreement with self-play [95% battle bootstrap] | AUC | Brier | log-loss | margin MAE |",
                  "|---|---|---|---|---|---|---|"]
        lines += [fmt(r) for r in rows] + [""]
        mm0 = D["m_ok"][sel] & D["ro_ok"][sel]
        lines += [f"Margin MAE of predicting 0 on the same {int(mm0.sum())} positions: "
                  f"{float(np.mean(np.abs(D['margin'][sel])[mm0])):.4f} (the margin rows above must beat it).", ""]
        if label == "full":
            diff = sel & (D["ro"] != D["sp"])
            lines += [f"Rollout disagrees with self-play on {int(diff.sum())} held-out positions; the nets on those:"]
            d_rows = np.flatnonzero(diff)
            for nm in args.names:
                z = predict(D, nm, cks[nm], dev, d_rows)[:, 0]
                lines.append(f"- {nm}: {100 * np.mean((z > 0) == (D['sp'][d_rows] > 0)):.2f}% agree with self-play")
            lines += [""]
            for nm in args.names:
                pz = predict(D, nm, cks[nm], dev, np.flatnonzero(sel))[:, 0]
                p = 1 / (1 + np.exp(-pz))
                edges = np.minimum((p * 10).astype(int), 9)
                lines += [f"Calibration {nm} (full held-out): bin | n | mean p | observed win rate"]
                for b in range(10):
                    k = edges == b
                    if k.any():
                        lines.append(f"- {b / 10:.1f}-{(b + 1) / 10:.1f}: {int(k.sum())} | {p[k].mean():.3f} | {(D['sp'][sel][k] > 0).mean():.3f}")
                lines += [""]
    glines, verdict = gate(res, args.names)
    lines += ["## Gate (plan B3)", ""] + glines + ["", f"Verdict: {verdict}", ""]
    text = "\n".join(lines)
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as f:
        f.write(text)
    print(text)


if __name__ == "__main__":
    main()
