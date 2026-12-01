"""Train one value net (plan M1, step B2) on split 0; early stopping on a validation slice of
split 0 (10% of its battles, by cluster). Split 1 is never read here.

    python3 -I tools/value-net/train.py --data <folder> --net S|R --hidden 32|64 --name S32 \
        --ckpt <dir> --logs <dir>

Writes `<ckpt>/<name>.pt` (the best epoch by validation loss) and `<ckpt>/norm.json` (the
shifts, per net name), and one line per epoch in `<logs>/train-<name>.log`.
"""

import argparse
import json
import os
import sys
import time

import numpy as np
import torch
from torch.nn import functional as F

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import data  # noqa: E402
from model import ValueNet  # noqa: E402


def losses(out, win, wmask, margin, mmask, rwin, rmask):
    """Masked sums: BCE(win) + 0.5 Huber(margin) + 0.25 BCE(rollout), each averaged over its own rows."""
    def mean_masked(v, m):
        return (v * m).sum() / m.sum().clamp(min=1.0)

    l_win = mean_masked(F.binary_cross_entropy_with_logits(out[:, 0], win, reduction="none"), wmask)
    l_m = mean_masked(F.smooth_l1_loss(out[:, 1], margin, reduction="none", beta=1.0), mmask)
    l_r = mean_masked(F.binary_cross_entropy_with_logits(out[:, 2], rwin, reduction="none"), rmask)
    return l_win + 0.5 * l_m + 0.25 * l_r, (l_win.item(), l_m.item(), l_r.item())


def batch_tensors(D, idx, dev, gdim, shift_g, shift_u):
    g = data.normalize(torch.from_numpy(D["G"][idx][:, :gdim]).to(dev), shift_g[:gdim])
    u = data.normalize(torch.from_numpy(D["U"][idx]).to(dev), shift_u)
    occ = torch.from_numpy(D["occ"][idx]).to(dev)
    t = {
        "win": torch.from_numpy((D["sp"][idx] > 0).astype(np.float32)).to(dev),
        "wmask": torch.from_numpy((D["sp"][idx] != 0).astype(np.float32)).to(dev),
        "margin": torch.from_numpy(D["margin"][idx]).to(dev),
        "mmask": torch.from_numpy(D["m_ok"][idx].astype(np.float32)).to(dev),
        "rwin": torch.from_numpy((D["ro"][idx] > 0).astype(np.float32)).to(dev),
        "rmask": torch.from_numpy(D["ro_ok"][idx].astype(np.float32)).to(dev),
    }
    return g, u, occ, t


