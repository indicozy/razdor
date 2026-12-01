# Flow: the value network for «Максимум» (the lab)

**Status (2026-12-01, A4):** the input's encoding and the dataset's pipeline exist and are
tested (M0, then the fixes A1–A4: `mm` games are Max on both sides, one copy of each start,
log-scale columns instead of clamping, a faster encoder); the search reads the net only behind
`MaxBudget::value_net` (off in the game, C2; the lab's `max:<n>:net=<path>:s|:r` spec sets it). M1 trains the net, M2 puts it into the search, M3
iterates the self-play. The plan and the milestones are the owner's brief of 2026-12-01.

## Why

«Максимум»'s leaves are rollouts ([battle-ai.md](battle-ai.md) §8): the rest of the battle
by the original's AI on both sides, about 88% of the search's time, and the judge of every
line. More search does not help past them: measured by the reviewer on 2,458 real starts,
Max's strength against the original's AI is flat from 600 to 4,800 positions a decision (52.2%
→ 51.9%). A small net that scores a position from its units' stats can stand in for most
rollouts: the search goes deeper for the same time, and, trained on outcomes of stronger play
than a rollout, judges better. In real games against players Max falls back on the original's
pick at 86% of its decisions (the campaign rule for a position its search scores lost):
the value is the thing to fix.

## The input: `src/rules/battle/max_ai/value/features.rs`

A position is `features()` little integers in a fixed order, the same for every battle of
every install: `[globals | rules | cells]`.

- **Globals** (named g_*): which side is to move (`own`: the side of the unit to act; `other`:
  its enemy) and whether it is the player's (the rules are not symmetric: the player's side
  wins the turn limit), the turn and the turns left, the initiative scan (threshold,
  first threshold, cursor, the unit to act's record), the buildings and the Knight flag of
  each side, each side's worth now ([`Battle::max_worth`]), HP and count, both sides' worth
  and count at the start, the Community `Splash` state, the AI level, the cheat `god`, and the
  patch's globals (`patch_globals()`: `Hunger`'s counters, the living counts `Flock` reads).
