# Flow: the world map, one click to one step

Read this first if you touch walking, routes, the clock, scenario events on the map, meeting or
attacking armies, ships, fog or the AI armies' movement.

## In one paragraph

The UI turns two clicks into a route (`Game::route_to` to show it, `Game::set_destination` to
walk it). Every frame the screen calls `Game::tick_shown_within` (`Game::tick` headless), which
plays at most one step per `STEP_SECONDS`. `begin_walk` checks the cell ahead (`step_contact`: an
army, a guard, a building to take), moves the hero, and starts the step's game time (`begin_pass`
→ `begin_slice`: the clock moves, and the AI armies' moves begin, `ai_move_begin`). `ai_move_run`
plays the armies' arrivals on in time order; then `slice_tail` moves the armies the AI does not
steer, runs the scenario's event scan (`run_script`) and pays the hero's noon if the scan fired
nothing (`new_day`); a noon held back for a contact the walk is about to meet waits for it. `walk_tail`
then lets an AI army greet or attack him (`ai_contact` → `meet`; `meet_as` takes a due noon in that
scan, `pay_noon_report`, and then no battle opens),
and the route's end opens its building. A frame's budget (8 ms, `AI_FRAME_BUDGET` in
`ui/world_view.rs`) can stop the arrivals of a step between two of them: the step waits (see *A
paused step* below), and the screen keeps drawing. Anything that needs a window
(`Event::needs_reading`) stops the walk on that cell, and the UI drains the events into dialogs
(`ui::world_view::handle_events`). Time never runs while a window is open.

## Call chain

```
ui/world_view.rs  click on the map
  plan_click()                       first click shows the route, second walks it
    Game::route_to(t)  → Game::plan → plan_from → TileMap::flood_route (rules/map.rs)
    Game::set_destination(t)         also sets the chased army when an army is clicked
  each frame (only when no window is open, i.e. !input_blocked()):
    Game::drain_events()             events raised outside a tick (answers, window closes)
    Game::tick_shown_within(dt, budget) → Game::tick_within      rules/game.rs
      while step_elapsed >= STEP_SECONDS:
        begin_walk()                                        (a wait: begin_wait_tick)
          follow_army()          re-plan to a chased army that moved; false = pursuit ended
          step_contact(next)     army / guard / garrison ahead → engage() (no move)
          landing()/land()       ships: land ahead at sea ends the route (rules/ships.rs)
          move_to_cell(); look_around()                     fog reveal
          begin_pass(minutes) → begin_slice                 the clock moves; AI moves begin
            Clock::advance       → Tick::Midnight / Tick::Noon      rules/clock.rs
            ai_move_begin()      the AI's arrivals queued (rules/ai.rs)
        run_pause()            the same frame, or a later one (the budget)
          ai_move_run()        AI steps, arrivals, midnight in between
          ai_move_end()        the clock back to the tick's end
          slice_tail()         the gang armies; the noon (not while a contact waits); run_script → EventEngine::tick
                               (rules/events.rs) → script_events()
          walk_tail()          ai_contact → meet(); route's end: arrive_at_end → enter_building()
          or wait_tail()       ai_contact → meet() while he waits
  finish_pause()               a press (ui/mod.rs, frame_content) completes a paused step first
  handle_events(game, events, …)     events → dialogs, battles, screens   ui/world_view.rs
  ui/mod.rs: closing a dialog → answer_question / event_window_closed /
             enter_waiting_building / window_closed (building window)
```

## Key types

| Type | File | What it is |
|---|---|---|
| `Game` | `src/rules/game.rs` | the whole running game: world, hero squad, clock, script, fog, pending foe |
| `World`, `Army`, `Location`, `Walk` | `src/rules/world.rs` | map armies, buildings (`Location`, kind `LocationKind`), owners, attitudes |
| `TileMap`, `Grid`, `FloodField` | `src/rules/map.rs` | terrain cost maps, the planner flood, paths |
| `Clock`, `Tick` | `src/rules/clock.rs` | game minutes; `advance` reports midnights and noons in order |
| `Fog` | `src/rules/fog.rs` | explored cells, sight stamps, lanterns |
| `EventEngine`, `EventOutcome`, `EventWorld`, `Place` | `src/rules/events.rs` | the scenario's event scan; `EventWorld` is the game as events see it (implemented for `Game` in `src/rules/script.rs`) |
| `Event` (game event), `Foe` | `src/rules/game.rs` | what a tick reports to the UI (`Encounter`, `Met`, `Arrived`, `NewDay`, `Script(…)`) |