def evaluate(model, D, idx, dev, gdim, shift_g, shift_u, bs=2048):
    """Mean loss and the win-agreement (sign of the win logit against the self-play outcome)."""
    model.eval()
    total, n, correct, cnt = 0.0, 0, 0, 0
    with torch.no_grad():
        for s in range(0, len(idx), bs):
            part = idx[s:s + bs]
            g, u, occ, t = batch_tensors(D, part, dev, gdim, shift_g, shift_u)
            out = model(g, u, occ)
            loss, _ = losses(out, t["win"], t["wmask"], t["margin"], t["mmask"], t["rwin"], t["rmask"])
            total += loss.item() * len(part)
            n += len(part)
            ok = t["wmask"] > 0
            correct += int(((out[:, 0] > 0).float() == t["win"])[ok].sum().item())
            cnt += int(ok.sum().item())
    model.train()
    return total / max(n, 1), correct / max(cnt, 1)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", required=True)
    ap.add_argument("--net", choices=["S", "R"], required=True)
    ap.add_argument("--hidden", type=int, required=True)
    ap.add_argument("--name", required=True)
    ap.add_argument("--ckpt", required=True)
    ap.add_argument("--logs", required=True)
    ap.add_argument("--epochs", type=int, default=40)
    ap.add_argument("--patience", type=int, default=8)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--batch", type=int, default=1024)
    ap.add_argument("--lr", type=float, default=2e-3)
    ap.add_argument("--wd", type=float, default=1e-4)
    ap.add_argument("--val-share", type=float, default=0.1)
    ap.add_argument("--threads", type=int, default=4)
    ap.add_argument("--max-train", type=int, default=1000000,
                    help="at most this many train positions (drawn at random, seed 0)")
    args = ap.parse_args()
    torch.set_num_threads(min(4, args.threads))
    torch.manual_seed(args.seed)
    dev = torch.device("cuda" if torch.cuda.is_available() else "cpu")
    os.makedirs(args.ckpt, exist_ok=True)
    os.makedirs(args.logs, exist_ok=True)
    log = open(os.path.join(args.logs, f"train-{args.name}.log"), "w", encoding="utf-8")

    def say(msg):
        print(msg, flush=True)
        log.write(msg + "\n")
        log.flush()

    t0 = time.time()
    rows = data.select_rows(args.data, 0, args.max_train)
    D = data.load(args.data, rollout_extra=args.net == "R", rows=rows)
    gdim = D["G"].shape[1]
    shift_g = torch.from_numpy(D["shift_G"]).to(dev)
    shift_u = torch.from_numpy(D["shift_U"]).to(dev)
    train0 = D["split"] == 0
    clusters = np.unique(D["cluster"][train0])
    rng = np.random.default_rng(args.seed)
    val_c = rng.choice(clusters, size=max(1, int(round(args.val_share * len(clusters)))), replace=False)
    is_val = train0 & np.isin(D["cluster"], val_c)
    tr_idx = np.flatnonzero(train0 & ~is_val & (D["sp"] != 0))
    va_idx = np.flatnonzero(is_val & (D["sp"] != 0))
    say(f"{args.name}: {args.net} hidden {args.hidden} gdim {gdim} data {args.data}: positions {D['records']} of {D['records_total']}, "
        f"train {len(tr_idx)} (battles {len(np.unique(D['cluster'][tr_idx]))}), val {len(va_idx)} "
        f"(battles {len(val_c)}), split 1 not read; load {time.time() - t0:.1f} s on {dev}")

    model = ValueNet(args.hidden, gdim, fields=D["U"].shape[2]).to(dev)
    say(f"weights {model.weights()}")
    opt = torch.optim.AdamW(model.parameters(), lr=args.lr, weight_decay=args.wd)
    steps_per_epoch = max(1, (len(tr_idx) + args.batch - 1) // args.batch)
    sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, T_max=args.epochs * steps_per_epoch)
    best = (float("inf"), -1, 0.0)
    best_state = None
    bad = 0
    for ep in range(1, args.epochs + 1):
        te = time.time()
        perm = rng.permutation(tr_idx)
        run = 0.0
        for s in range(0, len(perm), args.batch):
            part = perm[s:s + args.batch]
            g, u, occ, t = batch_tensors(D, part, dev, gdim, shift_g, shift_u)
            out = model(g, u, occ)
            loss, _ = losses(out, t["win"], t["wmask"], t["margin"], t["mmask"], t["rwin"], t["rmask"])
            opt.zero_grad()
            loss.backward()
            opt.step()
            sched.step()
            run += loss.item() * len(part)
        vloss, vacc = evaluate(model, D, va_idx, dev, gdim, shift_g, shift_u)
        say(f"epoch {ep:3d} train {run / len(perm):.4f} val {vloss:.4f} val_acc {vacc * 100:.2f}% ({time.time() - te:.1f} s)")
        if vloss < best[0] - 1e-5:
            best = (vloss, ep, vacc)
            best_state = {k: v.detach().cpu().clone() for k, v in model.state_dict().items()}
            bad = 0
        else:
            bad += 1
            if bad >= args.patience:
                say(f"early stop at epoch {ep} (best {best[1]})")
                break
    model.load_state_dict(best_state)
    torch.save({
        "state": best_state, "net": args.net, "hidden": args.hidden, "gdim": gdim,
        "fields": D["U"].shape[2], "name": args.name, "epoch": best[1], "val_loss": best[0],
        "val_acc": best[2], "weights": model.weights(), "data": os.path.abspath(args.data),
        "shift_G": D["shift_G"].tolist(), "shift_U": D["shift_U"].tolist(),
    }, os.path.join(args.ckpt, f"{args.name}.pt"))
    norm_path = os.path.join(args.ckpt, "norm.json")
    norm = {}
    if os.path.exists(norm_path):
        with open(norm_path, encoding="utf-8") as f:
            norm = json.load(f)
    norm[args.name] = {"shift_G": D["shift_G"].tolist(), "shift_U": D["shift_U"].tolist()}
    with open(norm_path, "w", encoding="utf-8") as f:
        json.dump(norm, f)
    say(f"best epoch {best[1]}: val loss {best[0]:.4f}, val_acc {best[2] * 100:.2f}%; weights {model.weights()}; "
        f"total {time.time() - t0:.1f} s")
    log.close()


if __name__ == "__main__":
    main()
