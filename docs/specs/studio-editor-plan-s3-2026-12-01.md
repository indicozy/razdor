# S3 + S4 plan: PROGRESS FILE (3rd planner stopped by the handoff guard at ~91k; steps NOT cut yet; read section 8 first, then do section 9)

Status: orientation done, no step is cut. Everything below was read from git (`origin/v2-packages` = V,
`origin/studio-ui-2026-12-01` = R). Merge base of R and V: d2cddad3 (2026-11-03); V's tip is 8558cdbf (2026-11-05).
Shell note: in zsh write `git show "${V}:path"` (a bare `$V:src` is eaten by the `:s` modifier).

## 1. Lua answer (evidence so far; two points still to confirm)

`V:src/rules/triggers.rs` has no `use crate::lua`. Its only call into `src/lua` is in `Game::attach_story`:
- `:1006-1009`: `#[cfg(feature = "lua")]` block, `self.field_host = story.scripts.clone().map(|s|
  Arc::new(crate::lua::field::Host::new(s)) as Arc<dyn super::field::FieldHost>)`.
So the file builds without `src/lua` already (the call is behind the `lua` feature). No owner decision D-2 for Lua.

But the Lua/field-battle path drags in engine code that R does not have:
- `Act::StartBattle { rules }` doc at `:198` (`dt` or `lua:<script>`), `Story.battles` (`:272`), `Story.scripts` (`:275`);
- one call `self.start_field_battle(...)` inside `Game::act` (`:1267-1367`; exact line not read);
- `V:src/rules/script.rs:320` `pub(crate) fn start_field_battle(&mut self, army: ArmyId, rules: &str)`;
- `V:src/rules/game.rs:608` `field: Option<super::field::FieldState>`, `:622` `field_host: Option<Arc<dyn
  super::field::FieldHost>>`, `:625` `field_play`; `V:src/rules/game/battle_field.rs`; `V:src/rules/field/` (a directory);
  `V:src/ui/field_view.rs`. None of `src/rules/field`, `src/rules/game/`, `src/lua` exists on R.
Proposed cut (to confirm by reading `:185-230`, `:260-290`, `:788-873`, `:1267-1367`): the port drops
`Story.scripts`, `Story.battles`' script arm, the cfg block at `:1006-1009` and the `field_host` field; `Act::StartBattle`
keeps only `rules = "dt"` (an ordinary DT meeting battle); the package check refuses `rules = "lua:…"`.
V already inspects it: `V:src/pack/check.rs:77-80` (`if let Action::StartBattle { rules, .. } = a`): read that body and
R's `src/pack/check.rs` (the two files differ) before writing the S3 check step.
NOT confirmed: (a) what `start_field_battle(army, "dt")` does on V (it may need `rules::field` even for `dt`;
`V:src/rules/game/battle_field.rs:430` calls `g.start_field_battle(1, "dt")`, which suggests "dt" is also a FIELD
battle: if so the whole `start_battle` action is out of this round and the check refuses every `start_battle`, or the
action maps to the existing DT meeting; this may be an owner question); (b) the `lua` feature line in V's Cargo.toml.

## 2. The real risk is not Lua: the runtime needs engine pieces missing on R

`V:src/rules/triggers.rs` `use` lines (`:20-38`):
`super::ai::{self, goals::{Arrival, Goal, GoalTarget}}`, `super::content::{ItemId, UnitId}`,
`super::events::{ArmyId, EventWorld, Holder as DtHolder}`, `super::formation::{Row, Slot}`,
`super::game::{arrange_troops, Event, Game}`, `super::items`, `super::units::{SpellSlot, SPELL_SLOTS}`,
`super::world::{Army, Troop, MAP_ARMY_SPELL_END}`, `super::map::Tile`, `crate::pack::aliases`,
`crate::pack::load::Package`, `crate::pack::refs::{DtKind, Ref}`,
`crate::pack::triggers::{self as pt, Cmp, Place, VarKind, VarValue, Until}`.

On R these exist: `events::{ArmyId (:20), Holder (:98), EventWorld (:365)}`, `game::arrange_troops` (`game.rs:3544`),
`units::{SPELL_SLOTS (:188), SpellSlot (:193)}`, `world::MAP_ARMY_SPELL_END` (`world.rs:891`), `World.inactive` (`:929`),
`World.respawns` (`:960`), `ai::mark_dirty` (`ai.rs:1354`), `EventWorld::give_unit_xp` / `teleport_player`.
Identical blobs on R and V: `src/pack/{triggers,vocab,refs,aliases}.rs`, `src/studio/doc.rs`.
Different: `src/pack/{load,check,compile,uses}.rs`, `src/studio/texts.rs` (diff them by outline before use).

