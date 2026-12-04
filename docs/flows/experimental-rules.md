# Experimental scenario rules

The `...` button beside Next on the scenario screen opens nineteen independent switches,
all off by default for new games. The last five (`bless_once` through `rear_service_flat`, below) and `building_store`
are the parity switches: off gives the original's rule, on gives Razdor's rule of today. Choices reset when
starting a new playthrough from the main menu.
Returning from hero selection preserves the selection. The switches cannot be changed
for an existing game through this menu.

- **All special bonuses simultaneously:** retain the unit type's ability and distinct
  equipped-item abilities. Repeated copies of an ability do not multiply its effect.
  PoisonS supersedes Poison, GodStrike supersedes GodAnger, and OldVampirsGist supersedes
  VampirsGist. Other distinct abilities use their existing battle phases and order.
  Stat modifiers from equipment continue using the existing calculation, independently
  of this switch. Negative abilities are retained too.
- **Six equipment cells** («Шесть ячеек снаряжения», default off): a unit has six item cells
  (the four classic ones plus a third pair), otherwise four. The count is `items::slot_count`
  and follows only this switch. It is fixed for a playthrough; the menu edits a new game's
  rules only, so no unit can wear items in cells 5–6 while the switch is off.
- **No item limits** («Без ограничений на предметы», default off): any wearable item goes on any
  living fighter while a cell is free. `items::slot_for` skips the class checks (a shield's blow,
  a blow weapon's melee, a shot weapon's range, a staff's magic), the school and holy-item checks,
  the crown's own refusal (`NotAllowed`: the crown goes on any unit), the one-weapon refusal
  (`SecondWeapon`) and the one-per-kind refusal (`SameType`). What stays: potions and goods are
  not worn (`NotWearable`), the dead wear nothing but a reviving potion (`Dead`), and a full unit
  has no cell (`NoFreeSlot`). Battle needs no change: a worn item's attack and magic power count only where
  the unit's own level has them (`items::rebuild_stats` zeroes the others), so a bow gives a
  warrior no shots and a staff gives a non-mage no power. A repeated item is refused by
  `SameType` in the classic rules, since it has the same kind.
  Saves write `unlimited_items` only. An older save with multiple rings, multiple amulets,
  multiple weapons, or duplicates allowed (`allow_duplicate_items` true, or `no_duplicate_items`
  false) loads with it on (`RulesWire`).
A save without `six_cells` (before the switch) gets `six_cells = multiple_rings || multiple_amulets`,
so a playthrough that already had six cells keeps them and no worn item is lost.
- **Free units** («Бесплатные юниты», default off): `Game::unit_wage` returns no wage for the
  player's units, so `bills`, `wage(i)`, `daily_wages`, `daily_mana_wages`, the noon payment, the
  short-of-money check and the cards all read 0. Hiring, healing, resurrection and refunds keep
  their prices (they never read `unit_wage`). Garrisons and AI armies were never billed through it.
- **Automatic promotion** («Автоматическая прокачка», default off): `Game::auto_promote_unit`
  takes every open option (`Unit::promotions`) of a squad member other than the hero at once, to
  an option drawn by the game's RNG (`self.rng`, one draw per promotion, so saves and replays keep
  their stream), and looks again while one is open (at most 8 promotions, a guard against a cyclic
  tree). It runs for every squad member after a battle (`settle_battle`, after the XP and the
  deaths are settled, before the result is reported) and after an event's XP to a player's unit
  (`unit_gains`, script.rs). The «Не напоминать» switch hides only the reminder and does not stop
  it; a corpse is not promoted (it waits until it lives again), and the hero never is. The level-up report still lists the
  level the battle reached. The promotion shows in the army window only (no separate message).