## The rules that matter

**Routes** (world.md §1). The planner is the original's flood from the clicked cell
(`TileMap::flood_route`) over the hero's planner map. Closed cells: unexplored cells, castles and
forts with attitude ≤ 0 and ruins not his (unless clicked or stood in), at sea every bridge when he
clicked land or stands on a bridge, stationary guards, and armies with a meeting waiting next to him
(except the clicked army). Moving armies and other buildings are crossed. `Game::can_target` decides
whether a click is a target at all (a hero on foot never targets water).
**One step** (world.md §2.2, §4.2). The step costs the cell he *leaves* (`hero_step_minutes`). The
cell ahead is checked before moving (`step_contact`, in this order): an army there is engaged
(friendly too, unless it stands in a town-like building or is well disposed and in a building other
than a bridge); a building's guard is engaged when ill-disposed or on a bridge; an unguarded
ill-disposed castle/fort/ruins with an empty garrison is taken; a village is taken even when only
crossed. A building is entered on the route's last cell (`arrive_at_end` → `enter_building`), and a
building whose window waits for an event's window is entered later (`enter_waiting_building`).

**Chasing an army.** A click on an army makes it the chased army; `follow_army` re-plans after it
moves and ends the pursuit (hero stops) only when its new cell is closed or out of reach.

**Meeting vs attacking** (`src/rules/script.rs`: `meet`, `engage`, `meet_as`). Stepping onto an
army or being reached by one runs the event scan with that army as "the met army"
(`EventEngine::meet`). The battle opens only if no event *stopped on a window* (`Fired { message:
true }` or `Question`). Silent events fire and the battle still opens (commit 6928d9d: РК4's
repeating silent event blocked every fight). If a window event fired after a step onto the army, the
army forgets the hero for now (talk counter `TALKED`, path cleared). An unclicked step onto a
friendly army is fought too, as the original does (`begin_walk` engages it; the Razdor option that let
it pass is gone, backlog 1530), and `meet_as` fights every step's `Encounter`. Only the console's
`noclip` walks past such an army (`begin_fly`).

**Events** (events.md §1–§9). `EventEngine::tick` runs the scan once per time slice and on entering
a place (`EventEngine::visit`). Answers come from the UI (`Game::answer_question` →
`EventEngine::answer`); a "No" counts the firing but applies nothing, so a declined repeating offer
is asked again on the next visit. A question blocks the engine until answered. Results that touch
the army recount it and mark the hero's AI pairs dirty (`script_events`). An event that starts a
battle reports `Event::Encounter` after all its effects. A battle-only event ends the scan the way a
message does (`battle_queued`, 2026-11-08): the events after it run in the scan that `resolve_battle`
starts after the battle. A lantern, a shown army or a spell also ends the scan: the chain callback
(`EventEngine::run`, `animation`) runs the chained event as it is, and no scan follows a chain; a
delay ends it until the next tick (`delay_queued`). Finishes outside the scan go through `resume`
(events.md §2, §8). Text placeholders: only `#HERONAME`
(`Game::fill_text`).

**Beta 1.2.1 events** (the spec: `docs/reference/original-mechanics/community-beta-1.2.1.md` §5).
On the beta build the event functions grow the beta's own numbers (20 and 22-33; 26, the GIF, is the
map view's film, `src/ui/gif_player.rs`) and field widths of their own: `beta_field_width` reads
the width of each field from the original's table, so a word or a dword write stays whole. Before
the functions 6, 7, 11, 12, 13 and 23 a selector picks units by kind or by name (gold 1001-1999 the
kind, 2001-2999 the named one); for function 13 the 3000 and 4000+ ranges pick nothing. Among the
new opcodes, 20 moves an AI army, 22 switches the defeat off, 23 moves hits, 24 queues a spell show
(`show_spell`) and 27-33 the world rules (the victory reward rules are `reward_rule`); the sound
opcode 25 is covered in `docs/flows/assets-and-drawing.md`. The map file's long event lists are
read in `src/dt/dtm.rs` (`LONG_EVENTS_MARK`, `read_long_events`, `marker_events`, `event_list`);
the blocks DTWX and DTPL are not read.

