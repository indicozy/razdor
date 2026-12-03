# Flow: the battle AI

**Read this first.** The battle AI is a set of pure scoring functions on `Battle`
(`src/rules/battle.rs`, section "AI"), copied from the original's code (486bb9 and on,
`docs/reference/original-mechanics/battle.md` §4, §3 for mage targets, §2 for the reserve). It
picks one action for the active unit; it never looks ahead except through `killable`. The
same AI plays the enemy in the player's battles (unless he chose Razdor's «Максимум», §8),
both sides of off-screen battles between AI armies (`src/rules/ai.rs`), the pre-simulation in
`Battle::begin`, and, with two changes, the player's side in Razdor's auto-battle (with
«Максимум» chosen, Max plays both sides of the auto-battle instead, §8). The world-map AI that decides *whether* to fight is a
different thing: `docs/reference/original-mechanics/ai.md` §4 (simulated battles), §10 (AI
against AI).

## 1. Call chain

```
BattleView::advance (computer's turn)          src/ui/battle_view.rs
  └ BattleView::ai_move → Battle::hero_auto_step
       └ auto_step_by(hero) → step_by(hero) → plan(hero) → Plan
                                             └ act_with | move_active | pass   (rules)
Battle::ai_step = step_by(false)               (original AI on both sides)
Battle::auto_play_to_end / hero_auto_play_to_end: begin() then step until the outcome
```

`Plan` is `Act(target, kind)`, `Move(slot)` or `Pass`. `step_by` turns it into a `Step` for
the UI. If a plan fails, `auto_step_by` calls `skip` (the unit passes its remaining actions),
so an auto-battle always terminates (`AUTO_PLAY_STEPS` caps it).

## 2. `Battle::plan`, in order

