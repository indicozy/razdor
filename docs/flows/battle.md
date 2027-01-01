# Flow: a battle, end to end

**Read this first.** A battle is a pure rules object, `Battle` (`src/rules/battle.rs`), built
by `Game::start_battle` from the pending foe (`Game::foe`), played one action at a time, and
written back into the armies after every action and once more at the end
(`Game::resolve_battle`). The screen (`src/ui/battle_view.rs`, `BattleView`) only feeds clicks
into the rules API and animates the `Hit`/`Step` values it gets back; it never computes damage.
Everything is deterministic (no RNG in battle), which is what lets the AI simulate battles
off screen and the difftests compare Razdor with the original action by action.

The original's behaviour is specified in `docs/reference/original-mechanics/battle.md`
(§0 model and damage formula, §1 buffs/drain, §2 reserve and collapse, §3 mage targets, §4 AI,
§5 turn limit and surrender, §6 columns and wide row, §7 Community bonuses, §8 other rules,
§9 setup, §10 off-screen battle, §11 end) and `experience.md` §1 (tactical cost), §3 (battle
XP). Battle AI details: [battle-ai.md](battle-ai.md).

## 1. How a battle starts

```
hero steps onto an army ─ src/rules/game.rs  Game::step (StepContact::Army)
   │  foe = Foe::Army(i); Event::Encounter(i)
   └─ src/rules/script.rs  Game::engage → Game::meet_as
         runs the scenario events with this army as the "met army";
         a battle opens only if no event stopped on a window (message or question)
hero steps onto a defended building ─ Game::step (StepContact::Garrison) → foe = Foe::Garrison(l)
an AI army reaches the hero ─ Game::ai_contact → Game::meet (attack = Event::Encounter)
a scenario event starts one ─ src/rules/script.rs  start_battle(army) → effect_events
re-entering a defended building ─ src/ui/world_view.rs reopen_here
```

The battle does not open at once: `App::frame` (`src/ui/mod.rs`) waits until no dialog is
open and the step animation has played, then calls `saves::battle` (`src/ui/saves.rs`), which:

1. autosaves the moment **before** the fight (without `foe`, so loading it puts the hero next
   to the enemy, not into the battle);
