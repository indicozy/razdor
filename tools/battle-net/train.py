"""Train the battle net on the samples.

Value: BCE on the win logit over all positions, weighted so that wins and losses weigh the same
within each mover side. With --value-per-battle (the default) each value sample is also
weighted by 1 / (its battle's kept positions), so a long battle does not outweigh a short one; the
class weights are fitted on those weights, so the side balance still holds. Policy: CE over the
legal entries where label >= 0; source 0 (the player's hand) at weight 1, times --winner-boost when
the mover won; sources 2 and 3 (enemy AI) at --ai-weight; source 1 is off. Every training weight is
also multiplied by the per-install cap weight (the value per-battle weight is not, it is its own).
Early stopping on the validation loss (class-balanced value BCE + unboosted policy CE on source
0): training stops after --patience epochs in which none of the three checkpoints improved.
Writes best.pt (lowest validation loss), best_value.pt (lowest validation value BCE),
best_policy.pt (lowest validation policy CE), last.pt, config.json and log.jsonl into --out.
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
    p.add_argument("--games", type=data.parse_games, default=data.parse_games(data.DEFAULT_GAMES),
                   help="comma list of the index's game names to keep")
    p.add_argument("--value-per-battle", action=argparse.BooleanOptionalAction, default=True,
                   help="weight each value sample by 1 / (positions of its battle)")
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
    p.add_argument("--resident", action=argparse.BooleanOptionalAction, default=None,
                   help="keep the train and val rows on the device and build batches there "
                        "(default: on when the device is cuda)")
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


class ResidentStore:
    """The model columns (int16), legal kind/cell (uint8), meta (int32), install weights and
    per-battle value factors of the given global rows, held on `device`. batch(rows) builds the same tensors as
    Corpus.batch(rows, scale) with torch ops; rows are global row indices."""

    def __init__(self, corpus, rows, scale, device, chunk=50000):
        lay = corpus.layout
        self.gdim, self.unit = lay.gdim, lay.unit
        self.occ, self.active = lay.occ, lay.active
        self.device = device
        rows = np.sort(np.asarray(rows, dtype=np.int64))
        n = len(rows)
        self.pos = torch.full((len(corpus.meta),), -1, dtype=torch.long)
        self.pos[torch.from_numpy(rows)] = torch.arange(n)
        self.pos = self.pos.to(device)
        width = len(lay.model_cols)
        self.x = torch.empty((n, width), dtype=torch.int16, device=device)
        self.legal = torch.empty((n, data.LEGAL_MAX, 2), dtype=torch.uint8, device=device)
        for a in range(0, n, chunk):
            part = rows[a:a + chunk]
            raw, legal = corpus.fetch(part)
            self.x[a:a + len(part)].copy_(torch.from_numpy(
                np.ascontiguousarray(raw[:, lay.model_cols])), non_blocking=False)
            self.legal[a:a + len(part)].copy_(torch.from_numpy(
                np.ascontiguousarray(legal[:, :, :2])), non_blocking=False)
        m = corpus.meta[rows]
        self.meta = torch.from_numpy(np.ascontiguousarray(m)).to(device)
        self.weight = torch.from_numpy(corpus.weight[rows]).to(device)
        self.bw = torch.from_numpy(corpus.battle_w[rows]).to(device)
        self.scale = torch.from_numpy(np.asarray(scale, dtype=np.float32)).to(device)
        self.n = n

    def batch(self, rows):
        """The batch tensors of the given global rows (on the device, in the order given)."""
        idx = self.pos[torch.as_tensor(np.asarray(rows, dtype=np.int64), device=self.device)]
        raw = self.x[idx]
        gdim, unit = self.gdim, self.unit
        g = torch.clamp(raw[:, :gdim].float() / self.scale[:gdim], -1.0, 1.0)
        u_raw = raw[:, gdim:].reshape(-1, data.CELLS, unit)
        u_scale = self.scale[gdim:].reshape(data.CELLS, unit)
        u = torch.clamp(u_raw.float() / u_scale, -1.0, 1.0)
        occ = u_raw[:, :, self.occ] != 0
        legal = self.legal[idx]
        cell = legal[:, :, 1].long()
        cell = torch.where(cell < data.CELLS, cell, torch.full_like(cell, -1))
        kind = legal[:, :, 0].long()
        kind = torch.where(kind <= data.KIND_MAX, kind, torch.zeros_like(kind))
        mask = (u_raw[:, :data.SIDE_CELLS, self.active] != 0).int()
        first = torch.argmax(mask, dim=1)
        active = torch.where(mask.any(dim=1), first, torch.full_like(first, -1))
        m = self.meta[idx].long()
        return {
            "g": g, "u": u, "occ": occ, "cell": cell, "kind": kind, "active": active,
            "n_legal": m[:, data.M_NLEG], "label": m[:, data.M_LABEL],
            "source": m[:, data.M_SOURCE], "side": m[:, data.M_SIDE],
            "outcome": m[:, data.M_OUTCOME].float(), "orig": m[:, data.M_ORIG],
            "weight": self.weight[idx], "bw": self.bw[idx],
        }


def losses(value, logits, b, class_w, ai_weight, winner_boost):
    """(value loss, policy loss) as weighted means. `b` is a device batch."""
    install = b["weight"]
    outcome, side, src = b["outcome"], b["side"], b["source"]
    wv = install * b["bw"] * class_w[side, outcome.long()]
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


def validate(net, get_batch, rows, class_w, batch):
    """Class-balanced value BCE (weighted by the per-battle factor) + unboosted policy CE on
    source 0 (unweighted by installs). get_batch(chunk) gives the device batch of global rows
    `chunk`; class_w is on the device."""
    net.eval()
    sv, swv, sp, npol = 0.0, 0.0, 0.0, 0
    with torch.no_grad():
        for chunk in data.iterate(rows, batch):
            b = get_batch(chunk)
            value, logits = net(b["g"], b["u"], b["occ"], b["cell"], b["kind"], b["n_legal"], b["active"])
            wv = b["bw"] * class_w[b["side"], b["outcome"].long()]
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


def save_checkpoint(path, net, scale, layout, class_w, args, epoch, val_loss, selected="loss"):
    """`val_loss` is the validation metric named by `selected` (loss, value or policy)."""
    torch.save({
        "state": net.state_dict(), "config": net.cfg,
        "scale": torch.from_numpy(scale), "fields": layout.fields,
        "glob_names": layout.glob_names, "class_w": np.asarray(class_w).tolist(),
        "epoch": epoch, "val_loss": val_loss, "selected": selected, "args": vars(args),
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

    corpus = data.Corpus(args.samples, args.index, install_cap=args.install_cap,
                         games=args.games, value_per_battle=args.value_per_battle)
    print("loaded:", json.dumps(corpus.stats), flush=True)
    train_rows = corpus.rows("train")
    if args.max_train_rows and len(train_rows) > args.max_train_rows:
        train_rows = np.sort(rng.choice(train_rows, args.max_train_rows, replace=False))
    val_rows = corpus.rows("val")
    if len(train_rows) == 0 or len(val_rows) == 0:
        raise ValueError(f"empty split: train {len(train_rows)}, val {len(val_rows)}")

    lay = corpus.layout
    scale = data.fit_scale(corpus, train_rows, seed=args.seed)
    class_w_np = data.side_class_weights(corpus, train_rows)
    # The device copy is what losses() and validate() index; the numpy copy is for saving.
    class_w = torch.from_numpy(class_w_np).to(device)
    net = model.BattleNet(lay.unit, lay.gdim, hidden=args.hidden, glob_out=args.glob_out,
                          mix=args.mix, kind_dim=args.kind_dim,
                          policy_hidden=args.policy_hidden).to(device)
    n_params = net.n_params()
    print(f"parameters {n_params}, train {len(train_rows)}, val {len(val_rows)}, device {device}",
          flush=True)
    with open(os.path.join(args.out, "config.json"), "w", encoding="utf-8") as f:
        json.dump({"args": vars(args), "net": net.cfg, "parameters": n_params,
                   "stats": corpus.stats}, f, indent=2)

    resident = device.type == "cuda" if args.resident is None else args.resident
    if resident:
        store = ResidentStore(corpus, np.union1d(train_rows, val_rows), scale, device)
        print(f"resident rows {store.n}, device bytes {store.x.numel() * 2}", flush=True)

        def get_batch(chunk):
            return store.batch(chunk)
    else:
        def get_batch(chunk):
            return to_device(corpus.batch(chunk, scale), device)

    opt = torch.optim.AdamW(net.parameters(), lr=args.lr, weight_decay=args.weight_decay)
    scaler = torch.amp.GradScaler(device.type, enabled=use_amp)
    # The best value of each checkpoint's metric so far, and the epochs without any gain.
    best = {"loss": float("inf"), "value": float("inf"), "policy": float("inf")}
    best_epoch = {"loss": 0, "value": 0, "policy": 0}
    bad = 0
    log_path = os.path.join(args.out, "log.jsonl")
    with open(log_path, "w", encoding="utf-8") as log:
        for epoch in range(1, args.epochs + 1):
            t0 = time.time()
            total, steps, seen = 0.0, 0, 0
            for chunk in data.iterate(train_rows, args.batch, rng):
                b = get_batch(chunk)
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
            val = validate(net, get_batch, val_rows, class_w, args.batch)
            rec = {"epoch": epoch, "train_loss": total / max(steps, 1), **val,
                   "train_rows": seen, "train_rows_per_s": round(seen / max(train_s, 1e-9), 1),
                   "seconds": round(time.time() - t0, 1), "resident": resident}
            if device.type == "cuda":
                rec["peak_vram_mb"] = round(torch.cuda.max_memory_allocated(device) / 2**20, 1)
            log.write(json.dumps(rec) + "\n")
            log.flush()
            print(json.dumps(rec), flush=True)
            improved = False
            for name, metric in (("loss", val["val_loss"]), ("value", val["val_value_bce"]),
                                 ("policy", val["val_policy_ce"])):
                if metric < best[name] - 1e-4:
                    best[name], best_epoch[name] = metric, epoch
                    improved = True
                    fname = "best.pt" if name == "loss" else f"best_{name}.pt"
                    save_checkpoint(os.path.join(args.out, fname), net, scale, lay, class_w_np,
                                    args, epoch, metric, selected=name)
            bad = 0 if improved else bad + 1
            save_checkpoint(os.path.join(args.out, "last.pt"), net, scale, lay, class_w_np,
                            args, epoch, val["val_loss"])
            if bad >= args.patience:
                print(f"early stop after epoch {epoch}", flush=True)
                break
    print("done; best epochs " + json.dumps(best_epoch) + "; best val loss "
          + f"{best['loss']:.5f}; checkpoints in {args.out}", flush=True)


if __name__ == "__main__":
    main()
