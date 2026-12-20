"""Evaluate a battle-net checkpoint on one split (default test) and write report.json and report.md.

Value (win logit as a probability): Brier, log loss, ECE (10 equal-width bins), AUC, overall and
per mover side and on the positions of battles the enemy won (side == enemy and the mover won,
or side == player and the mover lost). Baselines: a constant (the train split's mover win rate)
and a logistic regression on the worth/size/side columns, fitted on train.
Recalibration: a logistic map of the win logit per mover side (a * logit + b), fitted on the
validation split by maximum likelihood on the raw win labels, and applied to the evaluated split.
It is reported next to the uncalibrated probabilities.
Policy: on source 0 with label >= 0, top-1 and top-3, overall and for winners (outcome 1); and
the original AI's agreement (orig == label) on the same rows, with the net's top-1 on
those rows for comparison.
Joined decisions: the rows of decisions-v2 (gate.join_decisions, the same join as gate.py) on the
split, with label >= 0 and orig >= 0: the net's top-1, the original AI's agreement and Max's
agreement (the decision's agree_max) on those same rows.
The value probabilities are calibrated to the class-balanced loss of train.py, so ECE and the
log loss measure that target, not the raw win rate.
"""

import argparse
import json
import os
import re
import sys
import time

import numpy as np
import torch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import data  # noqa: E402
import gate  # noqa: E402
import train  # noqa: E402

LR_NAME = re.compile(r"worth|hp|count")
LR_FIT_ROWS = 200000


def auc(p, y):
    """Mann-Whitney AUC with average ranks for ties; None if one class is missing."""
    pos = y == 1
    n1 = int(pos.sum())
    n0 = len(y) - n1
    if n1 == 0 or n0 == 0:
        return None
    order = np.argsort(p, kind="mergesort")
    _, inv, counts = np.unique(p[order], return_inverse=True, return_counts=True)
    cum = np.cumsum(counts)
    avg = (cum - counts + 1 + cum) / 2.0
    ranks = np.empty(len(p))
    ranks[order] = avg[inv]
    return float((ranks[pos].sum() - n1 * (n1 + 1) / 2.0) / (n1 * n0))


def value_metrics(p, y):
    n = len(y)
    if n == 0:
        return {"n": 0}
    p = np.clip(p, 1e-7, 1 - 1e-7)
    bins = np.minimum((p * 10).astype(np.int64), 9)
    ece = 0.0
    for k in range(10):
        m = bins == k
        if m.any():
            ece += m.sum() / n * abs(p[m].mean() - y[m].mean())
    return {
        "n": int(n),
        "win_rate": float(y.mean()),
        "mean_p": float(p.mean()),
        "brier": float(np.mean((p - y) ** 2)),
        "log_loss": float(-np.mean(y * np.log(p) + (1 - y) * np.log(1 - p))),
        "ece": float(ece),
        "auc": auc(p, y),
    }


def subsets(side, outcome):
    """Named boolean masks over the value rows."""
    enemy_won = (side == 1) == (outcome == 1)
    return {"all": np.ones(len(side), dtype=bool), "mover_player": side == 0,
            "mover_enemy": side == 1, "enemy_won": enemy_won}


def score_subsets(p, y, masks):
    return {name: value_metrics(p[m], y[m]) for name, m in masks.items()}


def logistic_fit(x, y):
    """L2-regularised logistic regression by LBFGS on float64 columns; returns (w, b)."""
    xt = torch.from_numpy(x)
    yt = torch.from_numpy(y)
    w = torch.zeros(x.shape[1], dtype=torch.float64, requires_grad=True)
    b = torch.zeros(1, dtype=torch.float64, requires_grad=True)
    opt = torch.optim.LBFGS([w, b], lr=1.0, max_iter=200, line_search_fn="strong_wolfe")

    def closure():
        opt.zero_grad()
        loss = torch.nn.functional.binary_cross_entropy_with_logits(xt @ w + b, yt)
        loss = loss + 1e-4 * (w * w).sum()
        loss.backward()
        return loss

    opt.step(closure)
    return w.detach().numpy(), b.detach().numpy()


def lr_columns(raw, lay, side):
    """The worth/size/hp globals (by name) plus the mover side indicator."""
    cols = [i for i, n in enumerate(lay.glob_names) if LR_NAME.search(n)]
    x = raw[:, lay.glob[cols]].astype(np.float64)
    return np.column_stack([x, side.astype(np.float64)]), [lay.glob_names[i] for i in cols]