2. keeps an encoded copy with `foe` set as `BattleView::restart_state` (Razdor's «Рестарт»);
3. calls `Game::can_retreat` (read before the start moves the armies), then `Game::start_battle`, and wraps the
   result in `BattleView::new(..).with_retreat(retreat)`: the battle begins at once (§2).

Where «Отступить» comes from (Razdor's deviation, backlog 1607, on by default): `Game::back_to` is the cell the hero
goes back to, set with the foe. A step onto an army or into a garrison sets it to the cell he stands on (he has not
moved; `begin_walk`); a step that ends next to an army sets it to the cell he stepped off (`begin_walk`, then
`walk_tail`); a wait sets it to the cell he stands on (`wait_tail`). A scenario's battle (`script.rs` `start_battle`)
clears it.
`Game::can_retreat` (backlog 1706, extends 1607; the owner's decision of 2026-11-26) is true for any foe with `back_to`
set and no defence of his own building (`hero_building_defence` 0): an army in the open or standing in its own building,
and a garrison he attacks. Only a scenario's battle (no `back_to`) and a defence of his own building have none.

`Game::start_battle` (`src/rules/game.rs`):
- records the player's cells per squad index (`Game::formation_before_battle`) before anything else;
- picks the enemy units (`ai::army_units` for an army, `troop_unit` for a garrison) and
  remembers their indices in `Game::battle_troops` for the write-back;
- the attacker brings only paid units, the defender all living ones (`unpaid` sits out only
  when the player attacks);
- `Battle::new(content, player, enemies, attacker)`, then: names (`Game::squad_label`,
  `Game::unit_label`), `set_bench` (cells held by units that do not fight), `set_xp_correction`,
  `set_improved_ai`, building defences (`set_building_defence` for both sides), and
  `auto_arrange(Team::Enemy)` (the player fights in his own formation);
- logs both sides to the play log (`play_battle_start`).

A save made while `foe` is set reopens the battle on load (`App::load` → `start_battle`).
Since the battle is written back after every action, the reopened battle starts from the HP
the armies had at the save, not from the battle's own state (there is no battle in the save).

## 2. `begin`

`Battle::new` leaves the battle **deploying** (its cards may still be moved by `Battle::move_card`, and a
`Battle::sit_out` takes a unit out of the fight). The screen never waits there: `BattleView::new` calls `Battle::begin` at once,
for every battle (the campaign's, «Рестарт», the custom battle, the replays of the watch screen, the snapshots). Razdor's 1607
deployment (the arrangement after «Рестарт», the check box «Не участвует в этом бою», the wait for a first action) was taken
off the screen on 2026-11-17 (the owner's order). The rules keep `Battle::move_card`, `Battle::sit_out` and `Battle::start_play`
only to play back records that have them (§8). `Battle::begin` is what the screen calls, and it records nothing (no `Begin`).
`move_card` refuses a cell held by a unit that sits out (`set_bench`): those units do not move.
`begin` first records the fighters' cells (`Battle::deployed`, by squad index), before its start fix: `settle_battle`
returns the army to them with `keep_formation`, so the arrangement is the army's placement after the battle.

`Battle::begin` then:
- applies the window's formation fix: nobody in the player's front row → his back row moves
  forward (bench cells count as somebody, as the original's test reads the army formation);
- snapshots `at_start`, works out each side's `SideStart` (strength, HP, count) for the XP pool;
- doubles AB/DB/DS for `Garrison` units in a building with defence ≥ 10; +1 initiative to the
  player's side whoever attacks; sets the AI's power/role (`ai_power_role`);
- runs the **pre-simulation** (a clone played AI-vs-AI to the end) unless `skip_prediction`
  was called; only each side's predicted HP loss is kept (`predicted_loss`, XP pool);
- `start_turn` + `advance` to find the first actor.

Formations: `src/rules/formation.rs` (`Formation`, `Row` Front/Back/Reserve, `Slot`). Vanilla
is 4 columns; the Community wide row is 6 front / 4 back / 2 reserve cells. `Battle::cells`
holds which cells exist per side.

## 3. Turns and the initiative queue

- `Battle::start_turn` (4840ec): per unit in list order, player first: mods reset, actions =
  `Manevres` (+1 on turn 1 for fast starters), `turn_bonus` (Community turn-start bonuses),
  then from turn 2 `drain` (magic power), `refresh`, `regenerate` (regen or poison; can kill).
- `Battle::advance` is the original's descending **threshold scan**: turn 1 starts at 75, later
  turns where the first actor of the previous turn acted. At each threshold the player's living
  units are scanned in order, then the enemy's; a unit whose initiative reaches the threshold
  and has actions becomes `current` and spends **all** its actions in a row.
- Experimental `strict_initiative` (Строгий порядок инициативы, off by default; Razdor's rule, not
  the original's): `Battle::strict_next` picks the living fighter with actions and the highest
  current initiative (ties: player side, then list place); the turn ends when none is left. A Bless
  that raises a unit's initiative after the scan passed its place therefore counts at once.
  `queue` follows the same order.
- `Battle::queue` predicts the order for the UI's small numbers on the cards.
- The turn limit (`BattleEndTurn`) ends the battle after its first action
  (`EndReason::TurnLimit`); the player wins if any of his units stand.

Magic drain (`Battle::drain`, dispatching on `GlobalOptions::drain_rule`): `Community` runs
`Battle::drain_community` (`Battle::drain_of`): from turn 2 the power drops by `ManaDrain` (or the
school's `DecSpell…`) down to `MinMagicPower` (or `MinSpell…`, +25 for undead Death), never below
0; `Concentration` adds instead. A mod with `MinSpell…` 0 drains casters to 0; that is the
original's behaviour, not a bug. `Old` runs `Battle::drain_old`, the exe's own block (0x484466):
fixed floors 15 / 15 / 25 by school and nature. The rule is set at load by `install::drain_rule`
from the install's `DiscordTimes.exe` (E9 at 0x484466 = Community), or without an exe from
`MinSpellLife` in `_Global.ini`.

The build (`GlobalOptions::build`, `data::Build`) is set at load by `install::build`, from the same
exe test: `Community12` (the default, everywhere in tests too) or `OlderCommunity`, the Evolution
Mod's exe (evolution-mod.md). Its drain is `build.drain_rule()`. The 1.2-only battle features are
gated by `Build::has_12_features()` (Flying, the NoHeal target filter and marks, PoisonArmorIgnore
piercing, Assault ×2/3 and its stat ×2, Evasion, Bleed, EternalGift, FateGift, PreventiveStrike,
the on-hit block after a spell). `data::apply_build` at load drops the bonus tokens the older token
table lacks (`Build::has_bonus`) and the per-type Evasion, ManaDrain and MinMagicPower. The numbers
differ too: Fortify 20 (`OLD_FORTIFY_PERCENT`), Stun 25% on a blow, 21% on a spell, none on a shot
(`stun_percent`), Splash 70/30 (`splash_factors`), the Elemental speed steps (`actions_for`). The
events read the build through `EventWorld::build`: opcodes 16–21 do nothing and opcode 14's unit
byte is signed (`events.rs`).

The beta build 1.2.1 changes the battle rules again (the spec:
`docs/reference/original-mechanics/community-beta-1.2.1.md` §1, §3), behind
`Build::has_beta_features`: one blow raises the attacker's AB and AS and the defender's DB and DS
by a percent of the neighbours and the row (`neighbour_percent`, `hold_line_percent`,
`raise_percent`, both sides of the blow in `physical_damage`); Bastion doubles AB, DB, DS and the
magic power once when the battle record is made, in its own building of defence 10 or more, not
every turn; ArmorBreaker takes 40% off the defender's DB and DS for the blow; Bleed takes 66% of the largest attack; CtrPoison stops at −15.
The new tokens (the Blades, Immunity, the Enchants, LifeDebt, Redirect, Herbalist) and the Amok,
Taunt and Control marks are in the same spec; the rules live in `src/rules/battle.rs`.

## 4. One action

All actions cost one action point and go through the same frame:

```
act_with(target, kind) / move_active(to) / pass() / own_cell() / skip()
  start_action(id)      actions -= 1; Bleed damage first (can kill the actor)
  run_case(...)         melee_case | shot_case | magic_case | friendly_case
  splash_follow_ups     Community Splash: the neighbours get the whole case again
  finish_action(id)     collapse the side when the actor is out of actions,
                        end_check (wipe-out, surrender, turn limit), advance()
```

- What a click on a cell does: `Battle::options(id, target)` → `option_at` decides
  Melee / LongStrike / Shot / Strike / Curse / Heal / Bless (magic over shot over melee;
  Flying and Ghost override). `targets(id)` and `moves(id)` feed the UI's highlights.
- Damage: `physical_damage` (485908; knight 80%, building defence, row-2 shot defence, Community
  hooks), `strike_damage` / `magic_strike` (protections, nature table), `heal_amount`,
  `bless_of` / `curse_of` (`bless_effect`, `curse_effect` scale with power).
- Hostile magic chooses at each run: a **weakened** target (`Fighter::weakened`) is struck,
  otherwise cursed. Friendly magic: heal if wounded (and the heal does something), else bless.
  With the experimental `bless_once` on (Razdor's rule, the owner's decision; off by default, the
  original's re-blessing, 48a93c): a unit is blessed at most once a turn. `option_at` then offers
  an already-blessed ally, in rows 1–2 or the reserve, only for a heal that does something, and
  `friendly_case` gives no second blessing to a Splash neighbour. Every battle AI (the original's,
  the hero's auto-battle, «Максимум») plans from `all_options`, so they follow the same rule.
- With the experimental `undead_poison_immune` on, no poison takes hold on an Undead unit
  (`Battle::poisonable`); off (the default), the original poisons them as any other unit.
- `on_hit` applies Community side effects (poison, bleed, stun, vampirism …); `kill_check`
  removes the dead (`died`) and runs on-kill bonuses; `collapse` moves rows forward when a
  side's front empties after its unit's last action. A counter blow or preventive strike that
  kills its striker (`answer_kill`) runs no on-kill bonuses, except the experimental
  `death_curse_counter` (off by default): then the answerer dies too, first (`curse_kill`).
- The result of an action is a `Hit` (target, kind, amount, buff, killed, counter,
  actor_died, splash). AI and auto steps return a `Step` (`Act`, `Move`, `Wait`).

## 5. The screen: `BattleView`

`BattleView::frame` runs every frame:
0. The map behind the battle is `world_view::battle_backdrop`: its picture (clear, map, fog,
   dim) is filled once into a render target (`render_cache::Cached`, owned by `BattleView`)
   and shown again while its key holds (screen pixels, interface scale and DPI, backdrop
   camera, tilt, fog, army and hero places). The map's animations (trees, water, marks, idle
   figures) stand still behind the battle by design. The game bar is drawn live over it.
1. `advance(l)`: plays the current `Fx` (slide → effect → optional echo for a counter or a
   death curse), cues sounds (`action_cue`), marks curse/bless signs as effects end;
   Esc → exit window; **Q** → `quick_battle` (`hero_auto_play_to_end`); **W** →
   `toggle_watch`; otherwise if no animation plays: a human side's unit → `player_input`,
   the computer's → `ai_move` (`hero_auto_step`) and a new `Fx`.
2. `Game::battle_write_back(&battle)` after every frame's action (0x4c4f8c / 0x4c57bc): HP
   into the squad and into the enemy army's troops (`ai::write_hp`).
3. `draw`, `controls` (Quick battle / Finish automatically / Watch / Speed / Take over).
4. Over (`end_shown`, `end_shows`): only once no `Fx` plays, as the original handles the end
   in Battle_Step (0x4c57bc → 0x4c50ec), run as the last animation ends (0x4b0135); the rules
   are over at the killing blow, but until its slide and effect end the strip keeps the blow's
   line, the window its close button and the pointer the acting side's. Units that the whole action removed elsewhere (a side that gives up after a counterblow's kill) stay on their cards until the echo has played (`Fx::shown`). Then a victory holds 2.5 s (`BATTLE_END_HOLD_MS`) then `close_won`; a defeat closes at
   once (`close_lost`: the defeat report `Dialog::defeat` 250 ms later, its «Выйти в главное меню» to the
   main menu, or «Загрузить последнее сохранение» to the newest save); a draw shows `result_overlay`. All call `Game::resolve_battle`.

The hit shake («Тряска от ударов», `Settings::hit_shake`, off by default; style only): where
`advance` marks a card as its effect ends, `feel` adds each damaging hit's strength
(`hit_strength`: the damage as a share of the target's max HP, a kill more, capped at 1; the
splash neighbours and a counterblow on the actor too) to `BattleView::shake`, which decays over
`shake_secs` (shorter with a fast animation). `draw` and `draw_fx` add its whole-pixel offset
(`shake_offset`, `SHAKE_FRAC` of the screen height at full strength) to the cells, the cards,
the XP cards, the effects and the hover outline. Hit tests keep the unshaken layout; the strip,
the panel and the window never move. Heals, blessings and curses do not shake, and a quick
battle (no effects) does not either. `RAZDOR_HIT_SHAKE=1` turns it on for snapshots.

`player_input`: a click on a card → first entry of `options(active, t)` → `act_with`; a click
on the active card with no option → `pass`; Space = own-cell action (`own_cell` semantics);
a click on an own empty cell → `move_active`. The rules apply the action **first**; `Fx`
keeps `before` (the fighters before it) so the cards show the change only as the effect ends.

The strip under the enemy rows is `strip_text`: the last log line while something plays
(`note_log`, 2.5 s), the original's exit hint on the player's turn (bold sheet, red tint
`EXIT_HINT_INK`, 4c3dcc), "nothing to do" in orange, or who is moving.

Highlights are the original's (`chrome::card_highlight`, states `chrome::Lit`, 4c57bc): the
actor (or the unit whose action plays) `Current`; on the player's turn every own-side cell in
`moves(active)` and every friendly unit in `targets(active)` `CanAct`, hostile targets `Enemy`,
the hovered one `Aimed`; the AI's target while its action plays `Aimed` or `OwnTarget`. They
are drawn over the portrait under the card's signs and pulse with the real clock.

The leave-battle window (Esc, or the red X; below) offers «Рестарт» (`ExitChoice::Restart`: this battle again from its
start, `restart_battle` from `restart_state`, as before 1607) and «Отступить» (`ExitChoice::Retreat`) where
`BattleView::retreat_offered` says so: `with_retreat`, `Game::can_retreat` read before the start, at any moment of the battle
(the owner's rule of 2026-11-17). «Отступить» closes the window and the frame calls `Game::retreat_battle`, which rewinds the
battle (§6) and returns to the map. The battle view has no arrangement, no sit-out check box and no wait for a first action.

Esc (or the red X) opens the leave-battle window (`saves::battle_exit_dialog(asking, retreat)`, laid out as
4d3620 in the original's pixels): «Выйти в меню», «Рестарт», «Отступить» (when the game allows it), «Клавиши» (phones),
«Отмена». «Выйти из игры» is the map's game menu's only. The battle window is not drawn while it is open, as the
original hides it. `RAZDOR_SCENE_BATTLE_EXIT=1` snapshots it over any battle scene (`plain`: the fallback window
without the install's picture).


The battle code («Код боя», a player's request, backlog 1677): `BattleView::new` (through `unbegun`) encodes the battle's
armies as they began (`battle_code`: `custom::from_battle`, each living fighter's type, level and worn items, the player's army
below, the wide row of the formation; `custom::battle_ai`: 2 maximum, 1 improved, 0 original) into `start_code`. The leave window
(Esc) has a «Код боя» button before «Отмена» (`saves::battle_exit_row`, `ExitChoice::BattleCode`): `copy_battle_code` puts
`start_code` on the clipboard (`window::clipboard_set`, as the custom battle's export), the window stays open and its warning
box shows the copy's message for 10 s (`live_code_note` → `battle_exit_dialog(.., note)`). The format is the one «Свой бой» reads.

## 6. End of battle and return to the map

`Battle::outcome` / `end_reason`; `end_check` handles wipe-out, surrender (a side left only
with `Surrender > 0` units gives up while both stand; its values become the winner's mana,
`surrender_mana`) and the turn limit.

«Отступить» (`Game::retreat_battle(&battle)`, at any moment `Game::retreat_open` allows it, i.e. `can_retreat`) rewinds the
battle. `Game::battle_undo`, taken by `start_battle`, holds the squad and the armies as the battle began; the retreat puts
them back, so nobody died, no HP, cell or troop changed, and the write-back of the fight is undone with it. For a garrison
fight it also keeps the garrison's troops (`BattleUndo::garrison`, the location's garrison as the battle began), restored
the same way: the building is as it was before the fight. It skips all of
the end of a battle: no `resolve_battle`, no XP, no loot, no events. The retreat leaves no chronicle entry: the battle is not in «Итоги» at all (no battle won or lost). The foe is cleared, the army stays on
the map with `ignore_until` 120 minutes ahead (as an army that withdrew; a garrison has none to set), the hero's route ends, and he goes back to
`back_to` when no army or building holds that cell (else he stays). Open: the 120 minutes
(`docs/OPEN_QUESTIONS.md`).

`Game::resolve_battle` → `settle_battle` (`src/rules/game.rs`):
- the formation is rebuilt from the battle grid (survivors keep their cells; the rest take
  free cells, `Formation::after_battle_slot`); the hero comes back with 1 HP if his army
  survives (`Battle::player_results`);
- Razdor's optional deviation «Сохранять расстановку» (`Game::keep_formation`, on by
  default, `Settings::keep_formation`): when on, every unit goes back to the cell it had before
  the battle, the dead too (`Game::return_to_cells`); a cell now outside the formation or already
  taken falls back to `after_battle_slot`, the living first. The cells are taken in
  `start_battle` (`Game::formation_before_battle`), before `begin`'s start fix, and used once;
  not saved: a save made during a battle reopens it and `start_battle` takes them again. Off,
  the original's write-back as above (`experimental-rules.md`);
- potions end, units follow their max HP, then XP is paid (`Battle::player_xp` →
  `experience::player_gain`), then the dead lose their spell slots and get `died_at`;
- the foe is cleared, the AI rescoring is marked dirty (`mark_dirty`, `recount_hero`);
- victory over a garrison: building captured (`give_to_player`), treasure, worn items, loot
  rolls (`take_items`); over an army: gold and wages (`player_victory_gold`), its items;
- returns `BattleResult` (Victory / Defeat / Withdrew); a victory carries `over: Beat` (the
  army's shown name, or the garrison's place with its owner's name and whether it is ruins)
  for the report's first line; then `run_script` runs the scenario events (an army beaten),
  their results queue in `Game::pending`.
- The victory report (`Dialog::victory`, text by `dialog::victory_markup`) is built from the
  install's `[Event]` lines as 0x4a9d88 builds it: `Victory` / `VictoryBuilding` /
  `VictoryRuines` (or the `NoName` ones) in white, then `VictoryEmpty`, `VictoryGold`,
  `VictoryItems`, `VictoryMana` after empty rows.

XP (`experience.md` §3): `Battle::pool` from the enemy's starting strength, own HP lost, the
pre-simulation's predicted loss and the worst turn; `Battle::xp_awards` splits it by row and
activity (`useful`, `taken`); only a victory pays the player.

## 7. Auto-battles

| Entry | Who plays the player's side | Used by |
|---|---|---|
| `Battle::ai_step` / `auto_play_to_end` / `auto_step` | the original's AI | AI-vs-AI (`ai::fight`), pre-simulation, difftests, cheats |
| `Battle::hero_auto_step` / `hero_auto_play_to_end` | the hero's rules (no front-row retreat; a healer/blesser with nothing to cast keeps its cell) | `BattleView` quick battle (Q) and watch (W) — Razdor extra, main only |

Both play the enemy with the original's AI. A plan that cannot be carried out ends the unit's
turn (`skip`). `AUTO_PLAY_STEPS` caps a run. Off-screen battles between AI armies are built
in `src/rules/ai.rs` (`fight`, `simulate`, cached) with `set_simulation`.

## 8. Invariants and traps

- **Never compute battle results in the UI.** `BattleView` reads `Hit`s; tests assert on the
  rules.
- The battle is written back after **every** action (`battle_write_back`); a crash or a load
  mid-battle depends on it. Enemy troops are matched by `battle_troops` order.
- A battle begins at its start (`BattleView::new`). A replay decides it per battle from its record (`recording/hook.rs`
  `Playback::new`, `playback_deploys`): a battle whose record has a `Begin`, a `MoveCard` or a `SitOut` before it ends waits
  for its first action (the recorded `Begin` begins it); any other is begun at its start, as the game began them before 1607
  and as the difftests' battles still do (`play.rs` `start_battle`). A retreat is no deployment by itself: a record with a
  retreat and no moves plays from the battle's start. A quick battle of a deployment records its `Begin` before `HeroAutoPlay`,
  so it counts as deployed. A deployed battle's first act without a `Begin` still begins it after the enemy's turns
  (`play.rs` `battle_act`, the legacy path). The entry-point test (`every_entry_point_that_changes_the_game_records_or_is_listed`)
  keeps the `Battle` and `Game` entries recorded.
