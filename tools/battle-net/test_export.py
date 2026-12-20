"""Export → reload gives the same outputs: the .bnet and the reference .npz round-trip in Python."""

import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import numpy as np  # noqa: E402
import torch  # noqa: E402

import data  # noqa: E402
import export  # noqa: E402
import model  # noqa: E402

SMALL = {"unit": 5, "gdim": 3, "hidden": 8, "glob_out": 4, "mix": 8, "kind_dim": 2, "policy_hidden": 8}


def random_batch(rng, n, cfg):
    """A batch dict shaped as data.Corpus.batch gives it, for a net of the given config."""
    cell = rng.integers(-1, data.CELLS, size=(n, export.model.LEGAL_MAX))
    return {
        "g": rng.uniform(-1, 1, size=(n, cfg["gdim"])).astype(np.float32),
        "u": rng.uniform(-1, 1, size=(n, data.CELLS, cfg["unit"])).astype(np.float32),
        "occ": rng.integers(0, 2, size=(n, data.CELLS)).astype(bool),
        "cell": cell.astype(np.int64),
        "kind": rng.integers(0, data.KIND_MAX + 1, size=(n, export.model.LEGAL_MAX)).astype(np.int64),
        "n_legal": rng.integers(1, export.model.LEGAL_MAX + 1, size=n).astype(np.int64),
        "active": rng.integers(-1, data.SIDE_CELLS, size=n).astype(np.int64),
    }


class ExportRoundTrip(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(0)
        self.rng = np.random.default_rng(0)
        self.net = model.BattleNet(**SMALL).eval()
        self.cfg = dict(self.net.cfg)
        self.scale = self.rng.uniform(1.0, 50.0, size=(3 + 36 * 5,)).astype(np.float32)
        self.layout = {"unit": 5, "gdim": 3, "glob_cols": [0, 1, 2], "cell_cols": [[3 + c * 5 + f for f in range(5)] for c in range(36)],
                       "occ_field": 0, "active_field": 1, "fields": ["listed", "active", "a", "b", "c"], "glob_names": ["g_a", "g_b", "g_c"]}
        self.tmp = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.tmp.name, "net.bnet")

    def tearDown(self):
        self.tmp.cleanup()

    def test_reload_gives_the_same_outputs(self):
        size = export.write_bnet(self.path, self.cfg, self.layout, self.scale, export.tensors_of(self.net))
        self.assertEqual(size, os.path.getsize(self.path))
        cfg, layout, tensors = export.read_bnet(self.path)
        self.assertEqual(cfg, self.cfg)
        self.assertEqual(layout, self.layout)
        np.testing.assert_array_equal(tensors["scale"], self.scale)
        reloaded = export.net_of(cfg, tensors)
        for name, p in self.net.named_parameters():
            np.testing.assert_array_equal(tensors[name], p.detach().numpy(), err_msg=name)
        b = random_batch(self.rng, 16, self.cfg)
        v0, l0 = export.run(self.net, b)
        v1, l1 = export.run(reloaded, b)
        np.testing.assert_array_equal(v0, v1)
        np.testing.assert_array_equal(l0, l1)
        self.assertEqual(v0.dtype, np.float32)
        # Beyond n_legal the policy is the pad value, as the Rust side expects.
        for i, n in enumerate(b["n_legal"]):
            self.assertTrue(np.all(l0[i, n:] == -1e4))

    def test_wrong_config_is_refused(self):
        export.write_bnet(self.path, self.cfg, self.layout, self.scale, export.tensors_of(self.net))
        _, _, tensors = export.read_bnet(self.path)
        bad = dict(self.cfg, hidden=self.cfg["hidden"] + 1)
        with self.assertRaises(RuntimeError):
            export.net_of(bad, tensors)

    def test_bad_magic_is_refused(self):
        with open(self.path, "wb") as f:
            f.write(b"NOPE!!" + b"\x00" * 16)
        with self.assertRaises(ValueError):
            export.read_bnet(self.path)

    def test_reference_npz_round_trip(self):
        n = 4
        raw = self.rng.integers(-300, 300, size=(n, 3 + 36 * 5)).astype(np.int16)
        legal = self.rng.integers(0, 255, size=(n, 64, 3)).astype(np.uint8)
        b = random_batch(self.rng, n, self.cfg)
        value, logits = export.run(self.net, b)
        path = os.path.join(self.tmp.name, "net.ref.npz")
        export.write_ref(path, raw, legal, b, np.arange(n), value, logits)
        with np.load(path) as z:
            np.testing.assert_array_equal(z["feat"], raw)
            np.testing.assert_array_equal(z["legal"], legal)
            np.testing.assert_array_equal(z["n_legal"], b["n_legal"])
            np.testing.assert_array_equal(z["value"], value)
            np.testing.assert_array_equal(z["logits"], logits)
            self.assertEqual(z["logits"].dtype, np.float32)


if __name__ == "__main__":
    unittest.main()