def recalibrate_fit(z, y, side):
    """Per mover side, the logistic map (a, b) of the win logit z fitted on the rows of that side.
    A side with no rows, or with one class only, keeps the identity (1, 0)."""
    params = {}
    for sd in (0, 1):
        m = side == sd
        if m.sum() == 0 or len(np.unique(y[m])) < 2:
            params[sd] = (1.0, 0.0)
            continue
        x = np.ascontiguousarray(z[m][:, None].astype(np.float64))
        w, b = logistic_fit(x, np.ascontiguousarray(y[m].astype(np.float64)))
        params[sd] = (float(w[0]), float(b[0]))
    return params


def recalibrate_apply(z, side, params):
    """Probabilities of the per-side logistic map of the logits z."""
    a = np.where(side == 0, params[0][0], params[1][0])
    b = np.where(side == 0, params[0][1], params[1][1])
    return 1.0 / (1.0 + np.exp(-(a * z + b)))


def predict(net, corpus, rows, scale, device, batch):
    """Value probabilities, win logits and policy results per row of `rows` (in order). Policy
    results are -1 where the row is not a policy row (source 0 with label >= 0)."""
    n = len(rows)
    p = np.empty(n, dtype=np.float64)
    z = np.empty(n, dtype=np.float64)
    top1 = np.full(n, -1, dtype=np.int64)
    top3 = np.full(n, -1, dtype=np.int64)
    with torch.no_grad():
        for chunk in data.iterate(rows, batch):
            # iterate sorts each chunk, so map the chunk back to its place in `rows`.
            idx = np.searchsorted(rows, chunk)
            b = train.to_device(corpus.batch(chunk, scale), device)
            value, logits = net(b["g"], b["u"], b["occ"], b["cell"], b["kind"], b["n_legal"], b["active"])
            z[idx] = value.double().cpu().numpy()
            p[idx] = torch.sigmoid(value).cpu().numpy()
            k3 = torch.topk(logits, 3, dim=1).indices
            label = b["label"]
            pol = ((b["source"] == 0) & (label >= 0)).cpu().numpy()
            t1 = (k3[:, 0] == label).cpu().numpy()
            t3 = (k3 == label.unsqueeze(1)).any(dim=1).cpu().numpy()
            top1[idx] = np.where(pol, t1, -1)
            top3[idx] = np.where(pol, t3, -1)
    return p, z, top1, top3


def fmt(x):
    return "n/a" if x is None else f"{x:.4f}"


def write_markdown(path, rep):
    lines = [f"# Battle net evaluation: {rep['split']} split", "",
             f"Checkpoint: `{rep['checkpoint']}` (epoch {rep['epoch']}), "
             f"rows {rep['rows']}, parameters {rep['parameters']}.", "",
             "## Value", "", "| set | model n | brier | log loss | ECE | AUC | constant brier | logistic brier | logistic AUC |",
             "|---|---|---|---|---|---|---|---|---|"]
    for name, m in rep["value"]["model"].items():
        c = rep["value"]["baseline_constant"][name]
        lg = rep["value"]["baseline_logistic"][name]
        lines.append(f"| {name} | {m['n']} | {fmt(m.get('brier'))} | {fmt(m.get('log_loss'))} | "
                     f"{fmt(m.get('ece'))} | {fmt(m.get('auc'))} | {fmt(c.get('brier'))} | "
                     f"{fmt(lg.get('brier'))} | {fmt(lg.get('auc'))} |")
    lines += ["", "## Policy (source 0, label >= 0)", "",
              "| set | n | top-1 | top-3 |", "|---|---|---|---|"]
    for name, m in rep["policy"].items():
        if name.startswith("ai_") or name == "joined":
            continue
        lines.append(f"| {name} | {m['n']} | {fmt(m['top1'])} | {fmt(m['top3'])} |")
    j = rep["policy"]["joined"]
    lines += ["", "## Joined decisions (decisions-v2, same rows for all three)", "",
              "| decisions joined | rows (label and AI move present) | net top-1 | AI agreement | Max agreement |",
              "|---|---|---|---|---|",
              f"| {j['decisions']} | {j['n']} | {fmt(j['net_top1'])} | {fmt(j['ai_agreement'])} | "
              f"{fmt(j['max_agreement'])} |"]
    lines += ["", "## Value after per-side recalibration (fitted on val)", "",
              "| set | brier | ECE | AUC | brier before | ECE before |", "|---|---|---|---|---|---|"]
    for name, m in rep["value"]["recalibrated"].items():
        b = rep["value"]["model"][name]
        lines.append(f"| {name} | {fmt(m.get('brier'))} | {fmt(m.get('ece'))} | {fmt(m.get('auc'))} | "
                     f"{fmt(b.get('brier'))} | {fmt(b.get('ece'))} |")
    lines += ["", "## Original AI baseline (rows with orig >= 0)", "",
              "| set | n | AI agreement | net top-1 on the same rows |", "|---|---|---|---|"]
    for name in ("ai_all", "ai_winners"):
        m = rep["policy"][name]
        lines.append(f"| {name[3:]} | {m['n']} | {fmt(m['ai_agreement'])} | {fmt(m['top1'])} |")
    lines += ["", "The value probabilities are calibrated to the class-balanced training loss, so the "
              "ECE and the log loss measure that target rather than the raw win rate.", ""]
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines))