**Clock and daily moments** (world.md §6). `Clock::advance` reports `Tick::Midnight` and
`Tick::Noon`. Midnight (`Game::midnight`) runs inside the AI's advance at its moment
(`economy_midnight`, `ai_midnight`). The hero's noon waits for a scan in which nothing fired and no
spell is being read; the first noon is the day after the start; a noon paid after midnight skips that
day's noon. The noon report is an event window, so it ends a wait.

**Waiting** (world.md §6.1). Ticks of `WAIT_TICK_MINUTES` played in real time; AI armies never
attack or greet a waiting hero. A window event ends the wait; the endless wait goes on under an
event's dialog.

**AI armies on the map** (`src/rules/ai.rs`, ai.md §2–§15). Armies bank the hero's minutes and step
when they cover the cell's cost × speed (×1.5 diagonally). Every step is an arrival: talk counters
grow, the army may re-plan (`ai_plan`: one flood seeded with every target, with repulsion cones;
it closes only the buildings of negative score, so an army walks through the others, ai.md §7.3),
then its arrival rules run (`ai_arrive`): an arrival in a hostile building is an assault (§9.1). Wander points: `ai_wander`. Respawns: `ai_respawns`. Noon
per army at its first arrival after 12:00 (`ai_noon`). Attitude between sides: `relation`,
`player_attitude_to` (`src/rules/world.rs`); a merchant ship keeps its file attitude (b3e247f).
The army's own attitude to the player (its file byte +0x16af, `Army::own_attitude`) is what the
friendly tests read: the minimap's ally colour, the hostile tooltip, the building guard, the
friendly question mark and the curse refusal; `Army::attitude` (the relation) is only hostility.
The hero's step onto an army standing in a building (`Game::step_contact`) reads the same own attitude: an army well disposed to him (above 0) in a non-bridge building is let pass, and a market, church, town, tavern, smithy, shipyard or altar shelters any army standing in it (the guide p. 30, the owner's decision 2026-11-26; a dungeon entrance does not).

