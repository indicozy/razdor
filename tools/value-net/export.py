"""Export a trained value net to integers (plan B4): the weights file `<name>.vnet` that
`src/rules/battle/max_ai/value/net.rs` loads, and `<name>.ref`, held-out positions with the
integer outputs computed here by the same arithmetic (the Rust test must match them exactly).

Integer arithmetic (int64 everywhere; no floats on the eval path):
- Input: a raw column x (i16) with its shift s gives q = clamp(x >> s, -127, 127). The float
  net reads q / 127; that /127 is folded into the weights of the layers that read the inputs.
- Activations: fixed point with ACT = 14 fraction bits, clipped ReLU into 0..2^14.
- Layer: weights i16 = round(w * 2^F), F the largest with max|w| * 2^F <= 32767; the bias is
  i64 at the accumulator's scale; the output is clamp(rshift(acc, sh), 0, 2^14) with
  rshift(a, s) = (a + 2^(s-1)) >> s (a left shift for s <= 0) and sh = F + in_frac - 14.
- Pooling: a side's sum over its 18 cells, >> 3 (the float net's /8), clamped to 0..2^14.
- Head: the win logit and the margin at 16 fraction bits, not clipped.

Usage:
  python3 -I tools/value-net/export.py --data <folder> --ckpt <name>.pt --out <ckpt dir> [--refs 200]
"""

import argparse
import json
import os
import struct
import sys

import numpy as np
import torch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import data  # noqa: E402
import dataset  # noqa: E402
from model import GLOB_OUT, MIX, ROWS, SIDE_CELLS, UNIT_FIELDS, ValueNet  # noqa: E402

ACT = 14
OUT = 16
ONE = 1 << ACT
W_MAX = 32767
CLIP = 127
CELLS = 2 * SIDE_CELLS
N_OUT = 2
N_ROLL = 4
MAGIC = b"RZVN1\0\0\0"
REF_MAGIC = b"RZVNREF1"


def rshift(a, s):
    """Round-half-up shift right by s; a left shift when s <= 0 (the same in Rust)."""
    a = np.asarray(a, dtype=np.int64)
    if s > 0:
        return (a + (np.int64(1) << np.int64(s - 1))) >> np.int64(s)
    return a << np.int64(-s)


def quantise(w, in_frac=0):
    """(i16 weights, F): the largest F (at most 24) with max|w| * 2^F <= 32767."""
    m = float(np.max(np.abs(w)))
    f = 0
    while m > 0 and f < 24 and m * 2.0 ** (f + 1) <= W_MAX:
        f += 1
    wq = np.round(w * 2.0 ** f)
    assert np.abs(wq).max() <= W_MAX, "a weight does not fit i16"
    return wq.astype(np.int16), f


def quantise_bias(b, f, in_frac):
    return np.round(np.asarray(b, dtype=np.float64) * 2.0 ** (f + in_frac)).astype(np.int64)


def quantise_net(sd, hidden, gdim, fields, shift_g, shift_u):
    """All the integer parameters of a trained net (`sd`: its float state dict, as numpy)."""
    w1, b1 = sd["phi.weight"], sd["phi.bias"]
    wu = w1[:, :fields] / CLIP
    # The row one-hot enters with value 1 (not /127): fold it into the cells' row biases.
    rows_b = np.stack([b1 + w1[:, fields + r] for r in range(ROWS)])
    wphi, fphi = quantise(wu)
    bphi = quantise_bias(rows_b, fphi, 0)
    wg, fg = quantise(sd["glob.weight"] / CLIP)
    bg = quantise_bias(sd["glob.bias"], fg, 0)
    wm, fm = quantise(sd["mix.weight"])
    bm = quantise_bias(sd["mix.bias"], fm, ACT)
    wh, fh = quantise(sd["head.weight"][:N_OUT])
    bh = quantise_bias(sd["head.bias"][:N_OUT], fh, ACT)
    shifts = {
        "phi": fphi - ACT, "glob": fg - ACT, "mix": fm, "head": fh + ACT - OUT,
    }
    return {
        "hidden": hidden, "gdim": gdim, "fields": fields, "shift_g": np.asarray(shift_g, dtype=np.int64),
        "shift_u": np.asarray(shift_u, dtype=np.int64), "wphi": wphi, "bphi": bphi, "wg": wg, "bg": bg,
        "wm": wm, "bm": bm, "wh": wh, "bh": bh, "sh": shifts, "F": {"phi": fphi, "glob": fg, "mix": fm, "head": fh},
    }


