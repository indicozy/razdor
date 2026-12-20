"""Train the battle net on the samples.

Value: BCE on the win logit over all positions, weighted so that wins and losses weigh the same
within each mover side. Policy: CE over the legal entries where label >= 0; source 0 (the
player's hand) at weight 1, times --winner-boost when the mover won; sources 2 and 3 (enemy AI)
at --ai-weight; source 1 is off. Every weight is also multiplied by the per-install cap weight.
Early stopping on the validation loss (class-balanced value BCE + unboosted policy CE on source
0). Writes best.pt, last.pt, config.json and log.jsonl into --out.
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
import model  # noqa: E402

DEFAULT_INDEX = "/mnt/ai_models/razdor-battles/index.jsonl"


def parse_args(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--samples", required=True, help="samples root (shard directories inside)")
    p.add_argument("--index", default=DEFAULT_INDEX, help="battle index (index.jsonl)")
    p.add_argument("--out", required=True, help="directory for checkpoints and logs")
    p.add_argument("--epochs", type=int, default=20)
    p.add_argument("--batch", type=int, default=512)
    p.add_argument("--lr", type=float, default=2e-3)
    p.add_argument("--weight-decay", type=float, default=1e-4)
    p.add_argument("--hidden", type=int, default=model.DEFAULTS["hidden"])
    p.add_argument("--glob-out", type=int, default=model.DEFAULTS["glob_out"])
    p.add_argument("--mix", type=int, default=model.DEFAULTS["mix"])
    p.add_argument("--kind-dim", type=int, default=model.DEFAULTS["kind_dim"])
    p.add_argument("--policy-hidden", type=int, default=model.DEFAULTS["policy_hidden"])
    p.add_argument("--install-cap", type=int, default=5000,
                   help="positions per install counted at most this many (0 = no cap)")
    p.add_argument("--winner-boost", type=float, default=2.0)
    p.add_argument("--ai-weight", type=float, default=0.2)
    p.add_argument("--policy-weight", type=float, default=1.0)
    p.add_argument("--patience", type=int, default=4, help="epochs without a val gain")
    p.add_argument("--max-train-rows", type=int, default=0, help="0 = all train rows")
    p.add_argument("--seed", type=int, default=0)
    p.add_argument("--device", default="cuda", help="cuda (falls back to cpu if absent) or cpu")
    p.add_argument("--no-amp", action="store_true", help="no mixed precision on cuda")
    return p.parse_args(argv)


def pick_device(name):
    if name == "cuda" and not torch.cuda.is_available():
        print("CUDA is not available: using the CPU", flush=True)
        return torch.device("cpu")
    return torch.device(name)


def to_device(batch, device):
    out = {}
    for k, v in batch.items():
        t = torch.from_numpy(v)
        out[k] = t.to(device, non_blocking=True)
    return out


def losses(value, logits, b, class_w, ai_weight, winner_boost, use_install_weight=True):
    """(value loss, policy loss) as weighted means. `b` is a device batch."""
    install = b["weight"] if use_install_weight else torch.ones_like(b["weight"])
    outcome, side, src = b["outcome"], b["side"], b["source"]
    wv = install * class_w[side, outcome.long()]
    bce = F.binary_cross_entropy_with_logits(value, outcome, reduction="none")
    value_loss = (wv * bce).sum() / wv.sum().clamp_min(1e-8)

    base = torch.where(src == 0, torch.ones_like(outcome),
                       torch.where((src == 2) | (src == 3),
                                   torch.full_like(outcome, ai_weight),
                                   torch.zeros_like(outcome)))
    boost = torch.where((src == 0) & (outcome > 0.5), torch.full_like(outcome, winner_boost),
                        torch.ones_like(outcome))
    labelled = (b["label"] >= 0).float()
    wp = install * base * boost * labelled
    ce = F.cross_entropy(logits, b["label"].clamp(min=0), reduction="none")
    policy_loss = (wp * ce).sum() / wp.sum().clamp_min(1e-8)
    return value_loss, policy_loss


def validate(net, corpus, rows, scale, class_w, device, batch):
    """Class-balanced value BCE + unboosted policy CE on source 0 (unweighted by installs)."""
    net.eval()
    sv, swv, sp, npol = 0.0, 0.0, 0.0, 0
    with torch.no_grad():
        for chunk in data.iterate(rows, batch):
            b = to_device(corpus.batch(chunk, scale), device)
            value, logits = net(b["g"], b["u"], b["occ"], b["cell"], b["kind"], b["n_legal"], b["active"])
            wv = class_w[b["side"], b["outcome"].long()]
            bce = F.binary_cross_entropy_with_logits(value, b["outcome"], reduction="none")
            sv += float((wv * bce).sum())
            swv += float(wv.sum())
            m = (b["source"] == 0) & (b["label"] >= 0)
            ce = F.cross_entropy(logits, b["label"].clamp(min=0), reduction="none")
            sp += float((ce * m.float()).sum())
            npol += int(m.sum())
    net.train()
    value_bce = sv / max(swv, 1e-8)
    policy_ce = sp / max(npol, 1)
    return {"val_loss": value_bce + policy_ce, "val_value_bce": value_bce, "val_policy_ce": policy_ce}


def save_checkpoint(path, net, scale, layout, class_w, args, epoch, val_loss):
    torch.save({
        "state": net.state_dict(), "config": net.cfg,
        "scale": torch.from_numpy(scale), "fields": layout.fields,
        "glob_names": layout.glob_names, "class_w": class_w.tolist(),
        "epoch": epoch, "val_loss": val_loss, "args": vars(args),
    }, path)


def load_checkpoint(path, device):
    """(net in eval mode, checkpoint dict)."""
    ck = torch.load(path, map_location="cpu", weights_only=True)
    net = model.BattleNet(**ck["config"])
    net.load_state_dict(ck["state"])
    net.to(device).eval()
    return net, ck


def main(argv=None):
    args = parse_args(argv)
    torch.manual_seed(args.seed)
    rng = np.random.default_rng(args.seed)
    device = pick_device(args.device)
    use_amp = device.type == "cuda" and not args.no_amp
    os.makedirs(args.out, exist_ok=True)

    corpus = data.Corpus(args.samples, args.index, install_cap=args.install_cap)
    print("loaded:", json.dumps(corpus.stats), flush=True)
    train_rows = corpus.rows("train")
    if args.max_train_rows and len(train_rows) > args.max_train_rows:
        train_rows = np.sort(rng.choice(train_rows, args.max_train_rows, replace=False))
    val_rows = corpus.rows("val")
    if len(train_rows) == 0 or len(val_rows) == 0:
        raise ValueError(f"empty split: train {len(train_rows)}, val {len(val_rows)}")

    lay = corpus.layout
    scale = data.fit_scale(corpus, train_rows, seed=args.seed)
    class_w = torch.from_numpy(data.side_class_weights(corpus, train_rows))
    net = model.BattleNet(lay.unit, lay.gdim, hidden=args.hidden, glob_out=args.glob_out,
                          mix=args.mix, kind_dim=args.kind_dim,
                          policy_hidden=args.policy_hidden).to(device)
    n_params = net.n_params()
    print(f"parameters {n_params}, train {len(train_rows)}, val {len(val_rows)}, device {device}",
          flush=True)
    with open(os.path.join(args.out, "config.json"), "w", encoding="utf-8") as f:
        json.dump({"args": vars(args), "net": net.cfg, "parameters": n_params,
                   "stats": corpus.stats}, f, indent=2)

    opt = torch.optim.AdamW(net.parameters(), lr=args.lr, weight_decay=args.weight_decay)
    scaler = torch.amp.GradScaler(device.type, enabled=use_amp)
    best, bad = float("inf"), 0
    log_path = os.path.join(args.out, "log.jsonl")
    with open(log_path, "w", encoding="utf-8") as log:
        for epoch in range(1, args.epochs + 1):
            t0 = time.time()
            total, steps, seen = 0.0, 0, 0
            for chunk in data.iterate(train_rows, args.batch, rng):
                b = to_device(corpus.batch(chunk, scale), device)
                with torch.autocast(device_type=device.type, dtype=torch.float16, enabled=use_amp):
                    value, logits = net(b["g"], b["u"], b["occ"], b["cell"], b["kind"], b["n_legal"], b["active"])
                v_loss, p_loss = losses(value, logits, b, class_w, args.ai_weight, args.winner_boost)
                loss = v_loss + args.policy_weight * p_loss
                opt.zero_grad(set_to_none=True)
                scaler.scale(loss).backward()
                scaler.step(opt)
                scaler.update()
                total += float(loss.detach())
                steps += 1
                seen += len(chunk)
            train_s = time.time() - t0
            val = validate(net, corpus, val_rows, scale, class_w, device, args.batch)
            rec = {"epoch": epoch, "train_loss": total / max(steps, 1), **val,
                   "train_rows": seen, "train_rows_per_s": round(seen / max(train_s, 1e-9), 1),
                   "seconds": round(time.time() - t0, 1)}
            log.write(json.dumps(rec) + "\n")
            log.flush()
            print(json.dumps(rec), flush=True)
            if val["val_loss"] < best - 1e-4:
                best, bad = val["val_loss"], 0
                save_checkpoint(os.path.join(args.out, "best.pt"), net, scale, lay, class_w.numpy(),
                                args, epoch, best)
            else:
                bad += 1
            save_checkpoint(os.path.join(args.out, "last.pt"), net, scale, lay, class_w.numpy(),
                            args, epoch, val["val_loss"])
            if bad >= args.patience:
                print(f"early stop after epoch {epoch}; best val loss {best:.5f}", flush=True)
                break
    print(f"done; best val loss {best:.5f}; checkpoint {os.path.join(args.out, 'best.pt')}",
          flush=True)


if __name__ == "__main__":
    main()