MISSING on R (each needs its own port step or a cut):
- `src/rules/ai/goals.rs` + `src/rules/ai/goals/` (`GoalTarget :35`, `Goal :42`, `Arrival :69`, `ArmyGoal`, `unpaced`,
  `budget_cap`, `pace_of`, `paced_minutes`, `paced_centi`) and its use in `V:src/rules/ai.rs:315, 318, 1763, 1847-1859`
  and `V:src/rules/game.rs:2177`. These lines sit in the AI's walk/budget code: DT-parity risk. Options: port goals
  (the pace must be a no-op when unset; proof by the state-hash test), or cut the goal/pace/figure actions this round
  and have the check refuse them. Size of goals.rs not measured.
- `World::spawn_army` (`V:src/rules/world.rs:1598`), and `V:world.rs:1489` (`a.id >= PACKAGE_BASE` arm).
- In `Game` (V `game.rs`): `:23-24` imports, `:220` `Package(PendingDialog)` (an enum variant; which enum not read),
  `:595-596` `#[serde(default, skip_serializing_if = "TriggerState::is_empty")] pub triggers: TriggerState`,
  `:600` `pub story: Option<Arc<triggers::Story>>` (serde attrs not read; expected `#[serde(skip)]`), `:688` default.
- Hooks (the "game loop" step): `V:game.rs:1700` `story_events(When::HeroEnters(Place::Cell))`, `:1815`
  `When::BuildingCaptured(id)`, `:2018` `When::HeroEntersBuilding(id)`; `V:ai.rs:2460-2462` and `:3522-3524`
  `if was_players && self.story().is_some() { self.triggers.lost.push(b) }`; `V:script.rs:32`
  `ScriptEnd::Package(triggers::Ending)`, `:76`, `:237` (`self.script.is_none() && self.story.is_none()`), `:422-423`
  (named unit name from `PACKAGE_BASE`), `:1228`; day/week/moon and army-defeated/meeting hooks NOT located yet (grep
  `When::` in V's `src/rules` outside triggers.rs).
- Journal: `V:src/rules/journal.rs:46` `pub story: Option<String>` on an entry, used at `:94-145, 279, 301` (quests of
  a package). Check whether R's journal.rs has the field.
- Save: `V:src/rules/save.rs:1012-1026` re-opens the package on load and calls `game.attach_story(story)`; test
  `a_package_game_saved_mid_story_loads_with_its_story` (`:1938`). It needs `pack::open` (below).
- `src/pack/open.rs` (V only): `triggers::compile(package, lang, map, &compiled.names, story_seed(...))` (`:133`),
  `g.attach_story(...)`, `g.start_story()` (`:171-172`). R has no open.rs, sim.rs, runner.rs, playtest.rs, campaign.rs.
  UNKNOWN: how R starts a game from a package map at all (task said: grep `events::` in `src/rules/world*.rs`; not
  done). R has `src/pack/compile.rs`, `resolve.rs`, `dtm_events.rs`, `import_dtm.rs`; V's `compile.rs:33` uses
  `rules::triggers::Resolve`, R's compile.rs was not checked for it.
- UI (V): `src/ui/mod.rs:1768` (`answer_story_dialog`), `:1878-1904` (endings), `src/ui/story.rs:97`
  `package_dialog(game, pd)`, `src/ui/world_view.rs:3901-3997` (the placed-trigger spots). A package dialog window in
  the game is a UI change: owner's screenshots before `main`.
- Out of scope (campaign layer): `V:src/rules/campaign.rs`, `TriggerState.next/travel`, `Act` travel variants.

## 3. V runtime outline (line anchors for the cut)

`:42` `PACKAGE_BASE: u8 = 200`, `:44` `PACKAGE_SLOTS = 56`, `:47` `MAX_RUNS = 200`; `:52` `PendingDialog`, `:59` `Ending`,
`:68` `Trace`, `:93` `When`, `:120` `Who`, `:135` `Entity`, `:143` `Dest`, `:150` `FigureOf`, `:167` `Cond`, `:185` `Act`,
`:232` `Trigger`, `:242` `Choice`, `:251` `DialogDef`, `:263` `Story` (+impl `:289`, `placed :299`), `:327` `Spot`,
`:338` `Placed`, `:352` `Travel`, `:360` `TriggerState` (+`is_empty :401`), `:418` `trait Resolve`, `:430` `NoScenario`,
`:451` `compile(pkg, lang, map, resolve, seed) -> Result<Story, Vec<String>>`, `:520` `named_text`, `:533`
`compile_conditions`, `:586-899` `Builder` (when `:731`, cond `:759`, act `:788`, trigger `:874`, dialog `:881`),
`:901-996` helpers (`matches :949`, `place_has`, `compare`, `set_spell`, `has_spell`), `:998-1590` `impl Game`
(`attach_story :1001`, `start_story :1047`, `answer_story_dialog :1055`, `story_events :1087`, `run_queue_counted
:1099`, `draw :1170`, `set_var :1193`, `note :1202`, `act :1267-1367`, `open_dialog :1368`, `army_mut_any :1382`,
`cast_package_spell :1425`, `give_package_item :1439`, `give_package_xp :1469`, `spawn_package_army :1484`,
`teleport_package_army :1505`, `restore_package_army :1528`, `remove_named :1540`, `add_package_troops :1571`).
Tests: `mod tests :1593-2255` (33 tests; first two are exactly the hard-rule tests:
`an_empty_story_changes_nothing_over_thirty_days :1652`, `a_save_without_the_field_loads_and_one_with_it_round_trips
:1669`), `mod wish_tests :2258-2475` (11 tests, goals/figures/garrisons).

## 4. Saves (partly answered)

Trigger state goes into the save: `Game.triggers: TriggerState` with `serde(default, skip_serializing_if =
"TriggerState::is_empty")`, so a DT game's save bytes do not change and an old save loads (V test `:1669`). `Story`
is not saved: it is recompiled from the package on load (`V:save.rs:1012-1026`). NOT checked: whether `.rzsave` has a
format version on R (grep `version` in `R:src/rules/save.rs`), and that R's save codec is still serde with skipped
defaults. `TriggerState` holds its own rng (`triggers.rng`), `vars`, `fired`, `spawned`, `dialogs`, `ended`,
`ending`, `lost`, `hero_sheet`, `trace` (trace must be `serde(skip)`; verify at `:360-398`).

## 5. Draft step order for S3 (to confirm, sizes not measured)

A. `src/rules/triggers.rs` types + `TriggerState` + `Resolve`/`NoScenario`, `Game.triggers`/`Game.story` fields, tests
   `:1652`, `:1669`. B. `World::spawn_army` + `PACKAGE_BASE` arm. C. `compile` + `Builder` (`:451-899`) with tests
   `:1988-2100`. D. queue, vars, conditions, dialogs (`:998-1266`, `:1368`). E. actions group 1 (vars, gold, items,
   xp, units, spells, quests). F. actions group 2 (spawn, teleport, restore, faction/relation, end). G. goals/pace/
   figures: port `ai/goals` or cut (decision). H. hooks in `game.rs`/`ai.rs`/`script.rs` + state-hash test with and
   without a story. I. open path + save reload. J. check: refuse `lua:` (and every cut action). K. the game's dialog
   window (UI, owner's screenshots). A is first; B, C parallel after A; E, F parallel after D; H after D; J any time.

## 6. S4: nothing read yet

To read on V (outline first): `src/studio/story.rs` (893), `vars.rs` (247), `story_graph.rs` (503),
`src/bin/razdor-pack/` (a directory on V; on R it is `src/bin/razdor-pack/main.rs` only), `V:src/ui/studio/vars.rs`
(uses `pack::triggers::{Var, VarKind, VarValue}`). `R:src/studio/doc.rs` equals V's, so `DocEdit` fits; `texts.rs`
differs (check `set_cell`). `pack/vocab.rs` is identical, so `Arg`/`ArgSpec`/`Section`/`Ty` should build as on V.

## 7. (OLD list; items 1, 2, 4 are done in section 8; use section 9 instead)

1. `git show "${V}:src/rules/triggers.rs" | sed -n 185,230p`, `260-290`, `360-400`, `1267-1367`; and
   `"${V}:src/rules/script.rs" | sed -n 315,345p` (settles 1a).
2. `git grep -n "When::" origin/v2-packages -- src/rules | grep -v triggers.rs` (all hooks).
3. R: how a package map becomes a `Game` (`git grep -n "pack::" origin/studio-ui-2026-12-01 -- src/rules src/ui |
   head -40`; `compile.rs` outline) and `grep -n "version\|story" ` in `R:src/rules/save.rs` and `journal.rs`.
4. `wc -l` of `V:src/rules/ai/goals.rs` and its dir; decide port vs cut (likely an owner question).
5. Cut S3 with sizes, then S4 from the three studio files and the `razdor-pack` dir.

## 8. Findings of the 3rd planner (2026-12-01; all read from git, V = origin/v2-packages)

Scope decision of the main session (2026-12-01, the owner may veto): CORE runtime only. Out: AI goals
(`ai/goals.rs` + hooks in `ai.rs`), field battles (`rules/field/`, `game/battle_field.rs`, every `start_battle`
that needs them), Lua. `razdor-pack check` refuses each trigger action/condition that needs a part left out, naming
the action; each part left out is a backlog line. Step G is CUT. No DT game path change without a package.

Settled:
- 1a (start_battle): `V:script.rs:320-327` `start_field_battle(army, rules)` = `activate(army)`, `path.clear()`,
  `foe = Some(Foe::Army(i))`, `self.field_request = Some(rules)`, `effect_events.push(Event::Encounter(i))`.
  `field_request` (`V:game.rs:612`, `:745`) is taken in `Game::start_battle` (`V:game.rs:2415-2420`), which then
  goes into `field_live`/`field_shadow` (field code). So `Act::StartBattle` is NOT separable from the field part as
  written: this round the check refuses EVERY `start_battle` (also `rules = "dt"`), and `Act::StartBattle`,
  `Story.battles`, `Story.scripts`, the cfg(lua) block (`V:triggers.rs:1006-1009`) are dropped from the port.
  (A `dt`-only variant = the first four lines without `field_request` is possible later; `activate` exists only if
  R's script.rs has it: not checked.) Backlog line: "start_battle (dt and lua)".
- `Act` variants (`V:triggers.rs:185-229`). KEEP: Set, Add, RandomVar, Dialog, GiveGold, GiveItem, GiveUnit, GiveXp,
  Spawn, RemoveArmy, TeleportHero, TeleportArmy, SetFaction, SetRelation, AddUnits, Cast, RemoveSpells, ForgetSpell,
  End, RemoveUnit, Quest, CompleteQuest, RestoreArmy. CUT (check refuses): StartBattle (field), ArmyGoal, ArmySpeed
  (goals: `set_army_goal :139`, `set_army_pace :153` of goals.rs), VictoryTo, Travel, EndCampaign (campaign layer).
  UNDECIDED: HeroFigure, ArmyFigure (`FigureOf :150`, `TriggerState.hero_sheet`; the only engine use seen is
  `V:ui/world_view.rs:1972`, a drawing change = UI; `wish_tests :2258-2475` cover goals/figures/garrisons).
  Proposal: cut figures too this round (they change what the map draws: owner's screenshots), check refuses them.
- `When` (`V:triggers.rs:93-116`). KEEP: GameStart, DayStart, WeekStart, NewMoon, HeroEnters, HeroEntersBuilding,
  ArmyDefeated, BuildingCaptured, BuildingLost, DialogChoice, VarChanged, HeroMeetsArmy. CUT: ArmyArrives (raised
  only by `goals.rs:310 flush_goal_arrivals`; check refuses the `army_arrives` event), SimVictory (sim only; keep the
  variant or drop it with `pack/sim.rs`, which is not ported).
- `TriggerState` (`V:triggers.rs:358-396`): `#[serde(default)]` on the struct; fields vars, fired, rng, dialogs,
  spawned, ended, hero_sheet, `arrivals` (serde skip; type `goals::Arrival`: DROP), `lost: Vec<u16>` (serde skip:
  KEEP), next, travel, ending (campaign: drop or keep unused; dropping changes `is_empty :401-413`), `trace`
  (serde skip, confirmed). `is_empty` ignores lost/arrivals/trace.
- goals.rs is 330 lines + `goals/tests.rs`. Besides goals it holds `flush_lost_buildings` (`:302-308`): takes
  `triggers.lost`, runs `story_events(When::BuildingLost(b))`, extends `self.ai_events`. It is NOT a goal function
  and must move into triggers.rs in the port. Its caller: `V:ai.rs:1809` (right after `flush_goal_arrivals :1808`,
  at the end of the AI tick). `ai_events` is `V:game.rs:582` (`pub(crate) ai_events: Vec<Event>`, init `:790`,
  drained `:2314 events.append(&mut self.ai_events)`); check that R has `ai_events` (grep, not done).
- DEPENDENCY TO NAME (kept part touching the AI file): `BuildingLost` needs two pushes in ai.rs
  (`V:ai.rs:2460-2462`, `:3522-3524`: `if was_players && self.story().is_some() { self.triggers.lost.push(b) }`)
  and the flush call at the AI tick's end (`V:ai.rs:1809`). They read no AI decision and do nothing without a story,
  but they are edits inside ai.rs. If the main session wants ai.rs untouched, `building_lost` is cut too (check
  refuses it). Recommended: keep (3 guarded lines), prove with the state-hash test.
- All hook sites on V (besides ai.rs above):
  - `V:game.rs:1697-1702` HeroEnters(Cell) after `hero_step` when the tile changed;
  - `V:game.rs:1814-1816` BuildingCaptured after `Event::Captured(l)`;
  - `V:game.rs:2017-2019` HeroEntersBuilding at the end of the arrive fn (after `auto_tribute`);
  - `V:game.rs:2243-2247` `story_midnight(day)` per day after the scenario's midnight events (it raises DayStart,
    WeekStart, NewMoon: `V:triggers.rs:1072-1086`);
  - `V:game.rs:2554`, `:2562-2565` in `resolve_battle`: `story_battle_snapshot()` before `settle_battle`,
    `story_battle_end(before)` after `run_script` (raises ArmyDefeated; `V:triggers.rs:1147-1169`);
  - `V:script.rs:252` `let (story, story_fired) = self.story_meet(id)` (HeroMeetsArmy, inside `meet_as`; a fired
    trigger stops the battle: read `V:script.rs:230-270` and R's `meet_as`), `:237` guard
    `self.script.is_none() && self.story.is_none()`;
  - `V:script.rs:32` `ScriptEnd::Package(Ending)`, `:62` `Event::Package(_) => true`, `:77`, `:421-423` named unit
    name, `:1228`; `V:game.rs:220` `Event::Package(PendingDialog)` (the enum is `Event`);
  - `V:world.rs:1489` `None if a.id >= PACKAGE_BASE => {}`; `V:world.rs:1598 spawn_army`;
  - UI: `V:ui/mod.rs:1878, 1881, 1904` endings, `V:ui/screens.rs:560`, `V:ui/world_view.rs:3007, 3093`
    (`Event::Package(pd) => dialogs.push_back(story::package_dialog(game, &pd))`), `:3903-3904` placed spots,
    `V:ui/snapshot.rs:1058-1072` a scene for the package dialog (good for step K's screenshots).
  - Journal: `V:journal.rs:94, 107, 134, 145, 279, 301` use `entry.story`; save test `V:save.rs:1612`.
- Impl Game outline of `V:triggers.rs` (extra to section 3): `story :1021`, `story_end :1026`, `story_var :1031`,
  `story_dialog :1036`, `story_text :1041`, `story_midnight :1072`, `story_events :1087`, `run_queue :1094`,
  `story_meet :1134`, `story_battle_snapshot :1147`, `story_battle_end :1154`, `now :1178`, `var_value :1182`,
  `var_int :1186`, `holds :1209` (conditions), `named_unit_in :1248`, `holds_item :1258`, `army_ref :1378`,
  `slots_of :1387`, `location_ref :1396`, `slots_mut :1400`, `recount_if_hero :1418`.
- File lists. R has no `rules/triggers.rs`, `rules/sim.rs`, `rules/campaign.rs`, `rules/field`, `rules/game/`,
  `ai/goals*`, `pack/{open,sim,runner,playtest,playthrough*,campaign,trust}.rs`,
  `studio/{story,vars,story_graph,...}.rs`, `ui/studio/{story,story_forms,vars,forms,inspector*,...}.rs`.
  R-only: `pack/{dtm_events,import_dtm,import_corpus,resolve,write}.rs`, `rules/{chronicle,flow,marks}.rs`.
  `src/bin/razdor-pack/` holds only `main.rs` on BOTH branches (section 6 was wrong about a directory on V).
- Sizes: `V:triggers.rs` 2475 lines; game.rs R 6723 / V 5519; ai.rs R 3990 / V 3870; script.rs R 4218 / V 3730
  (R moved on: every V line number in those three files needs its R twin found by grepping the quoted code).

NOT done (no R line numbers found yet for any hook; S4 not read at all).

## 9. Next planner: do these, in order (budget: stay under 80k; grep, do not read)

1. R twins of the hook sites: in `R:src/rules/game.rs` grep `hero_step(&mut events)`, `Event::Captured(l)`,
   `auto_tribute(l)`, `autosave_due = Some`, `fn resolve_battle`, `ai_events`, `pub enum Event`,
   `fn arrange_troops`; in `R:script.rs` grep `fn meet_as`, `enum ScriptEnd`, `fn script_end`, `fn activate`,
   `u.named`; in `R:ai.rs` grep `was_players`, the AI tick's end (V `:1800-1810` context); in `R:world.rs`
   grep the `match` that V has at `:1489` and `fn placement`; in `R:journal.rs` grep `pub story`.
2. R: `grep -n "version\|serde(default" src/rules/save.rs | head`; `R:pack/compile.rs` and `check.rs` outlines;
   `V:pack/check.rs:60-110`; how R makes a `Game` from a package map (grep `pack::` in `R:src/ui`,
   `R:src/rules/save.rs`); `V:pack/open.rs` outline (wc + grep) to size step I; `V:save.rs:1005-1030`.
3. Measure the slices of `V:triggers.rs` for steps A-F (line counts are in sections 3 and 8), and the test ranges
   (`grep -n "    fn " | sed` over `:1593-2255`) to assign each test to its step; drop tests of cut actions.
4. S4: outlines + wc of `V:src/studio/{story,vars,story_graph}.rs`, `V:src/ui/studio/vars.rs`, their `use` lines,
   and `mod.rs` wiring; cut into steps.
5. Write the "Steps" section (format in the task brief), the parallel groups, mark step K as UI (owner's
   screenshots first; the snapshot scene is `V:ui/snapshot.rs:1058-1072`).
Open questions for the main session: (q1) figures (HeroFigure/ArmyFigure/hero_sheet): cut this round? (q2) keep
`building_lost` with its 3 guarded lines in ai.rs, or cut it? (q3) keep `next/travel/ending` fields in `TriggerState`
unused (save-compatible with V packages later) or drop them?

## 10. Findings of the 4th planner (2026-12-01; stopped by the handoff guard at ~93k; "## Steps" NOT written)

Main session's answers (settled, do not reopen): (1) keep `building_lost` with the three guarded lines in R's ai.rs,
move `flush_lost_buildings` into triggers.rs, a state-hash test proves the AI unchanged without a package;
(2) cut `HeroFigure` / `ArmyFigure` / `hero_sheet` (backlog, UI); (3) drop `next` / `travel` / `ending` from TriggerState.

### 10.1 TOP UNKNOWN, settled: R has NO way to start a game from a package
- Callers of `pack::compile` on R: only the studio (`R:src/studio/build.rs:99` `compile_drawn`, `R:src/studio/map.rs:92`
  `compile`) and tests (`R:src/studio/tests.rs:985, 1236, 1793`). Nothing in `src/ui` (outside studio), `src/rules`,
  `src/main.rs`. `razdor-pack` (`R:src/bin/razdor-pack/main.rs`) has `check`, `pack`, `info`, and the dtm import (`:138`).
- R lacks all of: `pack/open.rs`, `ScenarioRef::Pack` (`R:save.rs:86` has `Demo` and `Map` only), `Content::with_package`
  (V `content.rs:244-250`, 7 lines, pure addition), the save `Install.pack` field (V `save.rs:1007`), `ui/pack_play.rs`
  and the `razdor --pack` entry.
- So step I is a NEW minimal `src/pack/open.rs`, not an edit: port `Opened` (V `:26-56` minus `campaign`, `routes`,
  `points`, `campaign_title`), `package_hash :67`, `story_seed :85`, `with_run :90`, `open :100-117` (the `campaign.start`
  arm dropped: first map), `build :131-160` (drop `story.battles`, `story.scripts`, routes, points, title), `origin` and
  `start :164-177` (drop the campaign lines), `same_package` (after `:180`, not read), `test_support` (grep it; the save
  tests V `:1939, :1971` use `test_support::{opened, story_package}`), tests `:239, :252, :262`. Plus `ScenarioRef::Pack`
  (V `save.rs:95`, `:272`), the restore arm (V `save.rs:1005-1013`, `:1024-1026`), `Content::with_package`.
- QUESTION for the main session (not answered): with no play entry on R, the runtime is reachable only from tests and
  from a save of a package game that nothing can create. Is a play entry in this round (V: `ui/pack_play.rs`, a UI
  change, or a Studio "play" button), or is S3 "engine + tests only" and the entry a backlog line? Recommended: engine +
  tests only; the entry and step K (the dialog window) go together to the owner with screenshots.
- `Compiled` on R (`R:compile.rs:54-66`): `scenario`, `units`, `items`, `pictures`, `names: MapNames`, `objects`.
  `MapNames` (`R:compile.rs:189`, `impl Resolve :200`) is what `triggers::compile` takes as `resolve`.
- `Resolve` and `NoScenario` ALREADY exist on R in `R:src/pack/resolve.rs` (37 lines; `R:compile.rs:34` uses it). Do not
  port V `triggers.rs:418-450`; the port uses `crate::pack::resolve::{Resolve, NoScenario}`.

### 10.2 R twins of the hook sites (grep hits; bodies not read)
- `R:src/rules/game.rs`: `pub enum Event :199` (add `Package(PendingDialog)`, V `:220`); `pub struct Game :247` (add
  `triggers`, `story`; V `:595-600`, default V `:688`); `ai_events :641`, init `:924`, drained `:2688` (exists, same
  shape as V); `set_origin :969`; opening `run_script :998`; `fn hero_step :2081` (HeroEnters hook: the implementer greps
  the call site of `hero_step(` and the tile-changed test; V `:1697-1702`); `Event::Captured(l) :2153` (V `:1814-1816`);
  `fn arrive_at_end :2278`, `auto_tribute(l) :2370` (HeroEntersBuilding after it; V `:2017-2019`); `fn midnight :2636`,
  `fn new_day :2649`, called at `:2759`, `autosave_due :2763` (`story_midnight(day)` per day after the scenario's
  midnight events; V `:2243-2247`; the implementer reads `R:2720-2765`); `fn resolve_battle :3102`, `settle_battle :3107`,
  `run_script :3113` (snapshot before `:3107`, `story_battle_end` after `:3113`; V `:2554`, `:2562-2565`);
  `arrange_troops :3544`.
- `R:src/rules/script.rs`: `enum ScriptEnd :28` (add `Package(Ending)`, V `:32`); `fn script_end :80` (V `:62`, `:77`);
  `fn meet_as :266`, guard `:273` `id == 0 || self.script.is_none() || self.army_fallen()` (V `:237`
  `self.script.is_none() && self.story.is_none()`, `story_meet` V `:252`: the two guards differ in shape, read
  `R:266-300` against `V:230-270` before editing); `fn activate :366`; named unit name `:461-470` (V `:421-423`).
- `R:src/rules/ai.rs`: `was_players :2569` (report at `:2581`): ONE site by that name; V has two pushes (`:2460`,
  `:3522`). The implementer greps `locations\[l\].owned()` and the second capture path in R's ai.rs for the twin of
  V `:3522`. Tick end: `fn ai_move_run :1781`, `fn ai_move_end :1837`; the flush goes after
  `self.clock.set_total_minutes(end)` and before the returned `midnights` (V `:1807-1810`): grep that line on R.
- `R:src/rules/world.rs`: no `spawn_army`, no `fn placement`; my grep for the V `:1489` match found nothing (pattern
  too loose). The implementer greps `PACKAGE_BASE`-free twin by V `:1480-1495` quoted code.
- `R:src/rules/journal.rs`: `struct Entry :36` has NO `story` field: add `#[serde(default, skip_serializing_if =
  "Option::is_none")] pub story: Option<String>` (V `:46`, uses V `:94-145, 279, 301`). Only needed by `Act::Quest` /
  `CompleteQuest`.
- `R:src/rules/save.rs`: `FORMAT_VERSION = 12 :61`, `OLDEST_VERSION = 1 :63`, `ScenarioRef :86`, `fnv1a :216`. The
  trigger state needs no version bump (serde default + skip when empty). `restore` twin not located (grep `pub fn restore`).
- State hash for the tests: `R:src/rules/recording/snapshot.rs:419` `pub fn state_hash(g: &Game) -> u64`; also
  `R:src/rules/ai/real_maps.rs:129` `fingerprint(g)`.

### 10.3 Not done (next planner)
- Section 9 item 2, rest: `R:pack/check.rs` outline, `V:pack/check.rs:60-110`, `pub fn restore` on R.
- Section 9 item 3: slice sizes of `V:triggers.rs` and the test-to-step assignment (`:1593-2255`).
- Section 9 item 4: all of S4 (`V:src/studio/{story,vars,story_graph}.rs`, `V:src/ui/studio/vars.rs`).
- Section 9 item 5: "## Steps", "## Parallel groups", "## Backlog lines".

### 10.4 Draft step list (ids and order only; sizes NOT measured, no DONE WHEN yet)
- S3-A types: `src/rules/triggers.rs` new (V `:42-416` minus cut variants/fields, `Resolve` from `pack::resolve`),
  `Game.triggers` / `Game.story`, `Event::Package`, `mod` line. Tests V `:1652`, `:1669` + a `state_hash` test
  (30 days, demo, with and without the fields). Touches triggers.rs, game.rs, rules/mod.rs.
- S3-B world: `World::spawn_army` (V `world.rs:1598`), the `PACKAGE_BASE` arm (V `:1489`), `Content::with_package`.
- S3-C compile: V `:451-899` (`compile`, `Builder`), cut actions return an error naming the action; tests V `:1988-2100`.
- S3-D queue: V `:998-1266`, `:1368` (attach/start/answer, `story_events`, `run_queue`, vars, `holds`), plus
  `flush_lost_buildings` (V `goals.rs:302-308`) moved here.
- S3-E actions 1 (vars, gold, items, xp, units, spells, quests + `journal.rs` `story` field). S3-F actions 2 (spawn,
  teleport, restore, faction, relation, end, remove).
- S3-H hooks: game.rs, script.rs, ai.rs (3 guarded lines) at the twins in 10.2; state-hash test over an AI-heavy run
  without a package (byte-equal hash before/after the step: record the hash on the parent commit in the test).
- S3-I open + save: new `pack/open.rs` (10.1), `ScenarioRef::Pack`, restore arm; tests V `save.rs:1938`, `:1971`,
  open.rs `:239-262`.
- S3-J check: refuse `start_battle`, `army_goal`, `army_speed`, `victory_to`, `travel`, `end_campaign`, `hero_figure`,
  `army_figure`, the `army_arrives` event, naming each.
- S3-K (UI, owner's screenshots first): the package dialog window (V `ui/story.rs:97`, `ui/world_view.rs:3007, 3093`,
  scene V `ui/snapshot.rs:1058-1072`).
- Parallel (draft): A first; then B, C, J; D after C; E, F, H after D (E, F, H touch different files except
  triggers.rs: give E and F disjoint line ranges or run them in sequence); I after D and B; K last. S4 not cut.
- Backlog lines (draft, one each): start_battle (dt and lua); AI goals (`army_goal`, `army_speed`, `army_arrives`);
  field battles; Lua scripts; figures (`hero_figure`, `army_figure`, `hero_sheet`: UI); campaign layer (`victory_to`,
  `travel`, `end_campaign`, `next`/`travel`/`ending` state, routes, points); `pack/sim.rs` and `SimVictory`;
  runner/playtest/playthrough; the play entry for a package (`ui/pack_play.rs`, `razdor --pack`) if the main session
  cuts it; the placed-trigger spots on the map (V `ui/world_view.rs:3903`).

## 11. Main session (2026-12-01): 10.4 IS the step list
- Steps S3-A, B, C, D, E, F, H, I, J, K as drafted in 10.4; each Haiku brief points at 10.4 plus the anchors of sections 3, 8 and 10.2.
- Play entry: in scope as S9 (a Studio play-test button, the owner's Q15a). No game-menu entry (`ui/pack_play.rs`) this round: backlog.
- Order: A → (B, C, J in parallel) → D → (E, then F; H in parallel with E) → I → K. S4 is cut after S3-C lands.

## 12. The owner's change (Telegram, 2026-12-01): AI goals IN, AI-ready errors
- S3-G is back: port `V:src/rules/ai/goals.rs` (330 lines) + `goals/tests.rs` and its hooks in R's ai.rs (V `:1763`,
  `:1808`, `:1847-1859`), each hook guarded so that without a package the AI is byte-equal (state-hash test over an
  AI-heavy real-map run, recorded on the parent commit). Act::ArmyGoal, ArmySpeed and When::ArmyArrives stay; the
  check no longer refuses them. Order: G after D, in parallel with E/F (different files except the triggers.rs act arms).
- S12 "AI-ready editor": every `pack::check` / compile diagnostic gets a stable code (e.g. `T012`), file, line, the
  field path, and a fix hint; `razdor-pack check --json` and `razdor-pack compile --json`; the Studio's Problems tab shows
  the same codes and hints. Cut after S3-J (the check) lands; read R's `src/pack/diag.rs` and `check.rs` first.