**Battles between map parties** (Razdor's, not a rule). When the AI resolves a fight between an
army and an army or a garrison (`ai_battle`, `rules/ai.rs`), with one
side beaten and the other standing, it also records a `Clash` (winner, loser as `Combatant`, cell,
game minute) in `Game::clashes`, serde-skipped. The battle itself, its time and the AI's choices
are the same as before. An empty defender is taken without a fight and records nothing; both sides
beaten records nothing (no winner to name). `Game::take_clashes` is drained every frame by the map
(`world_view::map_frame`), which shows the notice and the mark only when the option `battle_marks`
is on and the cell is explored (the armies' fog test). Headless runs never drain: the list keeps
the last 64.

**Visible armies** (Razdor's army list). `Game::visible_armies` is the test the minimap's army marks
use (explored cell, outside a building); the minimap's list (`minimap::army_list`) shows them.

**Fog** (world.md §3, `src/rules/fog.rs`). `sight_radius` by class, cell-count stamps as the
original's; lanterns (`start_lanterns`, `lantern`); events reveal areas through
`Game::reveal_area`, which also records `Game::shown` for the camera to fly there.

**Ships** (world.md §2.3, §8, `src/rules/ships.rs`). Renting at a shipyard (`rent_ship`), the
mixed sea/land planner (`planner_cost`, `mixed_cost`), going to sea, landing (`landing`, `land`),
the parked ship (`parked_ship`). The first step after going to sea takes no time.

**Camera** (`src/ui/world_view.rs`: `camera_look`). A click does not move the camera; the walk
brings it back. Places shown by events (`Game::shown`) are flown to after their window is read.
While a place waits or opens, its overlay holds only the darkness the fog layer lost there
(`minimap::reveal_overlay`): the rest of the map keeps its shade, as the original's single fog
image (0x49c8f0). Drawing the whole old fog over the fog layer once darkened every explored edge
twice until the place had opened.
Until its `Showing` exists (the camera has not been there yet), the cells an event uncovered
stay dark wherever the map is drawn, also under a building window or an event's dialog: the fog
is open in the rules at once, so the fog layer draws them as before (`Game::unshown_cells`,
`minimap::darkness_held`).

**A paused step** (Razdor's frame budget, not a rule). `tick_within` stops the AI's arrivals of a
step when the frame's budget is spent, between two arrivals: the step waits in `Game::pause` (the
AI's queue, the hero's cells, the slice's ticks, the events raised so far). The next frames go on
with it, each doing at least one arrival, and they add no real time, so the hero's glide (set
before the time, drawn at his cell) and the clock wait with it. Its result is the unbounded
tick's: `a_tick_cut_by_the_frame_budget_ends_as_an_unbounded_one` compares every frame's events and
the whole serialised game. While it is unfinished: `Game::ai_pending()` is true, nothing saves
(`ui/session.rs` looks only when savable, the autosave waits, `ui/mod.rs`), the minimap's meeting
marks and battle notices wait, and a press (`input::any_press`) finishes the step first
(`Game::finish_pause`; its events come with the next tick). Headless callers (`Game::tick`,
`wait`, `pass_time`, the replays, the difftests, the AI fingerprint) run it to its end at once.

The frame schedule does not change the result: whole frames of any length (2 to 240 fps) and any
split of the budget give the same state at every day's end (`every_frame_schedule_gives_the_same_states_day_by_day`,
`rules/recording/tests.rs`, 30 days on РК1 and ДС2 with walks and battles). What keeps it so:

- An action finishes a paused step before it reads the world: `set_destination`, `begin_wait`,
  `start_battle`, `answer_question`, `event_window_closed` each call `finish_pause` first. The screen
  does the same on a press, so for it nothing changes.
- Every event carries the stretch it was made in: `tick_inner` marks each stretch's events
  (`Game::marks`) and `stamp_last` gives them their stretch. The hold (`held`) releases an event
  when a later stretch has begun or the step plays on no more, so a finished stretch's events do
  not wait for a paused one.
- A tick that starts with finished events that need reading hands them over and moves no time (a
  message stops the time until it is read).
- The screen holds an event until its step's glide has played (`step_playing`, real time): the
  decisions of the driver wait for `held` to empty, as the screen's presses do.

## Traps (from past bugs)

- *Window vs silent events.* Only window events stop a walk, a battle or a wait. Check
  `EventOutcome::Fired { message }` before treating a firing as "something happened" (6928d9d).
- *Quest outcomes never stop a walk on their own.* `QuestAdded` and `QuestCompleted` do not
  make `needs_reading`; the quest line is on the event's window, and a silent event that closes a
  quest finishes at once with no window (0x4a7a40, 0x4a8e12). A closing event that fires again
  repeats nothing in the diary (`History::completed_last`). Test
  `a_silent_event_closing_a_quest_again_neither_stops_the_walk_nor_repeats_the_diary_entry`.
- *Order inside a step.* The check of the cell ahead comes before the move; AI contact comes after
  the time passed. An attack shown before the step's animation ends is a bug (test
  `an_attack_is_shown_after_the_step_that_brought_it_has_played`).
- *A building waits for unread events.* `Game::enter_waiting_building` and `reenter_building` do not
  enter while `tick_shown` still holds the step's events or a question is unanswered: a noon report
  closing first used to open the building before the arrival's question (world.md §7.2). Test
  `a_building_does_not_open_while_its_question_at_noon_is_still_held`.
- *No clicks while a step's events are held.* A village entered twice gave "already taken"
  (5d10303).
- *Obelisks.* An obelisk (types 13–15) is entered like any building: a walk that ends on it runs
  `arrive_at_end` → `enter_building`, so its local events are scanned on entering (0x4bbc84 →
  0x4abfbc), and only its window is skipped (no tab, `window_at` is none). Its early return was the
  bug of backlog 1674 (test `an_obelisks_local_events_run_when_the_hero_walks_in`).
- *Bridges.* A building on a bridge is never entered (no window, `location` stays none). A bridge
  is the building he is on for events on every step of a walk, not only the last: `begin_walk` sets
  `Game::bridge_stood_on` (`stand_on_bridge`) before the step's time and scan (0x497c68, 0x4abfbc;
  world.md §7.2), so a walk across a bridge runs its local events on that step and goes on unless
  one opens a window. Not the building his move began on (0x4ed434, `click_buildings.1`). Armies on
  bridges block, as in the original (the Razdor option that let them pass is gone; `noclip` passes them).
  The scan checks the event point under him first, then the building (0x4abfbc, events.md §2):
  `EventWorld::point` gives the point (none while `point_zeroed`; on a cell with several points the
  last in file order, the one the loader leaves in the cell, 0x4b2504), `candidates` lists globals, the
  point's events, then the building's local ones. `EventWorld::place` still prefers the building (or
  bridge) to the point; it serves the visit tracking and the hall. A point on a bridge cell fires
  (Другой берег's toll, a player's report); test `a_point_on_a_bridge_cell_is_checked_before_the_bridge`,
  and `other_shore_the_bridge_toll_is_asked_on_the_bridge` on the real map.
