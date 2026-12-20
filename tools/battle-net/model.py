"""The battle net: a value head (a win logit) and a policy head (a logit per legal entry).

Backbone, as in the lab's value net: each cell's fields plus a row one-hot go through phi to H
(clamped to 0..1). An empty cell (not `listed`) takes a learned embedding instead. Each side's
18 cells are averaged, the globals go through a linear layer (clamped), and the mix z (clamped)
feeds the value head. A legal entry's logit is an MLP over [h of its cell (or a learned
no-cell vector), h of the acting unit's cell (or a learned no-acting vector), a kind embedding,
z], masked beyond n_legal. The acting unit is the own-block cell whose `active` column is 1
(see data.active_cells).

Run `python model.py --unit 131 --gdim 67` to print the parameter count of the defaults.
"""

import argparse

import torch
from torch import nn
from torch.nn import functional as F

ROWS = 3
CELLS = 36
SIDE_CELLS = 18
KINDS = 9
LEGAL_MAX = 64
DEFAULTS = {"hidden": 128, "glob_out": 32, "mix": 128, "kind_dim": 8, "policy_hidden": 128}


class BattleNet(nn.Module):
    def __init__(self, unit, gdim, hidden=DEFAULTS["hidden"], glob_out=DEFAULTS["glob_out"],
                 mix=DEFAULTS["mix"], kind_dim=DEFAULTS["kind_dim"],
                 policy_hidden=DEFAULTS["policy_hidden"]):
        super().__init__()
        self.cfg = {"unit": unit, "gdim": gdim, "hidden": hidden, "glob_out": glob_out,
                    "mix": mix, "kind_dim": kind_dim, "policy_hidden": policy_hidden}
        self.phi = nn.Linear(unit + ROWS, hidden)
        self.empty = nn.Parameter(torch.zeros(hidden))
        self.glob = nn.Linear(gdim, glob_out)
        self.mix = nn.Linear(2 * hidden + glob_out, mix)
        self.value = nn.Linear(mix, 1)
        self.kind = nn.Embedding(KINDS, kind_dim)
        self.nocell = nn.Parameter(torch.zeros(hidden))
        self.noactive = nn.Parameter(torch.zeros(hidden))
        self.policy = nn.Sequential(
            nn.Linear(2 * hidden + kind_dim + mix, policy_hidden), nn.ReLU(),
            nn.Linear(policy_hidden, 1))
        cells = torch.arange(CELLS)
        # Cell index = side * 18 + row * 6 + col, so the row is (index // 6) % 3.
        self.register_buffer("row_onehot", F.one_hot((cells // 6) % 3, ROWS).float())
        self.register_buffer("legal_pos", torch.arange(LEGAL_MAX))

    def forward(self, g, u, occ, cell, kind, n_legal, active):
        """g [B, gdim], u [B, 36, unit] (in [-1, 1]), occ [B, 36] bool, cell [B, 64] long (-1:
        no cell), kind [B, 64] long, n_legal [B] long, active [B] long (the acting unit's cell,
        -1: none).
        Returns (value logits [B], policy logits [B, 64] with -1e4 beyond n_legal)."""
        b = g.shape[0]
        x = torch.cat([u, self.row_onehot.unsqueeze(0).expand(b, -1, -1).to(u.dtype)], dim=2)
        h = torch.clamp(self.phi(x), 0.0, 1.0)
        h = torch.where(occ.unsqueeze(-1), h, self.empty.to(h.dtype))
        own = h[:, :SIDE_CELLS].mean(dim=1)
        other = h[:, SIDE_CELLS:].mean(dim=1)
        gl = torch.clamp(self.glob(g), 0.0, 1.0)
        z = torch.clamp(self.mix(torch.cat([own, other, gl], dim=1)), 0.0, 1.0)
        value = self.value(z).squeeze(-1)

        idx = cell.clamp(min=0).unsqueeze(-1).expand(-1, -1, h.shape[-1])
        hc = torch.gather(h, 1, idx)
        hc = torch.where((cell >= 0).unsqueeze(-1), hc, self.nocell.to(h.dtype))
        ia = active.clamp(min=0).view(b, 1, 1).expand(-1, 1, h.shape[-1])
        ha = torch.gather(h, 1, ia).squeeze(1)
        ha = torch.where((active >= 0).unsqueeze(-1), ha, self.noactive.to(h.dtype))
        ha = ha.unsqueeze(1).expand(-1, LEGAL_MAX, -1)
        ke = self.kind(kind.clamp(0, KINDS - 1)).to(h.dtype)
        zz = z.unsqueeze(1).expand(-1, LEGAL_MAX, -1)
        logits = self.policy(torch.cat([hc, ha, ke, zz], dim=2)).squeeze(-1).float()
        pad = self.legal_pos.unsqueeze(0) >= n_legal.unsqueeze(1)
        logits = logits.masked_fill(pad, -1e4)
        return value.float(), logits

    def n_params(self):
        return sum(p.numel() for p in self.parameters())


def main():
    ap = argparse.ArgumentParser(description="Print the parameter count at the given sizes.")
    ap.add_argument("--unit", type=int, required=True, help="fields per cell")
    ap.add_argument("--gdim", type=int, required=True, help="number of global columns")
    a = ap.parse_args()
    print(BattleNet(a.unit, a.gdim).n_params())


if __name__ == "__main__":
    main()
