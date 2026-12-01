"""Unit tests for export.py (plan B4): the integer arithmetic against the float net on a
synthetic net, the quantiser, the file's length and the rollout inputs. No dataset needed.
Run: python3 -I -m unittest discover -s tools/value-net -p 'test_*.py'
"""

import os
import sys
import tempfile
import unittest

import numpy as np
import torch

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import data  # noqa: E402
import export  # noqa: E402
from model import GLOB_OUT, MIX, UNIT_FIELDS, ValueNet  # noqa: E402

CELLS = 36


def synthetic(hidden, gdim, seed, scale=4.0):
    torch.manual_seed(seed)
    model = ValueNet(hidden, gdim, fields=UNIT_FIELDS)
    with torch.no_grad():
        for p in model.parameters():
            p.mul_(scale)
    model.eval()
    return model


class ExportTest(unittest.TestCase):
    def test_rshift_rounds_half_up(self):
        self.assertEqual(export.rshift(np.array([5, -5, 4, -4]), 1).tolist(), [3, -2, 2, -2])
        self.assertEqual(int(export.rshift(3, -2)), 12)
        self.assertEqual(int(export.rshift(7, 0)), 7)

    def test_quantise_takes_the_largest_scale_that_fits(self):
        wq, f = export.quantise(np.array([[0.5, -1.0]]))
        self.assertEqual(f, 14)  # 1.0 * 2^14 = 16384 fits, 2^15 does not
        self.assertEqual(wq.tolist(), [[8192, -16384]])
        self.assertEqual(wq.dtype, np.int16)

    def test_integer_net_tracks_the_float_net(self):
        hidden, gdim = 8, 67
        model = synthetic(hidden, gdim, seed=3)
        rng = np.random.default_rng(5)
        n = 64
        shift_g = rng.integers(0, 4, size=gdim).astype(np.int64)
        shift_u = rng.integers(0, 4, size=(CELLS, UNIT_FIELDS)).astype(np.int64)
        g = rng.integers(-400, 401, size=(n, gdim)).astype(np.int16)
        u = rng.integers(-400, 401, size=(n, CELLS, UNIT_FIELDS)).astype(np.int16)
        u[:, :, 0] = rng.integers(0, 2, size=(n, CELLS))  # field 0 plays `listed`
        sd = {k: v.detach().double().numpy() for k, v in model.state_dict().items()}
        q = export.quantise_net(sd, hidden, gdim, UNIT_FIELDS, shift_g, shift_u)
        out_i = export.infer(q, g, u, listed=0) / 65536.0
        occ = torch.from_numpy(u[:, :, 0] != 0)
        gt = data.normalize(torch.from_numpy(g), torch.from_numpy(shift_g))
        ut = data.normalize(torch.from_numpy(u), torch.from_numpy(shift_u))
        with torch.no_grad():
            out_f = model(gt, ut, occ).numpy()[:, :2]
        self.assertLess(float(np.mean(np.abs(out_i[:, 0] - out_f[:, 0]))), 0.01)
        self.assertLess(float(np.mean(np.abs(out_i[:, 1] - out_f[:, 1]))), 0.01)
        self.assertGreater(float(np.mean(np.sign(out_i[:, 0]) == np.sign(out_f[:, 0]))), 0.9)

    def test_the_file_has_the_layout_net_rs_reads(self):
        hidden, gdim = 8, 71
        n_base = 67
        model = synthetic(hidden, gdim, seed=1)
        shift_g = np.zeros(gdim, dtype=np.int64)
        shift_u = np.zeros((CELLS, UNIT_FIELDS), dtype=np.int64)
        sd = {k: v.detach().double().numpy() for k, v in model.state_dict().items()}
        q = export.quantise_net(sd, hidden, gdim, UNIT_FIELDS, shift_g, shift_u)
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "t.vnet")
            export.write_vnet(path, q, kind=1, n_base=n_base, listed=0, n_glob=gdim)
            size = os.path.getsize(path)
            with open(path, "rb") as f:
                self.assertEqual(f.read(8), b"RZVN1\0\0\0")
        expected = (8 + 12 * 4 + 4 * 4 + gdim + CELLS * UNIT_FIELDS
                    + 2 * hidden * UNIT_FIELDS + 3 * hidden * 8
                    + GLOB_OUT * gdim * 2 + GLOB_OUT * 8
                    + MIX * (2 * hidden + GLOB_OUT) * 2 + MIX * 8
                    + 2 * MIX * 2 + 2 * 8)
        self.assertEqual(size, expected)

    def test_rollout_inputs_match_the_residual_net(self):
        roll = np.array([[1, 100, 0, 40000], [-1, 5, 7, 12], [0, 0, 0, 0]], dtype=np.int64)
        got = data.rollout_inputs(roll)
        self.assertEqual(got.dtype, np.int16)
        self.assertEqual(got[0].tolist(), [127, 105, 0, 32767])  # lg(100) = 16 * 6 + 9
        self.assertEqual(got[1].tolist(), [-127, int(data.lg(np.array(5))), int(data.lg(np.array(7))), 12])
        self.assertEqual(got[2].tolist(), [0, 0, 0, 0])


if __name__ == "__main__":
    unittest.main()