def infer(q, g, u, listed):
    """The integer net on a batch: g [n, gdim] raw globals (rollout inputs included for R),
    u [n, 36, fields] raw cells. Returns [n, 2] int64: the win logit and the margin at 16 bits."""
    qg = np.clip(np.asarray(g, dtype=np.int64) >> q["shift_g"], -CLIP, CLIP)
    qu = np.clip(np.asarray(u, dtype=np.int64) >> q["shift_u"], -CLIP, CLIP)
    occ = np.asarray(u, dtype=np.int64)[:, :, listed] != 0
    rows_b = q["bphi"][(np.arange(CELLS) // 6) % 3]  # [36, hidden]: the cell's row bias
    h = np.clip(rshift(qu @ q["wphi"].astype(np.int64).T + rows_b[None], q["sh"]["phi"]), 0, ONE)
    h = h * occ[:, :, None]
    own = np.clip(h[:, :SIDE_CELLS].sum(axis=1) >> 3, 0, ONE)
    other = np.clip(h[:, SIDE_CELLS:].sum(axis=1) >> 3, 0, ONE)
    gl = np.clip(rshift(qg @ q["wg"].astype(np.int64).T + q["bg"], q["sh"]["glob"]), 0, ONE)
    z0 = np.concatenate([own, other, gl], axis=1)
    z = np.clip(rshift(z0 @ q["wm"].astype(np.int64).T + q["bm"], q["sh"]["mix"]), 0, ONE)
    return rshift(z @ q["wh"].astype(np.int64).T + q["bh"], q["sh"]["head"])


def write_vnet(path, q, kind, n_base, listed, n_glob):
    """The weights file (little endian, see net.rs `Net::load`)."""
    hidden = q["hidden"]
    out = [MAGIC]
    out.append(struct.pack("<12I", kind, n_base, n_glob, UNIT_FIELDS, CELLS, listed, hidden,
                           GLOB_OUT, MIX, N_OUT, ACT, OUT))
    out.append(struct.pack("<4i", q["sh"]["phi"], q["sh"]["glob"], q["sh"]["mix"], q["sh"]["head"]))
    out.append(np.asarray(q["shift_g"], dtype=np.uint8).tobytes())
    out.append(np.asarray(q["shift_u"], dtype=np.uint8).reshape(-1).tobytes())
    for arr, dt in ((q["wphi"], "<i2"), (q["bphi"], "<i8"), (q["wg"], "<i2"), (q["bg"], "<i8"),
                    (q["wm"], "<i2"), (q["bm"], "<i8"), (q["wh"], "<i2"), (q["bh"], "<i8")):
        out.append(np.ascontiguousarray(arr).astype(dt).tobytes())
    with open(path, "wb") as f:
        f.write(b"".join(out))


def write_ref(path, rows, roll, outs, n_base):
    """Held-out positions: the raw features (the globals of the feature vector, then the cells),
    the four rollout numbers, and the integer outputs."""
    n = len(outs)
    with open(path, "wb") as f:
        f.write(REF_MAGIC + struct.pack("<4I", n, n_base + CELLS * UNIT_FIELDS, N_ROLL, N_OUT))
        for i in range(n):
            f.write(np.asarray(rows[i], dtype="<i2").tobytes())
            f.write(np.asarray(roll[i], dtype="<i8").tobytes())
            f.write(np.asarray(outs[i], dtype="<i8").tobytes())


def float_outputs(model, g, u, occ):
    with torch.no_grad():
        gt = data.normalize(torch.from_numpy(np.asarray(g, dtype=np.int16)), torch.from_numpy(SHIFT_G))
        ut = data.normalize(torch.from_numpy(np.asarray(u, dtype=np.int16)), torch.from_numpy(SHIFT_U))
        return model(gt, ut, torch.from_numpy(occ)).numpy()


SHIFT_G = None
SHIFT_U = None


def agreement(out_f, out_i):
    """Sign agreement of the win logit and of the margin, and the mean absolute differences."""
    fw, iw = out_f[:, 0] > 0, out_i[:, 0] > 0
    fm, im = np.sign(out_f[:, 1]), np.sign(out_i[:, 1])
    return {
        "win_sign": float(np.mean(fw == iw)), "margin_sign": float(np.mean(fm == im)),
        "win_mad": float(np.mean(np.abs(out_f[:, 0] - out_i[:, 0] / 65536.0))),
        "margin_mad": float(np.mean(np.abs(out_f[:, 1] - out_i[:, 1] / 65536.0))),
    }


def main():
    global SHIFT_G, SHIFT_U
    ap = argparse.ArgumentParser()
    ap.add_argument("--data", required=True)
    ap.add_argument("--ckpt", required=True, help="the training checkpoint (<name>.pt)")
    ap.add_argument("--out", required=True, help="the folder for <name>.vnet and <name>.ref")
    ap.add_argument("--refs", type=int, default=200)
    ap.add_argument("--seed", type=int, default=0)
    args = ap.parse_args()

    ck = torch.load(args.ckpt, weights_only=True)
    name, net, hidden, gdim, fields = ck["name"], ck["net"], ck["hidden"], ck["gdim"], ck["fields"]
    model = ValueNet(hidden, gdim, fields=fields)
    model.load_state_dict(ck["state"])
    model.eval()
    # Only a sample of split 1 (the refs come from it): the full folder does not fit in RAM (v1).
    D = data.load(args.data, rollout_extra=net == "R", rows=data.select_rows(args.data, 1, 20000, seed=args.seed))
    shift_g = np.asarray(ck["shift_G"], dtype=np.int64)
    shift_u = np.asarray(ck["shift_U"], dtype=np.int64)
    if not (np.array_equal(D["shift_G"], shift_g) and np.array_equal(D["shift_U"], shift_u)):
        raise SystemExit("the data's shifts differ from the checkpoint's: wrong --data folder?")
    ds = dataset.Dataset(args.data)
    glob, cell_cols, field_names = data.layout(ds.names)
    n_base = 67 if net == "R" else gdim
    if len(glob) != n_base or glob != list(range(n_base)):
        raise SystemExit("the globals are not the first columns: the integer layout does not hold")
    for k in range(CELLS):
        for f in range(fields):
            if cell_cols[k, f] != n_base + k * fields + f:
                raise SystemExit("the cells are not in the order net.rs reads them")
    listed = field_names.index("listed")
    SHIFT_G, SHIFT_U = shift_g, shift_u

    sd = {k: v.detach().double().numpy() for k, v in model.state_dict().items()}
    q = quantise_net(sd, hidden, gdim, fields, shift_g, shift_u)
    kind = 1 if net == "R" else 0
    os.makedirs(args.out, exist_ok=True)
    vnet_path = os.path.join(args.out, f"{name}.vnet")
    write_vnet(vnet_path, q, kind, n_base, listed, gdim)

    g_base = D["G"][:, :n_base]
    roll = D["roll"]
    g_full = np.concatenate([g_base, data.rollout_inputs(roll)], axis=1) if net == "R" else g_base
    u_raw = D["U"].astype(np.int64)
    rng = np.random.default_rng(args.seed)
    held = np.flatnonzero(D["split"] == 1)
    pick = np.sort(rng.choice(held, size=min(args.refs, len(held)), replace=False))
    ref_out = infer(q, g_full[pick], u_raw[pick], listed)
    rows = np.concatenate([g_base[pick], u_raw[pick].reshape(len(pick), -1)], axis=1)
    ref_path = os.path.join(args.out, f"{name}.ref")
    write_ref(ref_path, rows, roll[pick], ref_out, n_base)

    # Float against integer on every held-out position (split 1).
    int_all, float_all = [], []
    for s in range(0, len(held), 2048):
        idx = held[s:s + 2048]
        occ = u_raw[idx][:, :, listed] != 0
        int_all.append(infer(q, g_full[idx], u_raw[idx], listed))
        float_all.append(float_outputs(model, g_full[idx], D["U"][idx], occ))
    out_i, out_f = np.concatenate(int_all), np.concatenate(float_all)
    sp = D["sp"][held]
    won = sp != 0
    summary = {
        "name": name, "net": net, "hidden": hidden, "vnet_bytes": os.path.getsize(vnet_path),
        "refs": int(len(pick)), "held_out_positions": int(len(held)),
        "shifts": {k: int(v) for k, v in q["sh"].items()},
        "weight_scales_F": q["F"],
        "agreement_float_vs_int": agreement(out_f, out_i),
        "win_accuracy_float": float(np.mean((out_f[:, 0] > 0)[won] == (sp[won] > 0))),
        "win_accuracy_int": float(np.mean((out_i[:, 0] > 0)[won] == (sp[won] > 0))),
        "win_labels": int(won.sum()),
    }
    print(json.dumps(summary, indent=1))


if __name__ == "__main__":
    main()