- *Time and windows.* Never advance time while a dialog is open; the UI only ticks when
  `input_blocked()` is false and `drain_events()` is empty.
- *Questions asked again.* A declined repeating offer comes back on the next visit, not in the same
  visit (PLAYTEST_NOTES 2026-10-03 item 7).
- *Determinism.* All randomness goes through `Game`'s generator (`src/rules/rng.rs`) in the
  original's order; extra draws break the difftests.

- *An attack reads no point.* The original zeroes the noted event point at the start of each walk
  frame (0x4ae72c) and notes it only when a step completes (0x4aed35), so an attack on an army
  (the contact check, 0x4ae776 → 0x4ad94c, before the step) scans no point, even on the grave of a
  repeatable event (events.md §1). `Game::point_zeroed` does this; a test is
  `an_attack_from_a_point_cell_scans_no_point`, the real-map one `an_attack_from_the_ghosts_grave_starts_the_battle`.

## Parity: where the truth is and how it's checked

- Specs: `docs/reference/original-mechanics/world.md` (routes §1, steps §2, fog §3, contact §4,
  waiting and daily ticks §6, entering §7, ships §8, camera §9), `events.md` (scan §2, eligibility
  §3, dialog §6, results §7, meetings §9), `ai.md` (the AI armies).
- Unit tests next to the code: `src/rules/game.rs` (walk, contact, noon, chase), `src/rules/ships.rs`,
  `src/rules/fog.rs`, `src/rules/ai/tests.rs`, `src/rules/script.rs`, `src/rules/events.rs`.
- Real-map tests (skipped without `RAZDOR_DT_DIR`): `src/rules/replay.rs` (headless replays of the
  shipped scenarios), `src/rules/ai/real_maps.rs` (30 days of AI on every map).
- Diff tests against recordings of the original: `src/difftest.rs` (script mode, state schema) and
  `src/difftest/tests.rs`; the recording harness is in `tools/difftest/`.

## How to …

- **Change what a step does.** Find the branch in `begin_walk` / `step_contact` (its tail is `walk_tail`), read world.md §4.2,
  add a test in `src/rules/game.rs` with a small built map (`walk_until_stopped`-style helpers), and
  run the replays with `RAZDOR_DT_DIR` set.
- **Add an event opcode or condition.** `src/rules/events.rs` (`run_opcode`, `check`), add the world
  query or effect to `EventWorld` and implement it for `Game` in `src/rules/script.rs`; test with
  `MockWorld` in `events.rs`.
- **React to a new game event in the UI.** Add a variant to `Event` in `src/rules/game.rs`, return it
  from the rules, and handle it in `ui::world_view::handle_events`.
- **Debug a player's save.** Load the `.rzsave` in a test (see `src/rules/save.rs`), replay the clicks
  with `route_to`/`set_destination` + `tick`, and print the events. Keep the save out of git.

## Verify the references

`python3 -I docs/flows/verify.py docs/flows/map-step.md`
