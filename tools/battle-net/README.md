# Battle net: training, evaluation and the Max gate

A small policy and value network over the battle samples. Needs numpy and torch; the venv is
`/mnt/ai_models/razdor-battles/venv/bin/python`. Data and checkpoints live under
`/mnt/ai_models/razdor-battles/`, never in git.

## Files

- `data.py`: memory-mapped loader. Joins battles to `index.jsonl` by battle id, splits by
  install (sha1 of the install id mod 10: 0-7 train, 8 val, 9 test), applies the per-install cap
  weight, fits per-column scales on train, and finds each row's acting unit (`active_cells`).
- `model.py`: the net. A value head (win logit) and a policy head (a logit per legal entry).
  `model.py --unit 131 --gdim 67` prints the parameter count at the default sizes.
- `train.py`: training with early stopping on validation. Writes `best.pt`, `last.pt`,
  `config.json` and `log.jsonl` into `--out`.
  On cuda, `--resident` (the default there; `--no-resident` turns it off) loads the train and
  val rows once into device tensors and builds each batch on the GPU; the numpy path stays for
  the CPU and the tests.
- `eval.py`: evaluates a checkpoint on `--split` (default test). Writes `report.json` and
  `report.md`.
- `gate.py`: the human-beats-Max gate. On the decisions where the player's hand and Max
  disagree, it checks the net's policy logit of the player's move against Max's move. Writes
  `gate.json` and `gate.md` next to the checkpoint.
- `test_battle_net.py`: unit tests on a synthetic samples root (CPU only).

## Commands

Train on the GPU (GPU 0 only):

    CUDA_DEVICE_ORDER=PCI_BUS_ID CUDA_VISIBLE_DEVICES=0 \
      /mnt/ai_models/razdor-battles/venv/bin/python tools/battle-net/train.py \
      --samples /mnt/ai_models/razdor-battles/samples \
      --out /mnt/ai_models/razdor-battles/ckpt/run1 --epochs 20

Smoke run on CPU (one epoch, capped rows):

    /mnt/ai_models/razdor-battles/venv/bin/python tools/battle-net/train.py \
      --samples /mnt/ai_models/razdor-battles/samples \
      --out /mnt/ai_models/razdor-battles/ckpt/smoke --epochs 1 \
      --max-train-rows 20000 --device cpu

Evaluate on the test split, then run the gate on the same checkpoint:

    /mnt/ai_models/razdor-battles/venv/bin/python tools/battle-net/eval.py \
      --samples /mnt/ai_models/razdor-battles/samples \
      --ckpt /mnt/ai_models/razdor-battles/ckpt/run1/best.pt --split test
    /mnt/ai_models/razdor-battles/venv/bin/python tools/battle-net/gate.py \
      --samples /mnt/ai_models/razdor-battles/samples \
      --ckpt /mnt/ai_models/razdor-battles/ckpt/run1/best.pt --split test

Tests:

    cd tools/battle-net && /mnt/ai_models/razdor-battles/venv/bin/python -m unittest test_battle_net -v

## Input layout

A samples root holds shard directories with `feat.npy`, `legal.npy`, `meta.npy`, `battles.jsonl`
and a `schema.json`, which is `{"feat": [names]}`. Globals are the names starting `g_` or `r_`
(67 of them). The 36 cells are `own` then `other`, each with rows front, back, reserve and six
columns (131 fields per cell). The occupancy field is `listed`; the `active` field is nonzero on
the acting unit's own cell.

## Loss and metrics

- Value: BCE over all positions, weighted so wins and losses weigh the same within each mover
  side. Validation uses the same class balance, so the probabilities are calibrated to that
  target and not to the raw win rate.
- Policy: CE where `label >= 0`. Source 0 has weight 1, times `--winner-boost` when the mover
  won. Sources 2 and 3 have `--ai-weight`. Source 1 is off.
- Eval reports value Brier, log loss, ECE (10 bins) and AUC, overall, per mover side, and on
  battles the enemy won. The baselines are a constant (train win rate) and a logistic regression
  on the worth, hp and count globals plus side, fitted on train. Policy reports top-1 and top-3
  on source 0 rows with `label >= 0`, and the original AI's agreement on the same rows.
- Gate: the join miss rate, the label check (the sample's label entry against the player's
  recorded act, move or pass), and three subsets by the sign of the score difference (human
  better, Max better, tie), with how often the human's label outranks Max's entry. The output
  has no install or battle ids.