- **Units don't die** («Юниты не умирают», default off): `Battle::player_results` gives a dead
  fighter of the player's 1 HP while the army survives (any living player fighter at the end),
  the same way the hero does; the classic rule leaves it at 0 (`0x4906a0` for the hero). A wiped
  army keeps today's result. The battle has no summoned units: the engine's fighters are the
  squad's living units and the enemy's, and the only non-kept death mark (`kept_death`) belongs to
  AI troops. Corpses from an earlier battle are not fighters, so they stay dead. The revived unit
  keeps its spells and XP; the battle's `lost` count does not include it.
  A map spell on the army (`Game::spell_on_player`, an enemy's or an event's) is covered the
  same way while someone lives: each unit it killed gets 1 HP after the spell's own slot strip
  (so it comes back without spells), corpses from before the cast stay dead, and the cast's
  `killed` counts only units dead at its end. A wiped army is lost as before.
- **At most two potions per character:** two successful drinks between army battles,
  including instant healing and revival potions. Failed attempts consume neither an item
  nor a count. The counter survives saving, loading and campaign carry-over, and resets
  alongside the existing potion block after a battle.

- **Faster AI** («Ускоренный ИИ», default off, `fast_ai`): one switch for two planner searches
  (`ai::search_for`). On maps of 300×300 cells (`ai::window::MIN_CELLS`) or more, each AI plan
  floods only a square window of radius 64 around the army (`ai::window::RADIUS`); seeds outside
  it move to the window's nearest open border cell, valued at their own value plus their octile
  distance times the map's median passable cost times 2 (`ai::window::step_estimate`). The window
  is off on smaller maps: measured on the 200×200 map «Другой берег», it was 10–20% slower there,
  the 129×129 window covering most of the map. A plan with exactly one target cell is an A* path
  to it (`ai::direct`) at any map size, instead of the flood and the descent: its objective is the
  flood's (the cell left is charged), erased cells are closed except the target, and no path (or
  an erased target) gives no direct plan, so the normal planner makes it (the window where it
  applies, else the whole-map flood). Razdor's own choice: armies move a little differently from
  the original. See `battle-ai.md` §5c.

The switch is saved as `fast_ai` in the rules block, read with a serde default (old saves have it
off).

- **Bless once a turn** («Благословение раз в ход», default off, `bless_once`): a unit is blessed at
  most once a turn. On: an already-blessed ally is a target only for a heal that does something
  (`Battle::option_at`), a Splash follow-up gives no second blessing (`friendly_case`), and the AI's
  bless pick skips a blessed unit. Off (the original, 48555b, 4857fb → 484b64, 48a8d3–48a93c): a
  blessed wounded ally with a heal of 0 is blessed again, a reserve caster tends every reserve unit,
  and blessings add up. Razdor's softlock guard (not the original, `friendly_case`): with it off, an
  Elemental blessing's actions part is not applied to a unit already blessed this turn, so a reserve
  Elemental caster's turn ends. See `battle.md` row 2.
- **Poison spares the Undead** («Яд не действует на нежить», default off, `undead_poison_immune`):
  on, no poison takes hold on an Undead unit and the AI counts none (`Battle::poisonable`). Off, every
  poison works on every nature (48b299–48b2bd, 48b398, c2639c, c2a27c, c25c43, c259da). `battle.md` row 50.