- **Rules** (named r_*): what the content fixes for the whole battle and the battle rules read:
  the build (Community 1.2 or the Evolution Mod's older exe), the bless and curse divisors,
  the drain and floor of each school, `Row2Def`, and the experimental switches (`bless_once`,
  `undead_poison_immune`, `simultaneous_bonuses`, `strict_initiative`,
  `death_curse_counter`). A net trained on several installs can tell them apart.
- **Cells**: two blocks of 3 rows (front, back, reserve) × 6 columns, the side to move's
  first; each cell has an `exists` flag (the enemy's wide row keeps the original's blocks) and
  the unit standing there: `UNIT` numbers, all 0 for an empty cell. A unit's numbers are its
  stats (current and base, the 13 `Stat`s), HP and its share, its tactical value and worth,
  magic power, the drain, this turn's modifiers, the blessed and cursed flags, the actions
  left, the current initiative, regeneration, bleed, the reserve move, `Suicide`, `Surrender`,
  its role, the AI's role and power, nature, school and direction, the 52 known bonuses, the
  evasion, the drain rule of its type, its place in its side's list (the scan order) and its
  `NoHeal` mark. Never its id: mods and community maps change the units, and a net that knows
  the stats knows any unit.

Complete: every field [`Battle::max_key`] names is in it, except the ones the rules never
read once the battle began (the list, with the reasons, is in `write`'s comment: the names
and the cards' data, the experience's bookkeeping, the pre-simulation's, the off-screen
battles' side records, the deployment's). [`Battle::max_features`] writes the vector; the
schema (every column's name and divisor) is made by the same pass
([`features::schema`]), so the names and the numbers cannot drift apart. A number is
`value / div` clamped to i16 (`div` a power of two; every divisor is 1 since the log scale).
Integer arithmetic only: the same position gives the same vector on x86 and on ARM.

The large numbers are not clamped: the worths, the HP, a unit's tactical value and its AI
power are stored on a log scale, `lg` (16 steps per power of two, integer, 0 for v ≤ 0, at
most 1007), with the suffix `_lg`. The initiative's mean is stored ×16 (`g_mean_initiative_*`).
Every column has divisor 1 now; a value that still leaves i16 is clamped and counted in
`counts.saturated`, which the pilot run must keep at 0.

**Speed.** The encoder writes each position's ~4,800 numbers in one pass and looks up every
fighter's record index once (it was a scan of the fighter list per cell). `features_speed`
(ignored; `cargo test --profile fasttest --lib rules::battle::max_ai::value::tests::features_speed
-- --ignored --nocapture --exact`, with `RAZDOR_DT_DIR` set for real starts) measured 8.2 µs a
position on average over 128 real starts (worst 9.7 µs), one thread; a rollout is about 124 µs.
`the_encoder_keeps_its_output` pins a fingerprint of the vectors, so a faster encoder has to give
the same numbers.

## The labels: `src/rules/battle/max_ai/value/gen.rs`

The run has two phases (A5): phase 1 plays the start games and queues each kept position with its meta; phase 2 labels the queue from one shared list that every thread pulls from, so no thread waits for another's long self-play label. The progress line of phase 2 counts labelled positions.

A **start** is a battle as a game would begin it:

- the demo's: the bench's 24 (`synthetic_battles`), then random ones of the demo's units;
- each install's (`RAZDOR_DT_DIR`, then `RAZDOR_COMMUNITY_DIR/*/install`; a folder that is
  an earlier one's is skipped, as `community-update/install` is `RAZDOR_DT_DIR`'s): the
  bench's sets, the same battles under the same names ([`real_sets_in`]: each map's first
  armies against the Knight's army, map armies of near strength against each other, custom
  battles of the install's units), the Archmage's and the Ranger's armies against the same map
  armies, and random custom battles: 1 to 12 units a side (most 3 to 8), levels 1 to 10 (most
  1 to 6), up to two worn items each, both formations.

Every start is played four ways from its beginning: `oo` (the original's AI on both sides,
what a rollout plays), `mm` («Максимум» on both sides: the self-play; before A1 both sides were the original's AI,
so `mm` was a second `oo` game; `counts.mm_decisions` counts Max's decisions in those games), `mo` and `om`
(«Максимум» on one side against the original's AI: what Max meets in the game), at a node
budget (`MaxBudget::fixed(4, 600)`, the bench's: the same on any machine). Every position
before an action is kept once, by its key, whatever games it was met in. Each kept position
gets, all for the side to move:

| label | what it is | cost |
|---|---|---|
| `rollout_*` | the rest by the original's AI on both sides, scored as the search's leaves are ([`Battle::max_eval`]: ±2⁴⁰ for a win or loss, plus the worth left of each side). Today's judge. | about 0.5 ms |
| `selfplay_*` | the rest by «Максимум» against «Максимум» from that very position, fresh tables for each side, the same budget. Stronger play than a rollout. | about 200 ms |
| `search_*` | that game's first decision's search: its minimax value at the depth completed, the original's pick's score, the depth, the positions spent. | (in the game) |
| `mmpath_*` | the end of a «Максимум»-vs-«Максимум» game that passed through the position: the `mm` game (the lowest-ranked start's, when several passed it) or, for a harvested position, the self-play game that passed it. Same numbers as `selfplay_*`, from that game instead of a fresh one. | free |

Two more things the runs add (A5):

- **Trajectory harvest** (kind bit 16, `traj`, `meta.kinds`): every position a self-play game passes
  after its start, that no kept position has, joins the dataset with its rollout label and its
  `mmpath_*` label from that game's end (the game's trail, from each position's own side to move).
  It plays no game of its own. A candidate found by several games is kept once, with the lowest rank
  (the position it came from, then its step), so the set and the labels do not depend on the threads.
  Its split is its start's. Its meta step is the start's step plus its place in the trail.
- **`RAZDOR_VALUE_SELFPLAY_FROM_PATH=1`** (off by default): a position with an `mmpath` label takes its
  `selfplay_*` from it and plays no self-play game. Off, the games run as before and `mmpath_*` is free.
  The check (pilot2, 7,619 `mm` positions): the `mm` game's end equals the fresh self-play's eval in
  99.96% (3 positions differ; the sign agrees in 99.99%), not 100%: the `mm` game's tables are warm, the
  self-play's are fresh, so the flag stays off unless the owner decides the approximation is good enough.

A label a position does not have is `NO_LABEL` (i64::MIN): `search_*` when the unit to act
has a single move, `mm_eval` when no `mm` game reached the position, `selfplay_*` when
`RAZDOR_VALUE_SELFPLAY_MOD` is above 1 (then one position in that many, by its key, gets a
self-play game: the same ones in every run), and `selfplay_*` of a harvested position (it has
only `mmpath_*`) unless `RAZDOR_VALUE_SELFPLAY_FROM_PATH=1` gives it the path's.

**One copy of each start.** A start is keyed by `max_key` after `begin()` (with the patch's
globals at `START`), so two starts that are the same battle (the same army in two maps, the
same random battle twice) are one: the first copy is kept, and it is held out if any copy was.
`counts.duplicate_starts` counts the dropped copies; `starts.tsv` lists the kept starts as
`key_hex`, install, set, index, split, name, so the search's head-to-head can exclude the
training starts.

**Held out.** The bench's own battles (the demo's 24 and every second of each install's,
which is what `max_bench` plays), every tenth random battle and every fourth of the other
hero classes' are `meta.split` = 1: a net is trained on the rest and measured on positions it
never saw, from the battles M2's benchmark plays.

**The same in any run.** The set of positions and every number in them depend on the config
alone: the battles are deterministic, the searches run on node budgets, every game begins
with the patch's globals as the file has them (`PatchGlobals::START`), every rollout and
every self-play game puts them back, and each side of a self-play game has fresh tables (warm
tables would let a node budget search deeper and change the label). Only the order of the
files depends on the threads' timing.

## Running it

```sh
RAZDOR_VALUE_OUT=/mnt/ai_models/razdor-scratch/value-net/data/<name> \
nice -n 19 cargo test --profile fasttest --lib \
  rules::battle::max_ai::value::tests::generate_the_value_dataset -- --ignored --nocapture --exact
```

`RAZDOR_VALUE_OUT` names a new folder (nothing is generated without it); the rest has the
defaults of `Config::from_env`: `RAZDOR_VALUE_SEED` (20261201), `RAZDOR_VALUE_DEMO` (48
battles of the demo), `RAZDOR_VALUE_RANDOM` (2000 random battles per install),
`RAZDOR_VALUE_KNIGHT_ONLY` (no other hero class), `RAZDOR_VALUE_NO_INSTALLS` (the demo
alone), `RAZDOR_VALUE_DEPTH` and `RAZDOR_VALUE_NODES` (the budget: 4 and 600),
`RAZDOR_VALUE_SELFPLAY_MOD` (1), `RAZDOR_VALUE_THREADS` (the cores less two),
`RAZDOR_VALUE_MAX` (no cap), `RAZDOR_VALUE_SELFPLAY_FROM_PATH` (off; see the labels). A progress line every 15 s, the counts at the end
([`gen::report`]).

The folder: `manifest.json` (the config, the schema, the labels' and the meta's names, the
installs, the parts, the counters), `starts.tsv` (the kept starts, see above), `part-NN.features.i16` and `part-NN.labels.i64` (each
thread's positions, little-endian, in the order it labelled them), `meta.i64` (every position's,
by part then index: the key, the install, the set, the battle, the kinds it was met in, the
occurrences, the step, the round, whose side is to move, the units, the split, `mm_eval`).
About 9.8 KB a position. The datasets stay in the lab folder, never in git.

Perspective: the leaf asks the net from the side to move (its features and rollout numbers, as trained); the score is negated for the searching side when the other side is to move, and the table keeps the searching side's value.

## Reading it

`tools/value-net/dataset.py` (numpy; the lab's venv): the `Dataset` class memory-maps a
folder (its `label`, `feature`, `rows` and `outcome` methods take a column over every
position) and its `stats` function prints a summary:

```sh
/mnt/ai_models/razdor-scratch/value-net/venv/bin/python -I tools/value-net/dataset.py stats \
  /mnt/ai_models/razdor-scratch/value-net/data/<name> --split all
```

## Tests

`src/rules/battle/max_ai/value/tests.rs`, on the demo's units:
`the_feature_vector_is_its_schema` (the names and the numbers come from one pass),
`the_log_scale_is_integer_monotone_and_bounded`, `the_encoder_keeps_its_output` (the fingerprint
of 20 demo positions, both sides to move), `features_speed` (ignored, prints µs a call),
`the_features_see_the_battle_and_the_patch_globals`,
`a_units_numbers_are_in_its_cell`, `the_bench_battles_are_held_out`, and
`the_pipeline_keeps_each_position_once_and_labels_it_as_the_search_does` (two small runs
with different thread counts make the same dataset; every score is a win or loss plus the
worth left; the rollout of a position of an `oo` game is that game's end),
`a_start_met_twice_is_kept_once_and_held_out_if_either_copy_is`. All in
`cargo test --profile fasttest rules::battle::max_ai::`.

## Traps

- The patch's globals are thread-local and a rollout changes them: save them, play, put them
  back ([`gen::rollout_from`], [`gen::selfplay_from`]). A thread that forgets labels the
  next positions with the last game's `Hunger` counters.
- `max_choice_with` with a clock is not a function of the position; the labels use node
  budgets only.
- A battle whose log is on spends most of a rollout formatting it: the lab's battles have
  `log_on` off (`log_on` is not in the key and the rules never read it).
- `mm_eval` is the player's score at the end, negated for a position whose side to move is
  the enemy (`max_eval` is the other side's negated).
- i16: the numbers are only clamped if they leave the range after the scaling above (a unit's
  stats are small; the worths and HP are `lg`). The run counts them (`counts.saturated`) and
  `stats` lists the columns near the bound.

## What M1 must show (the reviewer's gate, 2026-12-01)

Not evaluations a second alone: a fast copy of the rollout is worthless. The net's value is
judged against the outcomes of strong play on the held-out positions (the self-play outcome,
the mm games' ends, the searches' values): win or loss (accuracy, calibration) and the worth
left (the error of the worth margin against the self-play games'), against what the rollout
itself predicts there. Then its speed on one core, in the Rust inference.