def main(argv=None):
    ap = argparse.ArgumentParser(description="Evaluate a battle-net checkpoint.")
    ap.add_argument("--samples", required=True)
    ap.add_argument("--index", default=train.DEFAULT_INDEX)
    ap.add_argument("--ckpt", required=True, help="best.pt from train.py")
    ap.add_argument("--split", default="test", choices=["train", "val", "test"])
    ap.add_argument("--out", default=None, help="report directory (default: the checkpoint's)")
    ap.add_argument("--batch", type=int, default=1024)
    ap.add_argument("--games", type=data.parse_games, default=data.parse_games(data.DEFAULT_GAMES),
                    help="comma list of the index's game names to keep")
    ap.add_argument("--decisions", default=gate.DEFAULT_DECISIONS,
                    help="decisions-v2.jsonl, joined for Max's agreement")
    ap.add_argument("--device", default="cuda", help="cuda (falls back to cpu if absent) or cpu")
    args = ap.parse_args(argv)

    device = train.pick_device(args.device)
    net, ck = train.load_checkpoint(args.ckpt, device)
    scale = ck["scale"].numpy()
    corpus = data.Corpus(args.samples, args.index, games=args.games)
    lay = corpus.layout
    if lay.fields != ck["fields"] or lay.glob_names != ck["glob_names"]:
        raise ValueError("the samples' schema differs from the checkpoint's")
    class_w = ck["class_w"]
    train_rows = corpus.rows("train")
    rows = corpus.rows(args.split)
    if len(rows) == 0:
        raise ValueError("no rows in the " + args.split + " split")

    # Value and policy predictions of the net.
    t0 = time.time()
    p, z, top1, top3 = predict(net, corpus, rows, scale, device, args.batch)
    predict_rate = round(len(rows) / max(time.time() - t0, 1e-9), 1)
    meta = corpus.meta[rows]
    # The recalibration is fitted on the validation split and applied to the evaluated one.
    val_rows = corpus.rows("val")
    _, z_val, _, _ = predict(net, corpus, val_rows, scale, device, args.batch)
    val_side = corpus.meta[val_rows, data.M_SIDE].astype(np.int64)
    val_y = corpus.meta[val_rows, data.M_OUTCOME].astype(np.float64)
    recal = recalibrate_fit(z_val, val_y, val_side)
    side = meta[:, data.M_SIDE].astype(np.int64)
    outcome = meta[:, data.M_OUTCOME].astype(np.int64)
    y = outcome.astype(np.float64)
    label = meta[:, data.M_LABEL].astype(np.int64)
    orig = meta[:, data.M_ORIG].astype(np.int64)
    source = meta[:, data.M_SOURCE].astype(np.int64)
    masks = subsets(side, outcome)

    # Baselines fitted on train.
    tr_side = corpus.meta[train_rows, data.M_SIDE].astype(np.int64)
    tr_out = corpus.meta[train_rows, data.M_OUTCOME].astype(np.float64)
    const_p = float(tr_out.mean())
    constant = score_subsets(np.full(len(y), const_p), y, masks)
    p_cal = recalibrate_apply(z, side, recal)
    recalibrated = score_subsets(p_cal, y, masks)

    fit_rows = train_rows
    if len(fit_rows) > LR_FIT_ROWS:
        fit_rows = np.sort(np.random.default_rng(0).choice(fit_rows, LR_FIT_ROWS, replace=False))
    raw_fit, _ = corpus.fetch(fit_rows)
    x_fit, lr_names = lr_columns(raw_fit, lay, corpus.meta[fit_rows, data.M_SIDE])
    mu, sd = x_fit.mean(axis=0), x_fit.std(axis=0) + 1e-9
    w, b = logistic_fit((x_fit - mu) / sd, corpus.meta[fit_rows, data.M_OUTCOME].astype(np.float64))
    raw_te, _ = corpus.fetch(rows)
    x_te, _ = lr_columns(raw_te, lay, side)
    p_lr = 1.0 / (1.0 + np.exp(-(((x_te - mu) / sd) @ w + b[0])))
    logistic = score_subsets(p_lr, y, masks)

    # Policy.
    pol = source == 0
    pol = pol & (label >= 0)
    pol_t1 = top1[pol].astype(bool)
    pol_t3 = top3[pol].astype(bool)
    pol_win = outcome[pol] == 1
    ai_rows = pol & (orig >= 0)
    ai_agree = (orig == label)
    ai_t1 = top1[ai_rows].astype(bool)
    ai_win = outcome[ai_rows] == 1
    ai_ok = ai_agree[ai_rows]

    def rate(x):
        return float(x.mean()) if len(x) else None

    policy = {
        "all": {"n": int(pol.sum()), "top1": rate(pol_t1), "top3": rate(pol_t3)},
        "winners": {"n": int(pol_win.sum()), "top1": rate(pol_t1[pol_win]), "top3": rate(pol_t3[pol_win])},
        "ai_all": {"n": int(ai_rows.sum()), "top1": rate(ai_t1), "ai_agreement": rate(ai_ok)},
        "ai_winners": {"n": int(ai_win.sum()), "top1": rate(ai_t1[ai_win]),
                       "ai_agreement": rate(ai_ok[ai_win])},
    }

    # Max's agreement with the human on the joined decisions of the split (gate's join).
    dec_index = data.load_index(args.index)
    join_counts, picked = gate.join_decisions(corpus, args.samples, args.decisions, dec_index,
                                              args.split, only_disagree=False)
    jrows = np.array([r for r, _ in picked], dtype=np.int64)
    jmax = np.array([bool(rec.get("agree_max")) for _, rec in picked], dtype=bool)
    if len(jrows):
        jpos = np.searchsorted(rows, jrows)
        if not np.array_equal(rows[jpos], jrows):
            raise ValueError("a joined decision is outside the split")
        jl, jo, jt1 = label[jpos], orig[jpos], top1[jpos]
        jsel = (jl >= 0) & (jo >= 0)
    else:
        jl = jo = jt1 = np.zeros(0, dtype=np.int64)
        jmax = np.zeros(0, dtype=bool)
        jsel = np.zeros(0, dtype=bool)
    policy["joined"] = {
        "decisions": int(len(picked)), "n": int(jsel.sum()),
        "net_top1": rate(jt1[jsel] == 1), "ai_agreement": rate(jo[jsel] == jl[jsel]),
        "max_agreement": rate(jmax[jsel]),
        "join": dict(join_counts),
    }

    rep = {
        "split": args.split,
        "checkpoint": os.path.basename(args.ckpt),
        "epoch": int(ck["epoch"]),
        "parameters": int(net.n_params()),
        "rows": int(len(rows)),
        "value": {"model": score_subsets(p, y, masks), "baseline_constant": constant,
                  "baseline_logistic": logistic, "recalibrated": recalibrated,
                  "recalibration": {("mover_player" if sd == 0 else "mover_enemy"):
                                    {"a": a, "b": b} for sd, (a, b) in recal.items()},
                  "recalibration_val_rows": int(len(val_rows)),
                  "constant_p": const_p, "logistic_columns": lr_names,
                  "logistic_fit_rows": int(len(fit_rows))},
        "policy": policy,
        "class_weights": class_w,
    }
    out = args.out or os.path.dirname(os.path.abspath(args.ckpt))
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "report.json"), "w", encoding="utf-8") as f:
        json.dump(rep, f, indent=2)
    write_markdown(os.path.join(out, "report.md"), rep)
    print(json.dumps({"split": args.split, "rows": rep["rows"],
                      "model_brier_all": rep["value"]["model"]["all"].get("brier"),
                      "policy_top1": policy["all"]["top1"],
                      "predict_rows_per_s": predict_rate}), flush=True)


if __name__ == "__main__":
    main()
