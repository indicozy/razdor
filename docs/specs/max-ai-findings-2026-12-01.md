# «Максимум» and the value net: findings (2026-11-30 → 2026-12-01)

What was measured while trying to make «Максимум» stronger, how, and where the tools are, so the work can be
repeated. Aggregated numbers only (no player ids). Branches: `max-lab-2026-12-01`, `max-cand-2026-12-01`,
`value-net-2026-12-01`, `value-net-gen-2026-12-01`, `max-speed-2026-12-01` (none merged unless noted).

## 1. Players' battles (analytics, merged to main)

- Source: battle records uploaded since 1.6.0 (`GET /v1/battles`, paged, `since=<id>`, `verdict=`). On 2026-11-30:
  16,054 battles, 76 installs; base game by hand 2,727 (35 installs).
- The verifier was wrong for 44% of honest battles (the screen records the computer's turn as `HeroAutoStep`); fixed
  with the record's experiments, the recorded formation (`BattleStart.formation_cols`) and an adapter for old records.
  Result: ok 1,932, unverified 776 («Максимум» enemy, unknown units), suspicious 19 of 2,727. Verdict kind
  `unverified` added (backlog 1709). Daily 09:00 verification (`razdor-battles.timer`) feeds the digest.
- Players vs the original AI (`razdor-decisions`, verified battles, 25k decisions, judge = rollout with the original AI
  on both sides): players agree with the original's move 63%; where they differ they do better at heal targets
  (256 vs 131), curses (388 vs 291) and waiting (123 vs 83), consistently across players; even at shot/melee/strike.
  Holds on no-experiment battles. Against «Максимум» this judge is circular (Max optimises it): not usable.

## 2. «Максимум» diagnostics (`razdor-maxlab`, branch max-lab-2026-12-01)

- In 1,913 recorded Max decisions against humans, **86%** were the Campaign stakes fallback: the search scores the
  position lost against a perfect opponent and plays the original AI's pick. Humans won 94% of those battles.
- **Strength is flat in search budget**: Max vs the original AI from 2,458 real starts, paired, both sides:
  600 nodes 52.2% wins, 1,200 52.1%, 2,400 52.0%, 4,800 51.9% (McNemar vs the previous budget p = 0.55, 0.06, 0.34).
  The leaf evaluation (rollout), not depth, limits it.

## 3. Algorithmic candidates (branch max-cand-2026-12-01)

| spec | wins vs orig | vs max:600 (paired) |
|---|---|---|
| max:600 | 52.2% | base |
| **A** `max:600:lost` (in a seen-loss position play the best depth-1 rollout move, not the original's) | 52.7% | 28 vs 3 discordant, p < 0.0001 |
| B `max:600:human` (rollout policy with player heal/curse rules) | 52.0% | p = 0.14 |
| A + B | 52.2% | p = 1.0 |

B's rules (heal the lowest HP share ally; curse the highest tactical/HP enemy) predict held-out humans better
(heal 63.1 → 66.1%, curse 52.1 → 55.5%) but add no strength. A changes the October Campaign stakes rule: owner's call.

## 4. Value net (branches value-net-2026-12-01, value-net-gen-2026-12-01)

Design (docs/flows/value-net.md): integer features from unit stats (never ids), identical on x86/ARM; labels from
«Максимум»-vs-«Максимум» self-play (the owner: self-play is against the strongest algorithmic Max); held-out split by
start key; small net (shared per-unit encoder summed per side + globals, ~13–21k weights), i16 weights, integer
inference in pure Rust (bit-identical to the Python reference on 200/200 positions).

- Bugs found by review and fixed: the `mm` games were not Max vs Max (A1); duplicate starts across splits (A2); i16
  clamping of large stats (A3: log columns); labelling load-balanced from a shared queue (one thread had finished a long
  battle alone for 25+ min).
- Data speed: labels per self-play decision 0.026 → 0.127 (trajectory harvest: every position a self-play game passes
  is a labelled sample) → 0.205 with `RAZDOR_VALUE_SELFPLAY_FROM_PATH=1` (take the self-play label from the mm game
  that passed the position; equals a fresh self-play in 99.961% of 7,619 positions, sign 99.987%: warm tables). The
  owner chose the faster mode (2026-12-01).
- Pilot M1 (13k positions, 5,841 held out): agreement with the self-play outcome: rollout 95.3%, net S (static)
  83.5%, net R (rollout + net) 96.3% (within the rollout's interval). Pilot nets inside Max (M2 smoke, 400 starts):
  vs `max:600:lost` 50.0% (R) and 50.4% (S64), p ≈ 1: no gain at pilot size; S makes a search node 1.7× cheaper
  (37 vs 64 µs). The full dataset (v1) and its M1/M2 rerun are the binding test.

## 5. Simulator profile (value-net/SIMSPEED.md)

Key hashing ~25% of self-play time (murmur3 12%, write_key 9.5%), option lists ~6.4%, allocation churn ~15%.
Speedups implemented behaviour-identically on `max-speed-2026-12-01` (see docs/perf/ideas-ledger.md for numbers).

## How to repeat

- Players' decisions: `tools/stats/battle_decisions.py` (fetch/run/summary), `razdor-decisions`.
- Max diagnostics and head to head: `razdor-maxlab fallback|h2h`, `tools/stats/maxlab_summary.py` (paired, McNemar).
- Value net: `generate_the_value_dataset` (ignored test; env in docs/flows/value-net.md), `tools/value-net/` (train,
  eval, export), `MaxBudget::value_net` (lab only), maxlab spec `max:600[:lost]:net=<file>:s|r`.
- Definition of done (owner): the neural Max beats the best algorithmic Max consistently on unseen starts (paired, both
  sides, McNemar p < 0.05, confirmed on a second independent set), without overfitting or weakening the algorithm.