- **No spell book limit** («Без предела книги заклинаний», default off, `unlimited_spells`): on, every
  spell of the book is castable and the shop sells into any book. Off, a spell past the book's first 15
  is known (events still teach it) but not castable (`Game::in_cast_reach`, which the book window's
  clicks read; the shop refuses a book of exactly 15 (`Game::spell_room`, the original's bug, kept).
  `magic-items.md` §2, row «Event learning past 15».
- **Merchant discount from an item** («Скидка торговца от предмета», default off, `merchant_item`): on,
  a Merchant item in the hero's pack gives the Merchant prices (`Game::has_merchant`). Off, only a unit
  of the army with the bonus does (dead counts). `economy.md`, «Merchant discount source».
- **Rear Service always −30%** («Интендантство всегда −30%», default off, `rear_service_flat`): on, every
  Rear Service cut is ×178/256. Off, the original's test (0xc250e4 → 0xc25001): ×178/256 while the
  player's stored income is not 0, else ×78/256. `Game::rear_service_factor`, read by `daily_wages`
  and the AI's own quartermaster cut (`Game::rear_cut`). `economy.md` §1 step 7 and «Rear Service».
- **Store in your own buildings** («Склад в своих зданиях», default off, `building_store`): on, a
  building the player owns, with the hero in it, shows the store tab (`Tab::Store`) while its
  treasure holds items; a press takes one into the pack (`Game::take_from_store`). Off (the
  original's rule: the garrison's loot stays in the record, 0x4a473c; only a hero who beats the
  garrison loots it, 0x4c50ec): `town::tabs` offers no store tab, `store_here` is empty and
  `take_from_store` is refused. Razdor's own (the owner's request), so off is the original.
  Old saves and hand-overs read it ON (`RulesWire`); a settings file's remembered choice reads it
  OFF (`remembered_rules`). `towns-economy.md`, «Store».
- **Death curse on counter blows** («Проклятие смерти при контрударе», default off,
  `death_curse_counter`, backlog 1467): on, a counter blow or a preventive strike that kills a
  DeathCurse unit (or a Ghost under its condition, the same test as a normal kill) takes the
  striking unit with it: the answerer dies first, its remaining HP counted in its side's damage
  taken (`Battle::answer_kill`, `curse_takes`, `curse_kill`). Off (the original's rule, 48b49f and
  48a3f0: no on-kill effects for a counter blow): the answerer survives. Part of the «Правила Раздора» preset (the owner's rule, 2026-11-08: Razdor's fixes join it). Old saves and settings files have no key and read it OFF. `battle.md`, «Counterblow».
- **No corpses in garrisons** («Мёртвых не оставлять в гарнизоне», default off, `no_corpse_garrison`; a player's report, the owner's decision 2026-11-12): on, a fallen unit (hp 0) is refused by a castle's or fort's garrison, both ways (`Game::leave_in_garrison`, `Game::swap_with_garrison`, `ServiceError::Dead`). Off (the original's rule, 0x4c653c and 0x4c6f50: only the hero and named units are refused, so a corpse moves both ways; a corpse kept in a castle starts the plague): a corpse goes in and comes out. Part of the «Правила Раздора» preset. Old saves and settings files have no key and read it OFF. `towns-economy.md`, «Garrisons»; `economy.md` §2.
- **Strict initiative order** («Строгий порядок инициативы», default off, `strict_initiative`; a player's report, "random" turn order): on, the next actor is always the living fighter with actions and the highest current initiative (ties: the player's side, then its list place), so a unit whose initiative rises mid-turn (Bless, Шквальная атака) acts at once. The turn ends when none is left. Off (the original's threshold scan, 0x489ca0): a unit whose initiative rises after the scan passed its place waits for the next threshold. Part of the «Правила Раздора» preset. Old saves and settings files have no key and read it OFF. `battle.md` §3 (`Battle::strict_next`, `queue`).
- **Experience kept on promotion** («Опыт при повышении сохраняется», default off, `keep_xp`; the owner's decision, 2026-11-23: it moved here from the «Бой и армия» settings, which lose its row). On, a promoted unit keeps its XP (`Unit::promote`); off, the original's reset (0x4b1df0, backlog 1529). A «Исправления» switch: alone it makes the run green with a «Р». Part of the «Правила Раздора» preset. Old settings and saves are read as below (`Game::take_old_keep_xp`, `save::encode_json`).
- **Arrange new units** («Расстановка новых юнитов», default off, `arrange_new_units`; motivating case: the «Наёмники» map «Начало», where the start event gives two mercenaries and a battle starts at once). Off: a unit an event adds takes the original's cell, in the order reserve, back, front (0x495ce0, `Formation::new_unit_slot`). On: units already in the army never move. A new unit goes by its role: a warrior goes front, else reserve, else back; a shooter, mage or healer goes back, else reserve, else front. A weak unit (tactical strength below half the median of the army's living units) goes to a free reserve cell first. If the hero was alone when the event added units (`Game::hero_alone`), the whole army is auto-arranged as the original arranges a side (483b3c), then weak newcomers go to the reserve; an archer or mage hero moves back when a warrior joins. `Game::arrange_joined` does this; `EventWorld` calls it when an event adds units. Hiring is unchanged. Part of the «Правила Раздора» preset. Snapshot key `arrange` (`RAZDOR_SCENE_EXPERIMENTAL`).

Saves: each switch is written as its own key. A save (or a `NextMap` hand-over) from before the five
parity switches (or before `building_store`) has no key for them, and those read ON (`RulesWire`): the
rule that save had. A save with no rules block at all (before the rules were saved) gets
`ExperimentalRules::before_the_rules_were_saved`: the six ON (the five parity switches and
`building_store`), the eight others off. The settings file's remembered choice (`language::Settings`) is
different: a key it lacks reads OFF (`remembered_rules`), so a new game starts from the original. It is read where the plan is made: `ai::search_for` turns the rules and the map's size into
the `flood_pool::Search` that every plan carries (in its input, so the worker threads compute it
the same way; `compute_routed` reports the route for the tests). With it off `Search::default()`
is the original's flood, and `ai_fingerprint` is unchanged.

Rules apply to all armies, including opponents, garrisons and subsequently recruited units.
They live in an isolated per-playthrough Content copy so menu choices never mutate an
installation's shared definitions. `Game.experimental` is the persisted source of truth;
loading rebuilds the runtime Content copy from this field before setting up the AI.

A save writes `unlimited_items` and `six_cells`; the four older item keys are read, never written. Format 12 is unchanged by the switches.

Save format 11 stores the rules in Game and the campaign hand-over record, potion counters
and noncombatant marks in units. Missing rules in older saves use false values, except the parity switches and `building_store` (see above: ON). Manual saves, autosaves, restarting the same scenario
and advancing to the next campaign map preserve the rules. Older Razdor builds reject
format 11 rather than silently dropping the experimental rules.

Save format 12 stores each unit's item cells as six (`items::MAX_SLOTS`); a format 11 save's
four load with two empty cells added (`items::deserialize_cells`). Which cells the rules use
is `items::slot_count(content)`: every search, equip and count reads only those, so the classic
rules never see cells 4 and 5.

In battle, all active abilities survive fighter creation. FateGift consumes only itself
when triggered; Neutralize removes all current abilities. Existing phase order governs
combinations (for example, a fatal hit can trigger FateGift before Neutralize removes the
remaining abilities). Abilities still retain their attack-type and other applicability
conditions; enabling them does not make every ability trigger on every action.

The shared unit panel lists the unit's description first, always whole, and under it the active
abilities in a bounded region of eight rows. Only that region scrolls, using the wheel over it or
its scrollbar. Abilities carry no source line.
Name, stats, equipment slots and the panel's outer bounds remain fixed. Hero class traits
and state lines share the region with unit abilities.

For reproducible screenshots, `RAZDOR_SCENE_EXPERIMENTAL=bonuses,items,...` enables
rules in snapshot scenes; `RAZDOR_SCENE_RULES=1` opens the options over `scenarios`, and
`RAZDOR_SCENE_BONUS_ITEMS=1` equips available distinct bonus items on the hero in an army scene.

## Map spells reach any army (not a switch)

Razdor's own (the owner's decision, 2026-11-02): a map spell may aim at an army on any explored
cell, the water and the bridges included, from land and back. The original refuses those
(0x4cbf20, magic-items.md §3.5: the cell must be passable on the hero's movement map). The
check is `Game::spell_can_reach`, used by `Game::curse_aim`, `spell_targets` and the
target-mode ring. Only the terrain test is lifted: the cell must be on the map and explored,
and range, ownership, the hero's own cell, buildings and the friends' meeting rule are as before.
There is no option for it.

## Noncombatants

Since 2026-11-15 this is normal play, not an experimental switch: the setting «Отключение бойцов» is gone and the army
window's check box is always there (`Unit::battle_disabled`, honoured in a live game). The arrangement's one-battle check box
«Не участвует в этом бою» is a deployment act (`battle.md` §2). The paragraph below is the old description.

Advanced settings (the regular settings window's More button) has **Unit battle
participation**, off by default. With it enabled, select a living non-hero in the army
window and tick the **Exclude from battles** check box (`Не участвует в боях`) above the «Не напоминать» row, both in the block above the dismiss box (it grows upward when both do not fit). After it is ticked or unticked the unit's selection is cleared.
The card and unit panel identify a marked member. The hero cannot be excluded.

Only the player-side fighter list changes, both when attacking and defending. Marked
members remain in the squad, reserve their formation cells, require their usual wages,
retain their HP and remain ordinary living records for quest presence/death conditions.
They are absent from battle XP shares and the battle's starting participant count. Other
world systems and scenario-awarded experience retain their existing rules.

The preference is stored globally in audio.json, while each mark is saved with its unit
and carried to the next map with that unit. Disabling the preference restores everyone's
battle participation without deleting their marks. Marks apply to the hero's army; units
transferred into a world garrison use that garrison's ordinary troop records.

Snapshot scenes can mark a member using `RAZDOR_SCENE_BENCHED=<squad index>`; enable the
global preference in an isolated snapshot save directory to display its controls.

## Formation after battle

«Сохранять расстановку» (`Settings::keep_formation`, `Game::keep_formation`) is Razdor's
deviation, asked for by the owner ("why is the army's layout a bit different at every new fight?"),
on by default, in «Ещё…». The original rewrites the army's formation
after each battle from the cells the battle left (4988c0), after its start fix (4d2141) and its
collapses (489f50): survivors keep the cells they ended on, the rest take free ones. On, every
unit that was in the army before the battle goes back to its cell from before it, the dead too.
A cell that is outside the formation or taken falls back to the original's rule. HP, XP, deaths,
items and the rest are unchanged. Off, the original's write-back. The difftests and replays
build `Game` with the flag off (`Game::new`), so they keep the original's rule.

## Travel and Shift shortcuts

The route is the original's: stationary guards and armies with a meeting waiting next to the hero
close their cells, and other armies are walked through and fought on the step. Clicking an army
directly selects it as the intentional target, including pursuit.

Holding either Shift key while clicking a garrison/squad card transfers the unit to the
other formation's first available place. Existing restrictions on heroes, named units,
dead units and capacity still apply; retrieving an unpaid garrison member pays the normal
price immediately. Shift-clicking a backpack item equips it on the hero, or drinks it if
it is a potion. Shift-clicking worn gear returns it to the pack. Failed quick actions
keep the item and show the existing refusal. All equipment rules and potion limits apply.

## The rules window (new_game.rs `experimental_menu`)

The choice is remembered (the owner's yes, 2026-11-02): when the window closes (OK, Esc, Enter or its close button) and when a game starts, the nineteen switches are written to `settings.json` (`language::Settings::experimental_rules`, all off on an older file, and a switch whose key a file lacks is off, `remembered_rules`). `open_list` starts from them, so the scenario list's «Экспериментальные правила включены» label shows a remembered choice too.

Opened from the scenario list's «Экспериментальные правила» button. Its top is the «Правила» choice (`ExperimentalRules::preset`, `set_fixes`; the owner's decision, 2026-11-22): two buttons, «Правила DT» (every «Исправления» switch off) and «Правила Раздора» (every one on), the one that is the choice drawn pressed. A mix made switch by switch is «Свои»: neither is pressed, and the state line under the buttons says so. A press sets only the fixes; the cheats stay. The window lists the nineteen switches in two headed groups, from `SWITCHES` (one `Group` per switch; a test checks every saved switch is in the table): «Исправления» (`Group::Fixes`: `fast_ai`, `bless_once`, `undead_poison_immune`, `unlimited_spells`, `merchant_item`, `rear_service_flat`, `building_store`, `death_curse_counter`, `no_corpse_garrison`, `strict_initiative`, `arrange_new_units`, `keep_xp`), then «Читы» (`Group::Cheats`: `simultaneous_bonuses`, `unlimited_items`, `two_potions`, `six_cells`, `free_units`, `auto_promotion`, `undying_units`). The choice and both headers scroll with the rows (the grid starts under the choice, `grid_top`; each group has its header, `hdr_h`). Its scale is `display::popup_o`
fitted to the screen. Its nineteen rows and OK are touch targets (40 dp on a phone); its texts are one
px per dp on a phone, grown with the text size (`button_grow`) and never under Normal; the hints
wrap to its width and the window grows with them. The rows take one, two or three columns: the
fewest whose height fits the screen (a phone's landscape takes two or three), and the window takes
the screen's width. The hint lines of the free-units and units-don't-die rules show only while those are on (they say «армии героя»: both rules touch the player's units only). Every label is drawn at the same size; a label too wide for its column wraps to two lines, and every row is then two lines tall. On an upright phone the window is at most 60% of the screen high and has one column; a phone held landscape scrolls its columns the same way when they do not fit (the hints are the last scrolled lines in both). The window keeps a strip at the right on any phone, so the columns clear the bar. The rows and hints scroll between the title and the OK button (a swipe, the wheel, the bar at the right; `RULES_SCROLL`, kept until the game ends, `RAZDOR_SCENE_SCROLL` for a shot). A row toggles only on a press inside the visible view. Any window that overflows the screen scrolls the same way. Snapshot:
`RAZDOR_SCENE=scenarios RAZDOR_SCENE_RULES=1`, with `RAZDOR_SCENE_EXPERIMENTAL` keys
`bonuses,items,potions,cells,free,auto,undying,fast,bless,poison,spells,merchant,rear,arrange`; the mobile check's case «rules» (the preset off), «rules-preset» (the preset's six on, `RAZDOR_SCENE_EXPERIMENTAL=bless,poison,spells,merchant,rear,store`) and the UI regression case `rules-preset-1280`.

## Battle AI: Caster guard (Максимум)

Advanced settings (the «Ещё…» window) have **«Бережёт магов»**, on by default (the owner shipped it without the poll, 2026-10-31)
(`Settings::max_guard`, saved in the settings file, not in a save; `Game::max_guard` and
`Battle::set_max_guard` are set from it when a battle starts, as `Game::max_ai` is). It is a
gameplay change of the «Максимум» AI; the switch stays so a player can turn it off.
With it on, «Максимум» does not move a mage or healer of its side into a cell where one action
of an opposing unit kills it, while another move leaves none exposed (`battle-ai.md` §8,
`Battle::guard_moves`). Off, «Максимум» plays as before (the `max_bench` baseline).

## The run's mark (1532)

The run's mark (`Game::note_settings`) comes from the playthrough's rules, which are fixed for it (`Game::experimental`, not the window's setting). A «Читы» switch on makes the run yellow, with the first cheat on as the reason (`first_on_in(Group::Cheats)`). Only «Исправления» on (any subset) makes it the green mark with a «Р» (`Level::Fixes`, reason `Rule` with the first fix on): it counts as completed. Order: green, green «Р», yellow, red; the mark only rises (grey is retired, 2026-11-23). Stored yellows from older runs stay yellow (no downgrade); the cloud's `MarkLevel::Fixes` ranks between green and grey (`cloud/merge.rs`, `server/src/cloud.rs`). «Максимум» (`Settings::max_ai`, «Сила ИИ в бою») gives the same green «Р» (`Level::Fixes`, reason `Setting` «Battle AI strength»; `ui::audio::Settings::gameplay_differs_from_original`). DT's own options (the improved AI, the wide front row, the impossible difficulty, the pursuit) never count, at any value. Old grey marks are re-graded on read (`marks::regrade`, on `marks.json` and in saves): DT's options to green, «Максимум» or kept XP to `Fixes`; see `saves.md`.

Inherited switches (backlog 1601): a save from before the six `INHERITABLE` switches (the five parity
switches and `building_store`) reads their missing keys ON, the rule that save had. Those switches are
marked in `ExperimentalRules::inherited` (one bit each, fixed numbers), and `first_on` skips them, so
an old run is not made yellow by a rule the player never chose. Rules play is the same. `RulesWire`
writes the names in its `inherited` list, so a re-saved file still says they were inherited. A
new switch whose missing key reads ON (it keeps a rule older saves had) gets an `INHERITABLE` bit; a
switch whose missing key reads OFF needs nothing.
