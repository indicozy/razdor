# Flow: the value network for «Максимум» (the lab)

**Status (2026-12-01, M0):** the input's encoding and the dataset's pipeline exist and are
tested; nothing in the game or in the search reads them (the module is compiled for the
tests alone). M1 trains the net, M2 puts it into the search behind a `MaxBudget` field, M3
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
`value / div` clamped to i16 (`div` a power of two: 128 for the worths, 1 for the rest).
Integer arithmetic only: the same position gives the same vector on x86 and on ARM.

## The labels: `src/rules/battle/max_ai/value/gen.rs`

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
what a rollout plays), `mm` («Максимум» on both sides: the self-play), `mo` and `om`
(«Максимум» on one side against the original's AI: what Max meets in the game), at a node
budget (`MaxBudget::fixed(4, 600)`, the bench's: the same on any machine). Every position
before an action is kept once, by its key, whatever games it was met in. Each kept position
gets, all for the side to move:

| label | what it is | cost |
|---|---|---|
| `rollout_*` | the rest by the original's AI on both sides, scored as the search's leaves are ([`Battle::max_eval`]: ±2⁴⁰ for a win or loss, plus the worth left of each side). Today's judge. | about 0.5 ms |
| `selfplay_*` | the rest by «Максимум» against «Максимум» from that very position, fresh tables for each side, the same budget. Stronger play than a rollout. | about 200 ms |
| `search_*` | that game's first decision's search: its minimax value at the depth completed, the original's pick's score, the depth, the positions spent. | (in the game) |
| `mm_eval` | the end of the `mm` game that passed through the position (in `meta`, with the position's other particulars). | free |

A label a position does not have is `NO_LABEL` (i64::MIN): `search_*` when the unit to act
has a single move, `mm_eval` when no `mm` game reached the position, `selfplay_*` when
`RAZDOR_VALUE_SELFPLAY_MOD` is above 1 (then one position in that many, by its key, gets a
self-play game: the same ones in every run).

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
`RAZDOR_VALUE_MAX` (no cap). A progress line every 15 s, the counts at the end
([`gen::report`]).

The folder: `manifest.json` (the config, the schema, the labels' and the meta's names, the
installs, the parts, the counters), `part-NN.features.i16` and `part-NN.labels.i64` (each
thread's positions, little-endian, in the order it met them), `meta.i64` (every position's,
by part then index: the key, the install, the set, the battle, the kinds it was met in, the
occurrences, the step, the round, whose side is to move, the units, the split, `mm_eval`).
About 9.8 KB a position. The datasets stay in the lab folder, never in git.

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
`the_features_see_the_battle_and_the_patch_globals`,
`a_units_numbers_are_in_its_cell`, `the_bench_battles_are_held_out`, and
`the_pipeline_keeps_each_position_once_and_labels_it_as_the_search_does` (two small runs
with different thread counts make the same dataset; every score is a win or loss plus the
worth left; the rollout of a position of an `oo` game is that game's end). All in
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
- i16: a Bastion's or a high level's stats can pass 32767; the run counts the clamped numbers
  (`counts.saturated`) and `stats` lists the columns near the bound.

## What M1 must show (the reviewer's gate, 2026-12-01)

Not evaluations a second alone: a fast copy of the rollout is worthless. The net's value is
judged against the outcomes of strong play on the held-out positions (the self-play outcome,
the mm games' ends, the searches' values): win or loss (accuracy, calibration) and the worth
left (the error of the worth margin against the self-play games'), against what the rollout
itself predicts there. Then its speed on one core, in the Rust inference.