1. **Reserve** unit → `ai_move` directly (4864e0), a Ghost's cast included.
2. **Retreat** (`ai_retreat`, skipped for the hero's units): a front-row non-warrior with more
   than one action whose AB is not above both its power and AS steps back behind the
   healthiest own front unit, if another own unit stands in front (or it is the side's lone
   mage); with no back cell, the original's edge rule scores the corner front cells.
3. **Melee** (486bb9) on enemy front cells: `dmg × round((R + 1) × M)` (R = the target's
   answer `return_threat`, M = its Manevres, half its negative actions; Community 0-Manevres
   factor `MANEVRES_0_FACTOR` wraps in 32 bits); ×2 if it poisons (`poisons`); a kill
   (`killable`) replaces it with `100 × round(...)`.
4. **Shot** (486f90): `round((power + 1) × dmg × M')`, ×2 poison, ×4 kill, then a back-row
   target is ÷3 (warrior), ×1.5 (shooter) or ×1.75 (mage, halved again for same-nature
   hostile-only casters and single-Manevres ones).
5. **Magic** (`ai_magic`) by school: Life (486bb9: heal the biggest wound not below a quarter
   of the power, not an undead's; or strike), Elemental (`ai_elemental`, 487e99: haste and
   the side's mean initiative), Death (488928, `life_strike_score`). It only picks a cell;
   the cell's own action (heal/bless, strike/curse) is what is cast. Every plan comes from
   `all_options`, so with `bless_once` on (Razdor's rule, off by default) no AI blesses a unit twice a turn (battle.md §4).
6. Hero's side only: a healer/blesser with nothing to cast → `own_cell_plan` (keeps its cell).
7. **Move** (`ai_move`, 489549): back-row pure warrior steps forward (support score); front
   row scores columns by nearby enemies (and may pick an ally's cell to heal/bless); reserve:
   mages tend the most wounded reserve unit, warriors come out (front 2, back 1), others to the
   nearest back cell (Community skips column 0 with 6 columns). The AI **never** moves into
   the reserve. Nothing scores → `own_cell_plan` (self-cast or pass).

The picker `Battle::pick` (4860cc): rows front to back, columns in `Formation::col_order`,
the first **strictly** higher score wins, 0 or less never does. Ties go to the earlier cell;
this ordering is why a seemingly equal choice differs between columns.

## 3. Inputs the AI reads

- `Fighter::ai_power` / `ai_role` (`ai_power_role`, 4836cc): the best of AB, AS, MP plus a third
  of the other two; mage if MP ≥ ⅔ of it, else shooter if AS ≥ ⅔, else warrior. Set once in
  `begin` from the setup's stats.
- `physical_damage`, `strike_power`, `hits_to_kill` — the same damage code as the real action.
- `Battle::ai_level` (`set_improved_ai`): 1 normal, 2 "improved enemy AI" (`OptValue9`), 0
  between AI armies. With 2 (or the player's side at 1) `killable` counts all actions left
  (`HP ≤ actions × dmg`), else one blow.
- `mean_initiative` per side (turn start), for the Elemental school.
- Stale records (`set_side_records`, `stale_reads`): the original's killable test reads a
  wrong-side record; off-screen battles keep their static sides' old HP. Razdor reproduces this
  for the AI's simulated battles and fixes it for the battle on screen (comment in `killable`).

## 4. Hero auto-battle (Razdor extra, main only)

Commit a375a60. `plan(hero = true)` applies to the player's units only: no `ai_retreat`, and
a friendly caster with nothing to cast stays put. Everything else is the original's AI, and
the enemy always plays by it (`hero_auto_battle_leaves_the_enemy_to_the_original_s_ai`). It
is what Q (quick battle) and W (watch) use in `BattleView` unless «Максимум» is chosen (then
Max plays both sides there, §8 "Auto-battle"); AI-vs-AI, the pre-simulation, the
difftests and the cheats use `auto_play_to_end` / `ai_step`.

## 5. Off-screen battles (world AI)

`src/rules/ai.rs`: `fight` builds a `Battle` between two `Side`s (units, defence, strength
defence, bare strengths), `set_simulation`, optionally `skip_prediction`, auto-arranges both
sides, `set_side_records`, `begin`, then steps to the end; `simulate` wraps it into a
`SimResult` and caches by a `SimKey` (FxHash). The world AI's scores come from there
(`ai.md` §4). Changing anything in the battle AI changes the world AI's choices too —
run the real-maps AI test (`src/rules/ai/real_maps.rs`, needs `RAZDOR_DT_DIR`).

## 5b. The world AI's planner floods (threads)

The world AI's plan (`Game::ai_plan`, `src/rules/ai.rs`, §7 of `ai.md`) is one flood over the
map, and on big maps it is most of the AI's time (about 90% on the 200² bench). `ai_plan` builds
the flood's inputs (costs, multiplier map, seeds, the cells to erase), dispatches the flood to
`src/rules/ai/flood_pool.rs` and returns; the arrival rules go on. The flood depends only on those
inputs, which are fixed at the plan, so the result is the one the serial planner gives, whatever
the timing:

- A **join point** writes a plan into its army (`Game::settle`, `settle_index`, `settle_all`)
  before anything reads or writes that army's path, countdown or facing: the army's own next step
  (`ai_start`), another army's plan that erases its next cell (the plan's cell list),
  `army_beaten`, `ai_respawns`, the contact and building countdown resets, `armies_snap` and the
  end of `ai_move` (no plan is pending between ticks, so none is saved).
- A moment's planners (all the armies whose step ends at one centi-minute, often dozens on the
  bench) run on the workers while the arrivals of that moment go on. Their floods take the
  inputs as the serial planner had them at each plan: the wander draws and battles of the
  arrivals before are already in.
- Threads, per tick (`flood_pool::threads_for_tick`, `flood_pool::policy`): the count is set at
  the start of each AI tick (`ai_move_begin`, `flood_pool::set_threads`) from the moving average
  of the plans the earlier ticks made (`PendingPlans::load`: each tick counts half; 0 on the
  first tick, so the first plans are made on the calling thread).
  - Whole-map flood (`fast_ai` off): `round(log2(plans × cells / 1e5))`, clamped to
    `min(7, cores − 1)`. The work is the flood's cost (8.8 ns per cell per plan) in units of 1e5.
  - Window flood (`fast_ai` on, §5c): at most 6 threads on a side of 200 or less, 4 up to 400, 2
    above, and at most one per three plans. The caps are where the window's hand-off to a worker
    stops paying (0.35 ms a plan whatever the map; the bench's thread-policy runs, 2026-11-04/05).
  - `RAZDOR_PLAN_THREADS` sets the count instead (0 for none; at most 7). No threads on wasm,
    below `MIN_CELLS` (40 000 cells), or with one core.
  - The pool starts its workers once (`flood_pool::workers`, at most 7). A tick that wants fewer
    sets the others asleep (`ACTIVE`), so no thread starts or stops per tick. A caller that needs
    a result no worker has started runs it itself.
  - Test: `policy` is a pure function (`the_whole_map_policy_is_log2_of_the_work`,
    `the_window_policy_caps_by_side_and_plans`, `the_policy_never_exceeds_the_cores_or_the_pool`).
    The thread count never changes a result: `ai_fingerprint` is the same with any count.
- The pending plans are at most `max_in_flight()` (2 per worker, plus 2); the oldest is written
  first when more are made.
- Test: `ai_fingerprint` is identical with the threads on and off (the baseline in
  `docs/flows/testing-and-tools.md`); `pooled_floods_are_the_inline_ones_in_any_order` checks
  the hand-off. Any new code that reads or writes an army's path during `ai_move` must settle
  that army first.

## 5c. The world AI's experimental planner («Ускоренный ИИ», off by default)

One switch, `fast_ai`, in `experimental-rules.md`. With it off the planner is §5b's whole-map
flood, bit for bit (`ai_fingerprint`). `ai_plan` makes the plan's `Search` from the rules and the
map's size (`ai::search_for`: the window only from `window::MIN_CELLS`, 300×300, the A* always),
and `flood_pool::compute_routed` takes the route, in this order:

1. **Direct** (`ai::direct`): exactly one distinct seed cell after the flood's own filter (not on
   a closed cell, not the army's cell) and not erased. A* from that cell back to the army, with
   the flood's objective (each cell entered is charged its cost × multiplier × the step weight;
   a closed army cell costs 1; erased cells closed except the target), heuristic the least
   positive static cost × the octile weight bound, less the last step's saving. No path gives no
   direct plan. An army on an erased cell stands (an empty path), as the descent does. The test
   `a_star_path_costs_the_optimum` checks the cost against a plain Dijkstra on random maps (both
   grids, erasures and closed cells).
2. **Window** (`ai::window`, maps of 300×300 cells or more only): the flood inside a square of
   radius 64 around the army (`window::RADIUS`, clipped to the map): the multiplier map is closed
   outside it, a seed outside moves to the window's cell nearest to it (the clamp to the box, or
   the nearest open border cell when the clamp is closed; dropped when the border has none),
   valued at its value plus its octile distance × `step_estimate` (twice the median passable cost
   of a sample of at most 4096 cells). The erasures and the descent are as §5b.
3. **Exact**: the whole-map flood (§5b).

Route 1 falls back to 2 or 3 when it makes no plan. The window's and the direct plan's inputs are
fixed at the plan like the flood's, so §5b's join points and worker threads apply to both
unchanged (`flood_pool::dispatch` takes the `Search` in its `PlanInput`). Measured: the window is
10–20% slower than the flood on the 200×200 map «Другой берег», hence the size gate.

Tests: `faster_ai_sets_the_planner_searches` (the mapping and the size gate),
`the_default_search_is_the_whole_map_flood`, `the_window_switch_plans_inside_its_box`,
`the_direct_switch_routes_a_single_target_by_a_star` (routes and fallbacks), `window.rs` (bounds,
closing, seed moves, closed clamps).
Bench: `RAZDOR_BENCH_RULES=fast` on `bigmap_ai_bench` (the switch for the bench's playthrough;
none by default).

## 6. Traps

- Scores are integers with the original's rounding (`experience::round_half_even`) and 32-bit
  wrapping where the exe wraps; do not "clean up" to floats.
- The AI must stay deterministic: the difftests replay recorded battles action by action
  (`rk1_battle_by_actions`), and the AI cache assumes the same inputs give the same battle.
- A plan the rules refuse (`act_with` error) silently becomes a skip in auto-play; in
  `ai_step` it returns `None` — check both when a unit "does nothing".
- The player reported supports "running to the reserve" in auto-battle: it was `ai_retreat`
  stepping them to the back row; the AI never enters the reserve itself.

## 7. Tests

`src/rules/battle/tests.rs`: `row30_ai_leaves_the_reserve_and_never_enters_it`,
`auto_battles_terminate_deterministically_and_never_use_the_reserve`,
`hero_auto_battle_keeps_a_front_row_blesser_in_its_cell`,
`hero_auto_battle_leaves_the_enemy_to_the_original_s_ai`, `real_armies_auto_battle_terminates`,
`row2_the_battle_ais_never_bless_a_unit_twice_a_turn`,
`report_death_casters_heal_the_knight_to_the_last_turn_and_max_too_on_the_map` (install).
With «Максимум»: `max_plays_both_sides_of_the_watched_and_the_quick_battle` (`src/ui/battle_view.rs`),
`max_plays_the_hero_s_side_of_the_quick_battle_better` (`src/rules/battle/max_ai/tests.rs`),
`max_sacrifices_a_unit_for_a_proven_win_only_in_a_quick_fight`,
`max_sacrifices_nothing_in_a_quick_fight_without_a_proven_win` (`src/rules/battle/tests.rs`),
`max_never_steps_into_the_reserve` (synthetic, both sides) and `max_blunders_over_the_battles_to_the_end`
(install and demo, the `Blunders` tally: the reserve asserted, the idle decisions with a damaging
strike printed) in `src/rules/battle/max_ai/tests.rs`.

**The benchmark** (`src/rules/battle/max_ai/bench.rs`, 2026-10-20): «Максимум» judged by numbers,
so a later change (a tempo-aware score, a model of the player) is compared with the last
release, and a fixed bug cannot come back silently. The battle set is fixed: the demo's 24
battles, then every second of the install's battles (`real_sets`: each map's hero battles, map
armies of near strength, custom battles; 88 battles in all with the install). Each battle is
played to its end five ways, Max on the enemy's side and on the player's (each against the
original's AI, and against the focus-fire player of §8) and the original's AI on both sides (the
baseline). Node budget only (4 actions
ahead, 600 positions), so the numbers are the same on every machine. Per game: winner, turns,
each side's worth left, Max's reserve steps and idle decisions (a pass, a step or a refused
plan while a damaging strike was open, of which a kill), and the decisions.

- `max_bench` (ignored; about 10 s with the install, release): prints the summary (Max's and
  the original's wins, turn-limit endings, worth kept and taken, blunders per 1000 decisions)
  and each battle whose record differs from the baseline. Run it with `--ignored --nocapture`:
  `cargo test --release max_bench -- --ignored --nocapture --exact rules::battle::max_ai::bench::max_bench`.
- `max_bench_does_not_regress` (in every `cargo test`; ~1 s without the install, ~6 s with it,
  on the demo's 24 battles and every fourth install battle): fails when Max wins fewer games
  than the baseline did, keeps more than 10‰ less worth on average, or a game has more reserve
  steps, retreats (a front-row step to the back row while a damaging strike was open) or idle
  decisions than its baseline record. A battle the baseline lacks fails too.
- The baseline is `src/rules/battle/max_ai/bench_baseline.json` (numbers only, one battle per
  line). Update it only for an intended improvement, after reading `max_bench`'s diff:
  `RAZDOR_MAX_BENCH_WRITE=1` with the same command rewrites the battles it ran (the others
  stay). Never to make a failing check pass.
- First baseline (2026-10-20, current main, with the install): Max wins 102 of 176 games (58%)
  against the original's 88 (50%) of the same games; 6 turn-limit endings (the original's 0);
  worth kept 380‰ (the original's 313‰), taken 677‰ (687‰); reserve steps 0 (0); idle with a
  damaging strike 77 of 1926 decisions, 40‰ (the original's 6 of 1661, 3.6‰), of which a kill
  open 19 (the original's 0): see `docs/OPEN_QUESTIONS.md`.
- With the tie-break (2026-10-20; the baseline rewritten): Max wins 103 of 176 games (58.5%),
  turn limit 6, worth kept 380‰, taken 679‰; 1861 decisions: idle with a damaging strike 54
  (29.0‰), of which a kill 17 (9.1‰). Same battle set; the bench's wall time 6.6 s → 6.7–6.9 s
  (within its noise, about +4%).
- With the blunder categories (2026-10-20; the baseline rewritten, the AI unchanged): the idle
  decisions split into a retreat (a front-row step to the back row) and another step, a pass or
  a refused plan. Max: 18 retreats (9.7‰) and 36 others (19.3‰) of 1861 decisions; the
  original's AI: 6 retreats (3.6‰) and 0 others. The retreats are the #1037 report (a full-HP
  front-row unit stepping back next to its healer, then forward; the second video's pass is
  among the others). Two fixes were measured and not kept (§8 "Left out, measured").
- With the focus-fire opponent (2026-10-20, §8 "Left out, measured" (f); the model off, the
  baseline rewritten with both opponents): against the original's AI Max wins 102 of 176 games,
  worth kept 374‰, taken 677‰, 1809 decisions, retreats 5, idle with a damaging strike 26 (kill
  14). Against the focus-fire player, the same battles: wins 103, kept 370‰, taken 685‰, idle 35
  (kill 18), retreats 6, 1809 decisions. Search nodes 306k and 330k; the bench's wall time 16–18 s
  on the loaded E-cores (not comparable with the earlier figures).
- With the retreat rule (2026-10-20, candidate B of §8; the baseline rewritten): Max wins 102
  of 176 games (the baseline 103), worth kept 374‰ (380), taken 677‰ (679); retreats 5 (18),
  all five the original's own retreats (§8); idle with a damaging strike 26 (54), of which a
  kill 14 (17); 1809 decisions (1861). Same battle set, 88 battles.

- **The lab** (`src/rules/battle/max_ai/lab.rs`, `src/bin/razdor-maxlab.rs`, analysis only, 2026-12-01):
  `fallback` replays a record with «Максимум» on the enemy side with its recorded moves and, at each
  one, runs the search at a node budget (the choice, the original's, the Campaign fallback, the
  search's value before it); `h2h` plays each start to its end with `orig` or `max:N` on either side
  (one game per orientation). Both are deterministic (node limits at the game's depth, one thread).
  `tools/stats/maxlab_summary.py` pairs the games (McNemar, worth deltas, per map and install).
  Candidates (lab only; `lost` is the game's since 2026-12-01; `max:N` takes `:lost` and/or `:human`): `lost` plays, on a lost
  position under Campaign stakes, the root move with the best exact depth-1 rollout (ties: the original's
  order) instead of the original's choice (`MaxBudget::lost_play`); `human` makes the rollouts' heal target
  the ally with the lowest HP share and the curse target the enemy with the most tactical value per HP
  left, where the original AI heals or curses, the pass unchanged (`max_ai/human.rs`,
  `MaxBudget::rollout`; the rules are derived on half of the installs and checked on the other half with
  `tools/stats/max_human_rules.py`). `razdor-maxlab choices` dumps the heal, curse and pass decisions.

## 8. «Максимум» (Razdor extra, main only)

The owner's request: a third battle AI strength, as strong as possible, for the computer's
side of the battles the player plays. A deviation: never on `dt-original`, off by default;
the original's AI above is untouched and still plays everything else (off-screen battles,
the pre-simulation, the world AI's simulated battles, the rollouts below). With Max chosen,
the hero's auto-battle (Q, W) is Max's on both sides ("Auto-battle" below).

```
BattleView::advance, every frame (Battle::max_ai set, a human plays the other side)  src/ui/battle_view.rs
  └ max_think_ahead (once per moment) → MaxThinker::think_ahead: the next decision's position
       (now, or after the player's expected reply) → worker thread (patch globals copied in)
            └ Battle::max_choice_with(budget, Some(&tables), Some(&control)) → MaxReport
BattleView::ai_move (computer's turn) → max_move → MaxThinker::poll(battle)
  same position's search → its answer (or Thinking for a few frames); else a new search
  → Battle::play_max_move(choice) → Step (as hero_auto_step's)
```

`src/rules/battle/max_ai.rs`:
- **Moves** (`max_moves`): every cell action of the active unit (`all_options`, the same as
  the clicks), every step (`moves`), a pass. No step *into* the reserve, for either side (the
  2026-10-20 report, #1034): the original's AI never enters it (battle.md §2), and a unit in the
  reserve cannot be hit, so the worth left scores it well while the manoeuvres it loses to go in
  and out, and the damage it does not deal, are not seen (the search's leaves count only the
  worth left). Leaving the reserve stays a step. Before the fix the demo's battles and the
  install's gave 20 such steps in 1758 decisions (7 in 24 demo battles, the first found). The
  search's opponent model uses the same list, so it is no more blind there. `max_order` puts the
  original's pick (`plan(false)`, or a skip when the rules refuse it, as `auto_step`) first,
  then hostile actions by damage in tactical worth (a kill counts its worth again), heals,
  blessings and curses, steps, the pass.
- **Retreat rule** (2026-10-20, the #1037 report; `max_moves(id, own)`, `root_pick`,
  `root_alpha`): while the searching side's unit has a damaging strike open (a hostile
  action with damage, the bench's "idle with a damaging strike"), a step from the front row
  to the back row is not among its moves; the opponent's model keeps every step. At the root
  a step or a pass is chosen only if it beats the best damaging strike by a unit's worth
  (`unit_worth`, the smallest unit's tactical value × 1000‰); the original's pick is always
  allowed, and the tie-break and the Safety floor apply to the allowed moves as before. With a
  strike open the root's windows are per kind (`root_alpha`), so the strikes' and the steps'
  scores that matter are exact and the choice is the same with threads
  (`threads_never_change_the_choice_at_a_fixed_depth`). The original's own retreat (its
  pick: a wounded shooter or mage, which its AI does step back) stays the first move, since
  the Safety tests (`max_beats_the_original_on_*`) need the original's choice as the floor:
  the bench's 5 retreats are those. The forced-win proof of a quick fight searches every
  action, as before.
- **Search**: alpha-beta minimax over clones of the battle (`Battle` is `Clone`, no
  randomness); a node maximises when a unit of the searching side acts, minimises otherwise,
  in the battle's own turn order (several actions of a unit in a row are several plies).
  Iterative deepening; the deepest completed iteration decides; `MaxBudget` is a time
  (`MAX_AI_BUDGET`, 150 ms) or, in tests, a node limit (deterministic).
- **Leaves** (`Search::leaf`): a rollout, the rest of the battle by `auto_step` on both sides,
  scored by `max_eval`: ±2⁴⁰ for a win or loss, plus each side's worth left (tactical value ×
  HP share), the searching side's minus the other's. Past `ROLLOUT_PLIES` the leaf is scored
  as it stands.
- **Safety**: at the root the original's pick is searched first and replaced only by a strictly
  higher score. After depth 1 (exact: one rollout per move) only the moves whose rollout scores
  at least the original's stay in the search. Against the original's AI every decision then
  keeps at least the score the previous one expected, so Max never ends a battle below what the
  original would have (the harness asserts it).
- **Tie-break toward damage** (`Battle::tie_pick`, 2026-10-20, the owner's "tempo in the score"
  experiment): the score has no tempo, so a pass, a step or a move that deals nothing this turn
  tied with the strike that does. At the root, the moves whose exact scores are within
  `TIE_PERMILLE` (100‰) of a unit's worth of the best, and not below the original's, are tied;
  the one that takes the most worth at once (`worth_taken`: the damage in worth, a kill counting
  the target's worth again, as `max_order`) is played, the original's order on a tie. The window
  of the root's moves sits a slack below the best, so the scores in the tie come out exact
  (serial and threaded alike). The leaves keep their score. Measured on the benchmark (§7):
  10‰ (1% of a unit) left Max idle more (83 decisions, 22 with a kill), 100‰ gave Max 103 of
  176 wins, the idle decisions 77 → 54 and the kill ones 19 → 17, worth kept 380‰ (unchanged), the
  decision count 1926 → 1861; 300‰ also passed (50 idle, 16 with a kill) but kept 378‰ and took
  692‰ (677‰).
- **Left out, measured** (the same benchmark; numbers in the commit): (d) no front-row step to
  the back row for a unit with a damaging strike open (candidate A: the step is dropped from
  Max's own moves only, the opponent model unchanged): the retreats went 18 → 0, but Max's
  idle decisions with a strike open rose 54 → 110 (kill ones 17 → 67) and its wins 103 → 102.
  (e) A plus, at the root, a step or a pass that does not beat the best damaging strike by a
  unit's worth (candidate B): retreats 0, idle 54 → 39 (kill 14), worth kept 380 → 374‰,
  decisions 1861 → 1792, but wins 103 → 102 (one battle, a Max enemy that now loses). Kept
  (the owner's decision, 2026-10-20: one game of 176 for the retreats) as the Retreat rule
  above, with one change from the measured form: the original's own retreat is not dropped
  (the Safety tests fail when it is: Max then ends below the original's score in a battle).
  Measured with that change: retreats 5, idle 26 (kill 14), decisions 1809, wins 102. (b) a per-ply discount of
  the worth part (a gain sooner, a loss later scores higher; 10 or 100 per ply)
  changed 2 battles and made the kill-idle count 21 (19); with the tie-break it helped less
  than the tie-break alone. (c) turn-limit pressure on the cut leaves (the computer's own worth
  shaded toward the loss within 4 or 10 turns of the limit, when it is not ahead in worth)
  changed nothing, at the bench's 4-action budget and at 12: no leaf ever sits past
  `ROLLOUT_PLIES` there, so the branch never decided a move. Not measured at the game's clock
  budget (`OPEN_QUESTIONS.md`).
- The Community patch's globals (thread-local) are saved and put back around every simulated
  action; the worker thread starts from a copy of the screen's. The battle's own state is
  never touched (`max_choice` takes `&self`).
- **Caster guard** (experimental, the 2026-10-31 report 1459: the archmage and the saint stood
  where an enemy knight killed them at once; `Battle::guard_moves`, `Battle::caster_exposed`,
  `MaxBudget::guard`; the switch «Бережёт магов» (on by default), `Settings::max_guard` → `Game::max_guard`
  → `Battle::set_max_guard`, off by default, see `experimental-rules.md`). At the root, a move
  of the searching side that leaves a caster of its side (role Mage: mages and healers) in a
  cell where one action of an opposing unit deals lethal damage is dropped, when the caster was
  not exposed before the move and some move leaves none exposed. The original's pick (the first
  move) stays, so the Safety floor holds, and a position with no safe move keeps all moves. The
  search below the root is unchanged, and the tables do not see the switch (the filter is a
  root-only move set). Measured on 80 custom battles of the install's units (both sides, Max on
  each): casters of Max's side killed 93 → 91 of 215, Max's wins 87 → 87 of 160, the mean time
  per decision 2.79 → 2.54 ms (noise). Measured on the bench (`max_bench`, `RAZDOR_MAX_GUARD=1`):
  wins, worth kept and the decision count unchanged (see the table of §7). With the guard off,
  the steps that leave a caster exposed are 47 of 927 for Max on the enemy's side and 145 of
  1039 for the original's AI on the same 80 battles (the scan of 2026-10-31). The test
  `max_guard_keeps_casters_out_of_a_lethal_hit` (install battles 46 and 71 of `custom_battles`
  seed 99) fails with the filter removed.
- **Tables** (`max_ai/tables.rs`, `MaxTables`, one per battle in the `MaxThinker`, shared by
  its searches): positions are keyed by `Battle::max_key`, a 128-bit hash (two 64-bit
  multiply-mix streams, `Mix128`, fed word by word as `Hash` writes them, no byte buffer) of every field of `Battle` and `Fighter` that the future depends on (the fields are
  destructured by name, so a new field does not build until it is placed), the patch's globals
  and the searching side. The transposition table holds, per position, bounds of its score at
  up to three (depth, leaf class) pairs and the best move; the leaf class is the distance from
  the root when the subtree reaches past `ROLLOUT_PLIES`, else one class for all. The rollout
  cache holds each rollout's score under the key of its start and of its first positions
  (`ROLLOUT_KEYS`). Both are two generations (`Gen`): a full new generation replaces the old
  one, at most about 40 MB in all.
- **Same choice with or without tables**: at the root the order is the search's own (the
  original's pick, then the previous iteration's best), never the table's; inside the tree
  the table's best move is only tried first, and its bounds are used only at the same depth
  and leaf class (or from an uncut search) and only when they settle the window. Alpha-beta
  gives the same score inside the window whatever the order, so the choice of a search to
  depth d is a function of the position alone (`tables_never_change_the_choice_at_a_fixed_depth`).
  The clock only decides how deep the search gets; the uncut stop (all lines ended) only stops
  when every deeper depth gives the same answer. So pondering or warm tables can only let a
  decision reach a greater depth within its time, never change what a given depth picks.
- **The turn limit** (the 2026-10-18 report): a battle that reaches it is the player's win, and
  Max's opponent model is minimax, so once the search reaches the limit (a few actions before
  it) Max may see every move lose and play for the worth left, leaving the original's choice:
  a Death caster left a DeathCurse knight unhealed on turn 24 of 25, since the hero could hit
  a healed one for free but not an unhealed one without dying. The original's AI reads no
  turn counter and always heals there. Since the stakes rule (next) a battle on the map keeps
  the original's heal; a quick fight still plays it by the worth left.
- **Stakes** (`MaxStakes`, Razdor's rule, the owner's decision of 2026-10-19: "if it's just a
  quick fight and not the campaign, there's no need to avoid sacrificing units for the sake
  of a quicker finish, if 100% sure"). `Battle::max_stakes` is `Campaign` for every battle
  (the map's, from `Game::start_battle`, and the tests') and `Quick` only for «Свой бой»
  (`custom::Session::start_round`); it is read in `max_choice_with` after the normal search,
  for whichever side Max plays (the enemy, the player's side of Q and W):
  - `Campaign`: when the deepest iteration scores the choice a loss (at most −2³⁹: every line
    loses against the best reply), the original's choice is played instead. Wins are already
    ranked by the worth kept (`max_eval`). A proof of the loss with no rollouts was tried and
    left out: the report's position needs 8 actions and ~540 000 positions.
  - `Quick`: when it scores a win (at least 2³⁹), `Search::forced_win` looks for a proof:
    iterative deepening over every action of both sides from all the root's actions, no
    rollouts, no tables (only a per-position best move for the ordering), a line scoring only
    when the battle ends on it, a win less per action it takes (`FORCED_PLY`); up to
    `FORCED_DEPTH` actions and `FORCED_NODES` positions (4 times a node budget's at most,
    `FORCED_SHARE`), the clock ignored. The first depth whose best move scores a win proves
    it whatever the other side does; that move (the fastest win, then the most worth left) is
    played even if it costs Max's own units. No proof: the normal choice.

  Measured with the harness's custom battles set to `Quick` (by hand): the same wins as before
  (synthetic 28 of 48, the install's custom battles 23 of 40), worth left 0.41 / 0.50 (0.42 /
  0.50 before), the median decision 5–6 ms instead of 2–3 ms.
- **Early exit**: a single action (a pass) is played without a search; the search stops when
  every line ended within the depth (the battle's end proven either way) or only the original's
  choice is left after depth 1 (`MaxReport::settled`).
- **Thinking ahead** (`max_ai/ponder.rs`, `MaxThinker`): `think_ahead` after each moment of the
  battle starts the next decision's search on a worker at once: the position itself when the
  computer's unit acts next (during the last action's animation), else the position after the
  player's expected moves (the table's best move, or the original AI's), so the answer is ready
  if he plays it. `poll` (the battle needs the move) uses that search when its key matches the
  battle's, else stops it and starts one for the real position (the tables keep what it found).
  The search ends `MAX_AI_BUDGET` after it began, or at once if it began that long ago (the
  deepest completed depth decides); unasked, it stops at `PONDER_LIMIT`.

- **Copies** (profiled with perf on the E-cores: rollouts ~88% of the time, the keys ~25%,
  allocations ~15%): the key hash is `Mix128` (streamed, no byte buffer; before 2026-12-01 it was MurmurHash3 x64 128 over a buffer, which cost +25% instructions when streamed) and leaves out what
  the rules never read; the search copies positions into the buffers of old ones
  (`Search::scratch`, one per distance from the root, and one for rollouts) with `clone_from`,
  which `Battle`, `Fighter` and `Stats` implement by hand (`src/rules/battle/clone.rs`) to
  keep their buffers; the search's thread is `i18n::set_silent`, so the log lines of the
  positions it tries are not formatted. A real make/unmake (undoing an action) is not done:
  an action touches most fields of the battle through the Community effects, and the copies
  into old buffers cost less than the undo records would. Results are identical
  (`copies_into_old_buffers_are_exact_and_the_search_changes_nothing`).

- **Cut rollouts** (`MaxBudget::short_rollouts`, off): a rollout of a leaf past the root's
  children stops from `SHORT_ROUNDS` rounds in once one side holds `SHORT_SHARE`‰ more of the
  worth left, and is scored by `Battle::max_static` (the win, and the winner's worth left by
  Lanchester's square law √(W² − L²/4)). The constants are fitted by the ignored
  `fit_the_static_evaluation_of_cut_rollouts` on rollouts from the harness's positions (real
  armies, custom battles, the demo's): 1 round in at 500‰, the side ahead won every one; at
  300‰ it is right only 97% of the time. Measured off: the rollouts are short (~27 actions)
  and only ~7% of their actions are saved, so it gave ~20% more positions a second but no
  greater depth and a little less worth left; the harness turns it on with
  `RAZDOR_MAX_SHORT_ROLLOUTS`.

- **Threads** (`MaxBudget::parallel`, the game's; `Search::root_parallel`): each iteration's
  root moves are taken in turn by `max_threads` threads (the owner's limit of 4, one core left
  free, at least 1), which share the tables (16 shards behind mutexes). The best so far is the
  highest exact score with the lowest index; a move after the best is searched with alpha at
  the best's score, one before it with alpha one lower, so a score above alpha is exact and
  one below cannot win: the result is the first move with the highest score, the sequential
  search's, whatever the timing (`threads_never_change_the_choice_at_a_fixed_depth`). An
  iteration counts only when every root move completed. A node limit needs one thread (the
  tests' budgets are serial).

- **Auto-battle** (the 2026-10-18 reports; `BattleView::max_plays`, `Battle::max_play_to_end`):
  before, Q and W fell back to the hero's auto-battle (the original's AI) on *both* sides
  even with Max chosen, so the enemy got weaker the moment the player handed his side over
  (Eisenwald: playing the same moves himself he lost to Max's garrison, watching he won) and
  his own units were played by the original's AI (the owner: "it loses my units"). Now Max
  plays every side the computer plays: W uses one `MaxThinker` per side (the acting side's
  thinks ahead, the other rests); Q runs `Battle::max_play_to_end` at `MAX_QUICK_BUDGET` (a
  node budget, so the same battle always ends the same way) on a worker thread, the window
  standing still with the clock pointer until it lands (`BattleView::quick_waits`). Max's
  model of the other side stays the original's AI (its rollouts), also when Max plays it.
  Measured by `max_plays_the_hero_s_side_of_the_quick_battle_better` (`RAZDOR_MAX_ALL_SETS`:
  the install's 128 positions, Max at 600 positions per decision), the player's wins and
  worth left:

  | player's side vs enemy | wins | worth left |
  |---|---|---|
  | hero's auto-battle vs original's AI (Q before, with or without Max) | 44 (34%) | 0.17 |
  | hero's auto-battle vs Max (what the player's own side faced) | 35 (27%) | 0.14 |
  | Max vs Max (Q and W now) | 54 (42%) | 0.27 |
  | Max vs original's AI | 61 (48%) | 0.30 |

  With the stakes rule (2026-10-19; these battles are the map's, `Campaign`) Max keeps the
  original's choice in lost positions and gambles less: hero's auto-battle vs Max 36 (28%),
  0.16; Max vs Max 52 (41%), 0.27; Max vs original's AI 59 (46%), 0.29. In
  `max_beats_the_original_on_real_armies` Max wins 151 of 256 (154 before) against the
  original's 128, worth left 0.37 (0.38); on the synthetic battles 26 of 48 (28), 0.40 (0.42).

  2000 positions per decision gave 55 wins and 0.27 at 2.7 times the time, so the quick
  battle keeps 600 (about 0.8 s a battle on one loaded E-core). Max's search itself is
  unchanged: against the original's AI it plays as before (`max_beats_the_original_on_real_armies`).

  Lost position (2026-12-01): in a lost Campaign position «Максимум» now plays the best depth-1 rollout
  move (`LostPlay::BestRollout`) instead of the original AI's pick; measured +0.5% wins, 28:3 paired,
  p<0.0001 (the lab's `lost` candidate). `MaxBudget::fixed` keeps the original's pick, so the benchmark
  is unchanged.

  **Mop-up heal** (`max_ai/mopup.rs`, backlog 1716, Razdor's own rule): in a Campaign battle, when
  one enemy is left and no enemy heals, Max holds its last hit if the enemy's hit is below our
  healer's heal and not lethal, so a healer with a heal above 0 gets the turns it needs to heal the
  hurt units first. For the player's side there is no round limit: the owner's decision (2026-12-04),
  "no cap; if the game lasts longer than 25 rounds they will still win". The enemy's side keeps three
  rounds before the turn limit, because reaching the limit alive is the player's win (battle.md §5),
  so an enemy that holds into the limit would lose. It shows as idle passes in the bench (idle with a
  damaging strike); the baseline was updated for it on 2026-12-04, as the owner approved.

  **Long quick battles** (#18, 2026-10-19: a lone level-13 knight against a 12-unit peasant
  gang with healers, to the turn limit, the window stood still for 10 s on a 7800X3D). The
  cost is decisions × 600 positions × rollouts, and a rollout plays the rest of the battle:
  big armies that fight long are the worst. Probed on 120 custom battles of the install's
  units (up to 12 a side): 23 fighters for 24 rounds took 10.5 s on a quiet E-core (296
  decisions, 411 positions, 177 rollouts played and 126 found in the cache per decision),
  others 5–12 s. `MAX_QUICK_BUDGET` now sets `MaxBudget::prefetch`: at a node whose children
  are all leaves to roll out, `Prefetch` hands them to `max_threads() − 1` threads, which play
  and roll out the leaves into the rollout cache while the search, still on one thread,
  takes the children in turn (and rolls out untaken ones while it waits for a thread). A
  rollout is a function of its position, so every score, the positions counted and every
  choice are the same as before (`prefetched_rollouts_change_no_decision`); the search's
  thread plays about 2 of the 177 rollouts itself when the cores are free. The same battle:
  about 5 s on 3 E-cores (`a_long_quick_battle_keeps_to_its_time`, 8 s ×
  `RAZDOR_PERF_BUDGET_SCALE`). The rest of the time is the search's own positions and the
  leaves of the cut nodes it needs at once.
- **The player model** (2026-10-20, step 2 of the #1037 work; not kept, the switch stays off).
  The side Max faces plays the focus-fire policy (`Battle::greedy_move`: the damaging action that
  takes the most worth now, a kill counting the target's worth again, ties to the original's
  pick, the original's pick with no damaging action) in Max's rollouts (`rollout_step`,
  `MaxBudget::player_model`, the table keys salted by `MODEL_SALT`). The minimax plies and Max's
  own rollouts are the original's. Measured on the bench (`RAZDOR_MAX_PLAYER_MODEL=1`, the
  baseline's numbers in brackets): against the original's AI wins 101 (102), worth kept 372‰
  (374), idle 25 (26), kill 10 (14); against the focus-fire player wins 103 (103), kept 374‰
  (370), taken 685‰ (685), idle 24 (35), kill 10 (18), decisions 1826 (1809); search nodes +7%
  and +0%, the bench's wall time 23 s (16 s, +43%, under load). The keep rule (wins against the
  focus-fire player up, against the original's not lower, worth kept not more than 10‰ lower,
  time not more than +15%) fails on the wins against both opponents and on the time: the model
  stays off, and the focus-fire opponent stays in the bench as the measurement.
UI: `BattleView` keeps a `MaxThinker` per side the computer plays (`max_side` names the one
that thinks ahead now); a battle that is over stops its search. The clock pointer already shows while the computer's
side acts; the frame never waits. Settings: «Сила ИИ в бою» in «Ещё…» (`main_menu::AiStrength`):
«как в оригинале», «улучшенный» (the original's `OptValue9`, kept in sync with its checkbox) or
«максимум (Раздор)» (`Settings::max_ai`, which implies the improved level for the base AI);
`Game::max_ai` → `Battle::set_max_ai` in `Game::start_battle`; the custom battle's AI button
cycles the three.

Measured (2026-10-16, E-cores, release; `…_in_game_time` and `max_pause_per_action_with_pondering`
with `--ignored`; `RAZDOR_MAX_NO_TABLES` turns the tables off in the harness):

| | before the tables | tables | tables + thinking ahead |
|---|---|---|---|
| real armies, 150 ms per decision: depth reached (mean) | 3.35 | 3.82 | — |
| rollouts played per decision (+ found in the cache) | 4396 | 1381 (+1366) | — |
| Max's wins / original's, 256 games | 154 / 128 | 156 / 128 | — |
| timeline (anim 0.55 s / 0.1 s, player 0.5 s), 12 battles: pause per enemy action mean / median / 95% | median 150 ms (old harness) | 110 / 150 / 150 ms | 10.7 ms / 0.6 ms / 50 ms |
| timeline: depth reached (mean) | — | 4.62 | 5.93 |

Then, one optimisation at a time (same harness; node-limited = `max_beats_the_original_on_real_armies`,
the same choices in every run, so only the speed changes there):

| step | node-limited: nodes/s | game time: nodes/s | game time: depth | game time: Max's wins (of 256), worth left |
|---|---|---|---|---|
| tables (above) | 38 700 | 81 700 | 3.82 | 156, 0.38 |
| cheaper copies and keys | 69 400 | 212 000 | 4.50 | 156, 0.38 |
| cut rollouts (tried, left off) | 64 400 (other choices) | 255 000 | 4.44 | 156, 0.38 (hero battles 0.47 → 0.46) |
| threads (3 on the 4 E-cores) | serial | 608 000 | 4.82 | 156, 0.38 |

With the threads, the timeline with thinking ahead reaches depth 7.47 (5.93 on one thread;
5.64 without thinking ahead), the pause per enemy action stays mean 11.4 ms, median 0.6 ms,
95% 50 ms (a search begun during a 0.1 s animation still gets its 150 ms), Max wins 10 of 12
battles either way. The 95% is the searches asked for a position that was not foreseen.

The three levels head to head (`round_robin_of_the_ai_levels`, ignored, ~12 s: 40 positions
from the install's three sets, each with each level on each side; Max at `TEST_BUDGET`; the
original's level on the player's side is played at `ai_level` 0 so it counts kills as the
computer's side does, `Level::ai_level`), 2026-10-17:

| pair (a vs b) | games | a wins | b wins | turn limit | unfinished | a's worth left | b's worth left | Max's decisions: median / 95% / max |
|---|---|---|---|---|---|---|---|---|
| original vs improved | 80 | 40 (50%) | 40 (50%) | 2 | 0 | 0.33 | 0.33 | — |
| original vs max | 80 | 33 (41%) | 47 (59%) | 5 | 0 | 0.32 | 0.41 | 2 / 19 / 48 ms |
| improved vs max | 80 | 33 (41%) | 47 (59%) | 5 | 0 | 0.32 | 0.41 | 2 / 19 / 48 ms |

The improved level changed no game here (its kill test, all actions instead of one blow,
decided nothing these positions turned on), so it plays as the original's. A first full run
at the game's 150 ms (152 positions, stopped by the owner as too long) gave the same picture:
original vs improved 152 / 152 of 304, worth 0.30 each; original vs max 118 / 186 (61% for
Max), worth 0.28 / 0.39; improved vs max 119 / 185, 0.28 / 0.39; Max's decisions 150 ms
median.
Evidence: `src/rules/battle/max_ai/tests.rs` plays each position with the original on both
sides and with Max on each side (`max_beats_the_original_on_synthetic_battles` always;
`max_beats_the_original_on_real_armies` on the install: hero vs map armies, map armies of near
strength, custom battles of the install's units; `…_in_game_time` by hand with `--ignored`).

---
Verify every `path`, symbol and test named in the battle flow docs (run from the repo root):

```sh
python3 -I - docs/flows/battle.md docs/flows/battle-ai.md <<'EOF'
import re, subprocess, sys
src = subprocess.run(['git', 'grep', '-hE', r'(fn|struct|enum|const|static|type) [A-Za-z_0-9]+', '--', 'src'], capture_output=True, text=True).stdout
defined = set(re.findall(r'(?:fn|struct|enum|const|static|type) ([A-Za-z_0-9]+)', src))
bad = []
for doc in sys.argv[1:]:
    text = open(doc, encoding='utf-8').read()
    for p in set(re.findall(r'`((?:src|docs|data|tools)/[^`\s]+?)`', text)):
        if subprocess.run(['git', 'ls-files', '--error-unmatch', p.rstrip('/')], capture_output=True).returncode and not subprocess.run(['test', '-e', p]).returncode == 0:
            bad.append((doc, p))
    for s in set(re.findall(r'`(?:[A-Z][A-Za-z]+::)?([a-z_][a-z_0-9]+|[A-Z][A-Za-z0-9]+|[A-Z_0-9]{4,})`', text)):
        if s not in defined and not subprocess.run(['git', 'grep', '-qw', s, '--', 'src', 'data'], capture_output=True).returncode == 0:
            bad.append((doc, s))
print('\n'.join(f'{d}: {s}' for d, s in sorted(bad)) or 'all references found')
EOF
```

The decision analysis (`telemetry::decisions`, `razdor-decisions`) compares the player's hand decisions in recorded battles with this AI and «Максимум» in the same positions; analysis only, see `telemetry-and-cloud.md`.
