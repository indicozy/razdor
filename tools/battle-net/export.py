"""Export a trained battle net for the Rust side (src/rules/battle/max_ai/value/bnet.rs).

Writes <out>.bnet: the magic `RZBN1\\0`, a u32 LE byte length, a UTF-8 JSON header, then the f32 LE
tensors back to back. The JSON holds:
- "config": the BattleNet config (unit, gdim, hidden, glob_out, mix, kind_dim, policy_hidden);
- "layout": the raw column index (in the feature vector) of each global (`glob_cols`, gdim of
  them) and of each cell field (`cell_cols`, 36 rows of `unit`), the field index of `listed`
  (`occ_field`) and of `active` (`active_field`) inside a cell's unit block, and the field names;
- "tensors": name -> {shape, offset, bytes}; offset is relative to the start of the tensor
  section (the bytes after the JSON). The per-column scale is the tensor "scale" (the globals,
  then the 36 cells' fields, as data.fit_scale gives them).

Writes <out>.ref.npz (np.savez: stored entries, no compression) with REF_ROWS test rows of the
corpus: feat int16 [n, F] (the raw feature vector), legal uint8 [n, 64, 3], n_legal int64 [n],
rows int64 [n] (the corpus rows), and Python's value logit f32 [n] and policy logits f32 [n, 64]
(-1e4 beyond n_legal). Both are computed on CPU in float32, no AMP.

Usage (outputs go under /mnt/ai_models/razdor-battles/ckpt/<run>/, never into git):
  python export.py --ckpt .../best.pt --samples ROOT --out .../ckpt/<run>/net
"""

import argparse
import json
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import numpy as np  # noqa: E402
import torch  # noqa: E402

import data  # noqa: E402
import model  # noqa: E402
import train  # noqa: E402

MAGIC = b"RZBN1\x00"
FORMAT = "RZBN1"
REF_ROWS = 200
REF_SEED = 0
# The buffers of the net that the Rust side does not read (derived from the config).
BUFFERS = ("row_onehot", "legal_pos")


def layout_of(lay):
    """The JSON layout: where the raw columns of the Rust input are."""
    return {
        "unit": int(lay.unit),
        "gdim": int(lay.gdim),
        "glob_cols": [int(i) for i in lay.glob],
        "cell_cols": [[int(i) for i in row] for row in lay.cells],
        "occ_field": int(lay.occ),
        "active_field": int(lay.active),
        "fields": list(lay.fields),
        "glob_names": list(lay.glob_names),
    }


def tensors_of(net):
    """The parameters the Rust side reads, by state_dict name, as float32 numpy arrays."""
    out = {}
    for name, p in net.named_parameters():
        out[name] = np.ascontiguousarray(p.detach().cpu().numpy(), dtype=np.float32)
    return out


def write_bnet(path, cfg, layout, scale, tensors):
    """Writes the .bnet file (see the module docstring). The scale goes first, as tensor 'scale'."""
    index, blobs, off = {}, [], 0
    for name, arr in [("scale", np.asarray(scale, dtype=np.float32))] + list(tensors.items()):
        raw = np.ascontiguousarray(arr, dtype="<f4").tobytes()
        index[name] = {"shape": list(np.shape(arr)), "offset": off, "bytes": len(raw)}
        blobs.append(raw)
        off += len(raw)
    header = json.dumps({"format": FORMAT, "config": dict(cfg), "layout": layout, "tensors": index},
                        sort_keys=True).encode("utf-8")
    tmp = path + ".tmp"
    with open(tmp, "wb") as f:
        f.write(MAGIC)
        f.write(struct.pack("<I", len(header)))
        f.write(header)
        for raw in blobs:
            f.write(raw)
    os.replace(tmp, path)
    return os.path.getsize(path)


