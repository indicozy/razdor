"""The value net (plan M1, step B2): net S (static) and net R (residual), one model class.

Per occupied cell, `phi([unit's 131 numbers, row one-hot 3]) -> H` (clipped ReLU, clamp to 0..1
standing for 0..127). The cells are summed per side, then divided by POOL (a power of two, a
right shift in integer inference) and clipped. The globals and rules (67; 71 for R) go to 32
(clipped ReLU). The concat (2H + 32) goes to 64 (clipped ReLU) and to 3 outputs: the win logit,
the worth margin and the rollout's win logit.
"""

import torch
from torch import nn

ROWS = 3
UNIT_FIELDS = 131
SIDE_CELLS = 18  # 3 rows x 6 columns per side
POOL = 8  # the sum of a side's cells is divided by 8 (a shift by 3)
GLOB_OUT = 32
MIX = 64


class ValueNet(nn.Module):
    def __init__(self, hidden, gdim, fields=UNIT_FIELDS):
        super().__init__()
        self.hidden, self.gdim, self.fields = hidden, gdim, fields
        self.phi = nn.Linear(fields + ROWS, hidden)
        self.glob = nn.Linear(gdim, GLOB_OUT)
        self.mix = nn.Linear(2 * hidden + GLOB_OUT, MIX)
        self.head = nn.Linear(MIX, 3)
        cells = torch.arange(2 * SIDE_CELLS)
        self.register_buffer("row_onehot", nn.functional.one_hot((cells // 6) % 3, ROWS).float())

    def forward(self, g, u, occ):
        """g [B, gdim], u [B, 36, fields] (both already in [-1, 1]), occ [B, 36] bool.
        Returns [B, 3]: win logit, margin, rollout logit."""
        b = u.shape[0]
        x = torch.cat([u, self.row_onehot.unsqueeze(0).expand(b, -1, -1)], dim=2)
        h = torch.clamp(self.phi(x), 0.0, 1.0) * occ.unsqueeze(-1).to(u.dtype)
        own = torch.clamp(h[:, :SIDE_CELLS].sum(dim=1) / POOL, 0.0, 1.0)
        other = torch.clamp(h[:, SIDE_CELLS:].sum(dim=1) / POOL, 0.0, 1.0)
        gl = torch.clamp(self.glob(g), 0.0, 1.0)
        z = torch.clamp(self.mix(torch.cat([own, other, gl], dim=1)), 0.0, 1.0)
        return self.head(z)

    def weights(self):
        return sum(p.numel() for p in self.parameters())
