# Flow: the battle net from players' battles (lab)

**Status (2026-12-20):** lab only, nothing in the game reads it. A policy+value net trained on the
battles players uploaded did not make «Максимум» stronger (results below), so the plan's later steps
(self-play, a hint for the player in the game) were not started. The owner decides what happens next.

## Pipeline

1. **Records → samples** (`src/telemetry/samples.rs`, bin `src/bin/razdor-battle-samples.rs`). Each
   uploaded battle (`GET /v1/battles/{id}`: metadata, then the record) is replayed as the verifier
   does (`candidate_setups`, recorded «Максимум» moves played from their codes). It is kept only when
   the replay ends with the uploaded result. At every position with a unit to act it writes the
   mover's features (`max_features`, `src/rules/battle/max_ai/value/features.rs`), the unfiltered
   legal list (`legal_codes`: actions, steps with the reserve, pass), the label (the legal entry whose
   child has the same `max_key` as the real position after the move), the original AI's choice
   (`original_code`), the source (player hand, player auto, enemy original AI, enemy «Максимум»), the
   side and the outcome for the mover. Shards hold `feat.npy`, `legal.npy`, `meta.npy`,
   `battles.jsonl` and `schema.json`. A computer turn the screen played itself is recorded as an auto
   act; on an enemy unit it counts as the enemy's original AI.
2. **Training** (`tools/battle-net/`, PyTorch, see its README). The batches are built on the GPU from
   resident data. The split is by install (sha1 mod 10: 0–7 train, 8 val, 9 test). Value samples are
   weighted per battle and class-balanced per side. The policy loss covers hand moves, plus the AI's
   moves at a low weight. `best_value.pt` and `best_policy.pt` are chosen separately.
3. **Eval** (`tools/battle-net/eval.py`, `tools/battle-net/gate.py`): value calibration against a
   worth logistic, and policy agreement with the human beside the original AI and «Максимум». The
   gate takes the decisions where the human and «Максимум» disagreed (from `razdor-decisions`).
4. **Rust inference** (`src/rules/battle/max_ai/value/bnet.rs`). `tools/battle-net/export.py`
   writes the `.bnet` weights and reference outputs; `bnet_matches_python` checks them (f32, about
   0.5 ms per position on one core).
5. **In the search, lab only** (`MaxBudget` fields `bnet`, `net_leaf`, `net_order`; `None`/false in
   every game budget). The `razdor-maxlab` configs are `max:<n>[:lost][:human][:net=F][:order=F]`
   and `policy=F` (that side plays the net's top move). The net is always read from the side to move
   and flipped to the searching side.

## Results (2026-12-20)

43.8k of 61.6k uploaded battles replay; 846k positions. A 387k-parameter net (r2), on the test-split
installs:
- **Policy:** it agrees with the human 0.72–0.75. The original AI agrees 0.61–0.63 and «Максимум» 0.61.
  Where the human beat «Максимум» (by rollout), it ranks the human move higher only 0.54 of the time;
  where «Максимум» was better, 0.69 of the time. It learned what is typical for humans, not what is
  better.
- **Value:** AUC 0.99 and Brier 0.034 after a per-side recalibration on val.
- **Head to head** (`razdor-maxlab h2h`, 1,638 dt battles of unseen installs, both orientations):
  - net leaf value against plain `max:600:lost`: 11 starts won both ways against 38 (p 0.0001),
    so it is weaker;
  - policy order: 2 against 3, no change;
  - the advisor (the policy's top move playing the player side) against the original AI's enemy wins
    1,521 of 1,638 battles. The original AI as the player wins 1,507 and «Максимум» 1,587. Paired with
    «Максимум»: 5 battles only the policy won, 71 only «Максимум» won. The hint is a little better than
    the original AI and well below «Максимум».

Verdict: for this net (one architecture; a win logit from a head trained class-balanced per side,
with no worth margin), the learned leaf is worse than «Максимум»'s rollout. One likely reason is that
the rollout also scores how much army is left, so it tells a good win from a better one; a win
probability saturates there. Human imitation does not beat the search. This is the same verdict as
the value net of 2026-12-01.