def read_bnet(path):
    """(config, layout, tensors) of a .bnet file; tensors map names to float32 arrays."""
    with open(path, "rb") as f:
        buf = f.read()
    if buf[:6] != MAGIC:
        raise ValueError(path + ": not an RZBN1 file")
    (n,) = struct.unpack_from("<I", buf, 6)
    head = json.loads(buf[10:10 + n].decode("utf-8"))
    if head.get("format") != FORMAT:
        raise ValueError(path + ": unknown format " + str(head.get("format")))
    base = 10 + n
    tensors = {}
    for name, t in head["tensors"].items():
        arr = np.frombuffer(buf, dtype="<f4", count=t["bytes"] // 4, offset=base + t["offset"])
        tensors[name] = arr.reshape(t["shape"]).copy()
    return head["config"], head["layout"], tensors


def net_of(cfg, tensors):
    """A BattleNet with the given config and the .bnet's parameters (the buffers are rebuilt)."""
    net = model.BattleNet(**cfg)
    state = {k: torch.from_numpy(v) for k, v in tensors.items() if k != "scale"}
    missing, unexpected = net.load_state_dict(state, strict=False)
    if unexpected or any(m.split(".")[0] not in BUFFERS for m in missing):
        raise ValueError(f"the .bnet does not fit the config: missing {missing}, unexpected {unexpected}")
    return net.eval()


def run(net, b):
    """The net's (value logits, policy logits) on one batch dict from data.Corpus.batch."""
    with torch.no_grad():
        value, logits = net(torch.from_numpy(b["g"]), torch.from_numpy(b["u"]),
                            torch.from_numpy(b["occ"]), torch.from_numpy(b["cell"]),
                            torch.from_numpy(b["kind"]), torch.from_numpy(b["n_legal"]),
                            torch.from_numpy(b["active"]))
    return value.numpy().astype(np.float32), logits.numpy().astype(np.float32)


def write_ref(path, raw, legal, b, rows, value, logits):
    """The reference .npz (stored entries, so the Rust side can read it without a zip crate)."""
    tmp = path + ".tmp"
    with open(tmp, "wb") as f:
        np.savez(f, feat=np.asarray(raw, dtype=np.int16), legal=np.asarray(legal, dtype=np.uint8),
                 n_legal=b["n_legal"].astype(np.int64), rows=np.asarray(rows, dtype=np.int64),
                 value=value, logits=logits)
    os.replace(tmp, path)


def main(argv=None):
    ap = argparse.ArgumentParser(description="Export a battle net checkpoint to .bnet and a reference .npz.")
    ap.add_argument("--ckpt", required=True, help="a train.py checkpoint (best.pt)")
    ap.add_argument("--samples", required=True, help="samples root (shard directories inside)")
    ap.add_argument("--index", default=train.DEFAULT_INDEX, help="battle index (index.jsonl)")
    ap.add_argument("--out", required=True, help="output prefix: writes <out>.bnet and <out>.ref.npz")
    ap.add_argument("--ref-rows", type=int, default=REF_ROWS, help="test rows in the reference")
    a = ap.parse_args(argv)

    torch.set_grad_enabled(False)
    net, ck = train.load_checkpoint(a.ckpt, "cpu")
    cfg = dict(net.cfg)
    corpus = data.Corpus(a.samples, a.index)
    lay = corpus.layout
    if cfg["unit"] != lay.unit or cfg["gdim"] != lay.gdim:
        raise ValueError(f"the net is {cfg['unit']} x {cfg['gdim']}, the samples {lay.unit} x {lay.gdim}")
    if list(ck["fields"]) != lay.fields or list(ck["glob_names"]) != lay.glob_names:
        raise ValueError("the checkpoint's field names differ from the samples' schema")
    scale = np.asarray(ck["scale"].numpy(), dtype=np.float32)
    if scale.shape != (lay.gdim + data.CELLS * lay.unit,):
        raise ValueError(f"scale has shape {scale.shape}")

    out_dir = os.path.dirname(os.path.abspath(a.out))
    os.makedirs(out_dir, exist_ok=True)
    size = write_bnet(a.out + ".bnet", cfg, layout_of(lay), scale, tensors_of(net))

    test = corpus.rows("test")
    if len(test) == 0:
        raise ValueError("no test rows for the reference")
    rng = np.random.default_rng(REF_SEED)
    rows = np.sort(rng.choice(test, min(a.ref_rows, len(test)), replace=False))
    raw, legal = corpus.fetch(rows)
    b = corpus.batch(rows, scale)
    value, logits = run(net, b)
    write_ref(a.out + ".ref.npz", raw, legal, b, rows, value, logits)
    print(json.dumps({"bnet": a.out + ".bnet", "bnet_bytes": size, "ref": a.out + ".ref.npz",
                      "ref_rows": int(len(rows)), "features": int(raw.shape[1]),
                      "n_params": net.n_params()}), flush=True)


if __name__ == "__main__":
    main()
