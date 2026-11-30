# Razdor Studio: tool panel and story editor, research (2026-12-01)

Research for the next Studio round on branch `studio-ui-2026-12-01`. Nothing here is decided: section 7
holds the questions for the owner. No code was written and no build was run. Line numbers are from this
branch at `6c7a9881`.

Words used below:

- **parity**: DTMapEdit or the `.DTm` format has it.
- **extension**: only the `.rzpack` format or the Studio has it.
- **raw events**: an imported map's `.DTm` event records, kept field by field in `maps/<id>/events.dtm.toml`.
- **typed triggers**: `triggers/*.toml` and `dialogs/*.toml` of a package (`docs/reference/rzpack-format.md`
  §"Triggers and dialogs").

Sources: the code of this branch, `git show` of `origin/v2-packages` and the two `origin/research/studio-ux-*`
branches (file lists, sizes and signatures only, bodies not read), the public specs in `docs/reference/`, and
the local RE notes in `docs/notes/mapedit/` (not in git, may be missing). Web pages are cited only when an
agent fetched them. Items without a fetched page are listed as not sourced.

## 1. Current Studio state

### 1.1 What exists

- One workspace, `WsKind::Map` (`src/ui/studio/workspaces.rs:19-25`). Dock tabs (`src/ui/studio/mod.rs:83`):
  FileSystem, Map, Script, Problems, Output, Minimap, Stamps, Palette, Layers. There is no Inspector, Events
  or Dialog tab.
- 16 tools (`src/ui/studio/map_tab.rs:55`): Select, Army, Point, Object, Building, Terrain, Hills, Forests,
  Fill, Marquee, Lasso, Wand, Eraser, Eyedrop, Stamp, Hand. `Tool::places()` (`map_tab.rs:121`) is true for
  Army, Building and Point.
- Default dock (`workspaces.rs`, around l.103-107): left column `[Palette, Stamps]`, right `[Layers, Minimap]`
  with `FileSystem` above, an optional `Script` tab beside the map. Drawer: Problems, Output.
- `src/ui/studio/palette.rs` is the command palette (Ctrl+Shift+P), not the tile palette.
- Sizes: `src/ui/studio/map_tab.rs` 2089 lines, `mod.rs` 1693; `src/studio/` 22 files (largest `mod.rs` 1065,
  `edit.rs` 943, `brush.rs` 652).

### 1.2 The sidebar bug

The left panel shows the terrain list under every tool.

- The panel is the dock tab `Tab::Palette`, drawn by `Viewer::palette_dock` (`src/ui/studio/map_tab.rs:1308`,
  dispatched at `src/ui/studio/mod.rs:1427`).
- `palette_dock` never reads `self.canvas.tool`. It always draws two lists: the terrain swatches (a loop over
  `DEFAULT_PALETTE`, `map_tab.rs:1315`) and a fixed six-row "Objects" list (hills, forest, dead forest,
  thicket, mountains, stones; `map_tab.rs` around l.1333-1369).
- `set_tool` (`src/ui/studio/mod.rs:998`) changes canvas state only (`tool`, `paste`, `float`, `move_mode`,
  the gesture). It changes no dock content and focuses no tab.
- The link runs one way: a palette click sets the tool (`Pick::tool` and `Pick::apply`, `map_tab.rs` around
  l.97-118). There is no tool to panel direction.
- What does follow the tool is the options bar above the canvas (`options_bar`, `map_tab.rs:1183`): brush
  controls for Terrain, Eraser, Hills and Forests, and a bare text `ComboBox` for Army (`:1210`,
  `ARMY_MODELS`), Building (`:1219`, `BUILDING_NAMES`) and Object (`:1230`, `OBJECT_KINDS`). Point has only a
  hint. So units and buildings have no list and no thumbnails anywhere.
- A layout change must bump `MAP_LAYOUT = "rzpack-map-1"` (`workspaces.rs:15`), or saved layouts keep the old
  one. A tab-focus mechanism exists (`self.pending_tab = Some(Tab::Script)`, `mod.rs:1150`).

Likely fix (opinion, for the grilling): the Palette tab's body is chosen by the active tool, as DTMapEdit's
grid does (section 2.1). Switching dock tabs on a tool change is the weaker option: it fights the user's own
layout.

### 1.3 Story editing: none

- No event, trigger or dialog form exists. The only trace is `src/studio/texts.rs:59-63`, which collects ids
  from `triggers/*.toml` and `dialogs/*.toml`, and a comment at `texts.rs:118` ("a minimal stand-in for
  `studio::characters`, not ported yet"). Triggers and dialogs are edited as raw TOML in the `Script` tab.
- The pack side is here: `src/pack/triggers.rs` (2447 lines: reader and checks), `src/pack/vocab.rs` (1099
  lines: the one vocabulary, `VOCAB`, `Section`, `Ty`, `of_section`, `nearest`, `json_schema`),
  `src/pack/dtm_events.rs`, `import_dtm.rs`. Both files have the same line count on `origin/v2-packages`.
- The trigger **runtime is not on this branch**: there is no `src/rules/triggers.rs` and no `src/lua/`. A
  package's typed triggers parse and check here, and nothing runs them. `main` has none of it either.
- `origin/v2-packages` has the runtime and the old story editor:

  | File on `origin/v2-packages` | Lines | Role |
  |---|---|---|
  | `src/rules/triggers.rs` | 2475 | trigger runtime |
  | `src/lua/mod.rs`, `field.rs`, `bootstrap.lua` | 441, 557, 253 | Lua field battles (`start_battle rules = "lua:…"`) |
  | `src/studio/story.rs` | 893 | story model: `Arg`, `ArgSpec`, `Options`, `Row`, `Section` |
  | `src/studio/story_graph.rs` | 503 | graph of triggers and dialogs |
  | `src/studio/vars.rs` | 247 | variables model |
  | `src/ui/studio/story.rs` | 865 | story tab |
  | `src/ui/studio/story_forms.rs` | 478 | generic row editor: `row_editor`, `list_editor`, `value_widget`, `text_cells` |
  | `src/ui/studio/inspector.rs`, `inspector_kit.rs` | 222, 470 | inspector for the map selection, field kit |
  | `src/ui/studio/vars.rs` | 125 | variables tab |

- Port realism (from signatures and imports only): `story_forms.rs` is a generic editor over the vocabulary
  (one widget per argument type, add, move and delete of rows). It imports `razdor::pack::triggers`,
  `razdor::studio::story` and `super::forms`. The first is here unchanged; the other two are not on this
  branch. `inspector.rs` takes `Workspace`, `Package`, `Selection`, `MapFile`: types that were rewritten in
  the current Studio, so it needs adapting, not copying. Estimate: the model (`story.rs`, `vars.rs`, about
  1100 lines, no UI) ports nearly as is; the UI (about 2100 lines) ports as a base that is then fitted to
  the current docks, commands and undo. Cheaper than a rewrite, as long as the first step is a code read.
- The old `.DTm` editor is still in the tree (`src/editor/events.rs` 737 lines, `src/ui/editor/events.rs` 671):
  a form over the raw `Event` record. It is the abandoned editor, but its field list is a ready reference
  for a raw-event form.

### 1.4 Earlier research (2026-11-04, on the old v2-packages Studio)

`docs/research/studio-ux-editor-patterns.md` on `origin/research/studio-ux-editor-patterns` (218 lines) and
`docs/research/studio-ux-egui-capabilities.md` on `origin/research/studio-ux-egui-capabilities` (232 lines).
Their line numbers describe the old tree: do not use them here. Overtaken since then: the command palette,
layers, selections, the Phosphor icon font and dock serde are built on this branch (their "Lucide" choice is
stale). Still useful:

- Thumbnails: `egui::ColorImage::from_rgba_unmultiplied` + `Context::load_texture` (portable), or
  `TextureId::User` mapped to a raw GL id (GL only). Open: memory for a few hundred sprites, and whether
  `DtArt` keeps the RGBA after upload.
- Inspector: `CollapsingHeader`, `Grid`, a field search, a revert marker per changed value.
- Drag reorder: built in (`Ui::dnd_drag_source`, `Ui::dnd_drop_zone`); `egui_dnd` 0.12.0 fits egui 0.31.
- Its «Сюжет» recommendation: a list of triggers on the left, the chosen one's conditions and actions on the
  right, the map kept visible so a zone can be picked on it, a Test command in the event's menu, search by
  name.

## 2. DTMapEdit inventory

Public references first: `docs/reference/editor-guide.md` chapter 5 "Events" and chapter 7 (limits),
`docs/reference/dtm-format.md` §9 (the event record), `docs/reference/original-mechanics/events.md`. The
window-level detail below is from the local RE notes `docs/notes/mapedit/subsystems/main-window.md` and
`records.md` (not in git); addresses are DTMapEdit.exe.

### 2.1 Tool panel (`main-window.md` §3; sbMainButtonClick 0x5aa0f8, DGridClick 0x5aaa7c)

- ONE palette grid (3 columns) whose content follows the page button:

  | Page | Content | Size buttons 1..6 |
  |---|---|---|
  | 0 terrain | 16 terrains | brush size |
  | 1 hills | grouped by footprint size | pick the group |
  | 2 forests | tree types | 2..6 = family lists |
  | 3 buildings | pictures, footprint from the picture | disabled |
  | 4 items | 9 cells (kinds 1..9; kind 10 unreachable) | disabled |

- The pages are an accordion: the current page's caption goes bold, the grid moves under it, the later page
  buttons slide below.
- Delete is disabled on page 0. A palette click leaves the Info and Delete modes. Move (MiMoveClick 0x5b1df0)
  is a mode that any page button, size button or Space leaves.
- Armies are not in the grid: they come from a menu (RebuildArmyMenu 0x5af524) grouped undead / style 0 / 1 /
  2. Buildings also have a menu (RebuildBuildingMenu 0x5aee20).

So the original's palette is per tool. The owner's sidebar request is parity.

### 2.2 Event list in the main window (`main-window.md` §11, 0x5affe8)

Events in id order, filters by type and by group. Owner-draw (0x5afc24): one of 14 colours per group, bold for
type 3 (quest), italic for type 4, another font for type 1.

### 2.3 The event form, TInfoEvents (`records.md` §8; FormToRecord 0x534d20)

One modal form per event:

- Type: four radios (type 1 default). Group: a colour combo. Title.
- Time: start date mask `HH h DD/MM/YYYY`, repeat in days (0..31), duration in hours (0..99), a "repeat" box
  (once = unticked).
- Conditions: signed thresholds with an on/off switch each (the gold spin goes to 99999, but above 32767 it
  raises a range error); level 0..99, squads 0..12; building lists show only types 2, 3, 4, 7, 10, 12 (no
  towns).
- Results: XP, gold, mana spins −32000..32000 step 10; relative delay 0..5000 h step 6; patrol delta
  −120..120; a "subordinate" box and a "relative time" box.
- Pictures: none, the `[GlobalImages]` of `_Global.ini`, or any unit.
- A button opens TInfoPeople (named characters) and then refills the 8 open combos.
- New (0x538fe4): title "Events N", start = map start, repeat 1440, duration 1440. Copy (0x539214): appends
  " #1" or bumps the character after `#`; cap 5000 events. Delete (0x5396ac): renumbers every reference (9
  record offsets and the header's victory and defeat) with no confirmation. Move (0x539ca0): Ctrl+click or a
  button. Leaving a changed event asks to save.
- Hidden control: a "Generate battle army" box.

### 2.4 Around the events

- TInfoQuest (`records.md` §7, scenario settings): victory and defeat event combos, per-class start presets
  (XP, gold, mana, castle, 6 units, 3 artifacts, 5 spells, army cap 11), 4×4 alliance gauges −3..3 with four
  presets, campaign kind, next map, carry boxes, scenario picture. Changing the map start shifts every
  event's start by the same amount.
- TwPoints (`records.md` §9): event points (kind 9): lantern radius, 4 priorities, active time, an active
  box, a list of at most 5 events; at most 256 points.
- TwOption (`records.md` §10): text size 8/10/12, bold, `NewEventsRepeat`.
- Dialogs: DTMapEdit has no dialog editor. A "dialog" is two text fields of the event (question, message).

## 3. The original's event and dialog limits

From `docs/reference/original-mechanics/events.md` (section numbers are that file's).

- **One event = one fixed record.** Eligibility (§3): subordinate/done, firing guard, start, a window with a
  repeat in whole days and a duration, once, hero class 0-3. Then 15 conditions, one optional Yes/No question
  plus one message, fixed result slots, one chained event, one relative event with a delay, one flag script
  in the title.
- **Conditions (§4)** are AND-only, in a fixed order: defeated by the player (2 armies), happened with Yes (2
  events), happened with No (2), not happened (2), army active, army inactive, beaten by anyone (2 armies),
  meet army, hero at 1 HP, army in its home, numeric (level, gold, mana, squads, strength), building owners
  (3 slots), named squads (3), artifacts (3), a flag test. No OR, no arithmetic, no comparison of two values.
- **Flags (§5)**: one string with substring tests (a test `AB` matches `AB1`), `+X`, `-X`, `/` negates;
  counters `X^` hold one digit. All flags carry across campaign maps. The script sits in the title after `%`;
  `#` starts an editor note that is never shown (378 shipped titles use it).
- **Dialog (§6)**: exactly two forms: a message with OK, or a Yes/No question followed by the message. No
  third answer, no tree. Yes makes the event once (unless byte 149); No counts as happened and uses up a
  once-event; Yes with an empty message skips artifacts, units and spells. Styles `#VICTORY` and `#DEFEAT`.
  The only placeholder is `#HERONAME`. The picture is the event's own, defeat, victory, the leader of the
  last contact, or a unit portrait. The window is 634 px wide.
- **Results (§7)**: at dialog time 4 artifacts gained, 4 lost, 4 units added (optionally taken from an army),
  4 removed, 4 spells learned. At finish, in a fixed order: flag action, XP, gold, mana, activate 2 armies,
  deactivate 1, patrol delta, show army, 8 lanterns, quest add, quest complete, cast spell, move army to the
  hero, battle, new hero class, delay, chain, relative start, victory or defeat.
- **Chains (§8)**: the chained event opens with no checks; a chain behind a delay is dropped; the exe has no
  depth limit (Razdor cuts at 32, a deliberate guard). §14: four built-in slots after the map's events.
  Editor cap: 5000 events.
- **Community opcodes (§15)**: byte 148 = 1 with byte 17 ≠ 0 turns the XP, gold and mana fields into
  arguments; ops 1-5 read and write bytes of other event records, 6-22 are effects.

What each system can say that the other cannot:

| Typed triggers only (extension) | Raw events only (parity) |
|---|---|
| numbered variables with comparisons | time windows and a repeat every N days |
| up to 5 choices per dialog, each with its own `if` and `then` | hero class filter |
| dialogs that open dialogs | lanterns, show army, patrol delta |
| areas, army goals and speeds, `spawn_army`, figures | a relative delayed event |
| travel between maps, Lua field battles, per-trigger chance | activate / deactivate (near: spawn / remove) |
| | "happened with Yes / No" (near: `dialog_choice` + vars) |
| | the Community opcodes |

The right column comes from comparing the two lists, not from the code: verify it before it drives a format
change. The typed vocabulary: 14 events (`when`), 10 conditions, about 31 actions; a trigger is `id`, optional
`map`, `when`, `if` (all must hold), `then` (in order), `once` (default true), `chance`.

Two event systems live in one package today: raw events for imported maps (the compiler takes
`events.dtm.toml` verbatim) and typed triggers for new content. `docs/specs/rzpack-modding-2026-11-30.md` D4
says events stay raw first and "converting all events is a second slice". The Studio edits neither with a
form.

## 4. Similar tech: patterns worth taking

Only fetched pages are cited. "2026-11-04" marks the earlier research's sources.

| Pattern | Where | Source |
|---|---|---|
| The palette follows the tool or layer | Godot: selecting a TileMapLayer opens one panel with the tile palette, Patterns and Terrains tabs and a tool row; settings appear per tool | https://docs.godotengine.org/en/stable/tutorials/2d/using_tilemaps.html |
| | LDtk: the side panel's palette changes with the active layer (2026-11-04) | https://ldtk.io/docs/general/editor-components/ |
| | Tiled: the Tool Options bar changes per tool; Insert Tile needs a tile picked in the Tilesets view | https://docs.mapeditor.org/en/stable/manual/editing-tile-layers/ |
| Object placement with a preview under the cursor, right-click or Escape cancels | Tiled objects | https://docs.mapeditor.org/en/stable/manual/objects/ |
| | VCMI map editor (a community reimplementation, not the original Heroes 3 editor; 2026-11-04) | https://vcmi.eu/modders/Map_Editor |
| Properties of the picked object in one context panel | Tiled Properties view (2026-11-04) | https://doc.mapeditor.org/en/stable/manual/custom-properties/ |
| | Godot Inspector: search, sections, revert icon (2026-11-04) | https://docs.godotengine.org/en/stable/tutorials/editor/inspector_dock.html |
| A small fixed trigger shape: conditions + effects, all must pass, top to bottom | AoE2 DE: Looping off = once; "Enabled" is the start state, enable/disable effects chain triggers; the list is above, the chosen trigger's conditions and effects below | https://ugc.aoe2.rocks/scenarios/triggers/ |
| | StarCraft: owners + conditions + actions; once per owner unless Preserve Trigger; switches are global | https://wiki.staredit.net/wiki/Trigger |
| A timed event as a dated list row with "first day" and "repeat every N days" | Heroes 3 / HotA map editor | https://heroes.thelazy.net/index.php/Map_Editor |
| An event object on a cell with player and human/AI toggles and "cancel after first visit" | Heroes 3 / HotA objects | https://heroes.thelazy.net/index.php/Map_Editor_-_Objects |
| All map text exports and imports as one file | Heroes 3 / HotA | https://heroes.thelazy.net/index.php/Map_Editor |
| Event pages with conditions, a trigger kind, a command list; a Test command in the event's menu | RPG Maker MZ | https://rpgmakerofficial.com/product/MZ_help-en/01_09_03.html |
| A trigger editor as its own editor beside the terrain editor | Warcraft 3 World Editor (secondary source: a wiki; 2026-11-04) | https://warcraft.wiki.gg/wiki/Warcraft_III_World_Editor |
| Dialog as short nodes with conditional choices, once and sticky choices, variables | Ink | https://github.com/inkle/ink/blob/master/Documentation/WritingWithInk.md |
| | Yarn Spinner: nodes, options with `<<if>>`, `<<jump>>`; the game decides how to show unavailable options | https://docs.yarnspinner.dev/write-yarn-scripts/scripting-fundamentals/flow-control |
| Script-only logic is a warning, not a model | Heroes 5: `MapScript.lua` in the map, wrong line numbers in errors, authors edit outside the editor | https://www.celestialheavens.com/forum/topic?p=281881 |

Notes on the sources:

- The Tiled manual appears under two hosts in the two research passes (`docs.mapeditor.org` and
  `doc.mapeditor.org`). Both were reported as fetched; check the links before they go into public text.
- Not sourced, do not cite: Disciples 2, Unity, Twine, Heroes 5's form side, Heroes 3 town events, RPG Maker
  Show Text / Show Choices, whether Tiled's docks swap automatically, Warcraft 3 trigger editor details
  (Hive Workshop returned 403).

What transfers (judgment):

1. Typed rows picked from lists, never free text: `vocab.rs` already holds every name and argument type.
2. Say "once or repeat" in plain words with a safe default (`once = true` is the format's default).
3. A list on the left and the chosen trigger's `when` / `if` / `then` on the right; search by name.
4. Dialog as a list of short nodes with choices before any node graph.
5. Cells and areas are picked on the map, not typed.
6. One context panel instead of many docks.
7. "Test this trigger" beside the form; the output is the `razdor-pack sim --trace` record.
8. One file of all text for translators (the package's `texts/<lang>.toml` already is that).

## 5. Feature list

must / should / could, and parity (P) or extension (E).

### 5.1 Map workspace: the tool panel

| # | Feature | Priority | Kind |
|---|---|---|---|
| 1 | The Palette body follows the active tool (terrain swatches for Terrain, Fill, Eyedrop, Wand; hills; forests; buildings; objects; armies; stamps) | must | P |
| 2 | Building list with pictures | must | P |
| 3 | Army (unit) list with pictures, grouped as DTMapEdit's army menu | must | P (the list is a menu there; pictures are E) |
| 4 | Object and item list with pictures | must | P |
| 5 | The three name drop-downs leave the options bar; it keeps brush controls only | should | E |
| 6 | Size buttons that pick the hill or forest group (DTMapEdit's 1..6) | should | P |
| 7 | A search field over the list | should | E |
| 8 | Inspector tab: properties of the picked army, building, point or object | should | P (DTMapEdit uses modal forms) |
| 9 | Event points: lantern radius, priorities, active time, up to 5 events, placed with the Point tool | could | P |
| 10 | Palette selection sets the tool AND a tool change sets the panel (both directions) | must | P |

### 5.2 Story workspace

| # | Feature | Priority | Kind |
|---|---|---|---|
| 11 | Trigger runtime on this branch (port of `rules/triggers.rs`), so an edited trigger can be played | must | E |
| 12 | Trigger list: search, filter by map and by `when`, problems shown per row | must | E (the list with filters is P) |
| 13 | Trigger form: `when`, `if` rows, `then` rows, `once`, `chance`, built from `vocab.rs` | must | E |
| 14 | Dialog form: title, text, speaker, 0 to 5 choices with `if` and `then` | must | E |
| 15 | Variables table (`[vars]`): name, type, start value, where used | must | E |
| 16 | Text edited in place, written to `texts/<lang>.toml` | must | E |
| 17 | Every edit is an undoable command and a `razdor-pack` subcommand (the plan's design rule) | must | E |
| 18 | Pick a cell, area, army or building on the map from a form field | should | E |
| 19 | Raw events of an imported map shown read-only: list with DTMapEdit's group colours and type styles, fields in the form's order | should | P |
| 20 | "Test this trigger": run `sim --trace`, show fired triggers and var changes in Output | should | E |
| 21 | New, copy, delete, move with reference fixing; delete asks first when something refers to the entry | should | P (the confirmation is E) |
| 22 | Raw event form that edits (DTMapEdit's TInfoEvents, all fields) | could | P |
| 23 | Scenario settings (victory, defeat, start presets, alliances, next map) | could | P |
| 24 | Dialog graph view (`story_graph.rs` existed) | could | E |
| 25 | Time window, repeat every N days and hero class as trigger fields | could | E to the format, P in meaning |
| 26 | Convert raw events into typed triggers | could (the importer's slice 2) | E |
| 27 | Lua script editing with checks | could | E |

## 6. Wayfinder draft

### Destination (recommended, A)

The Studio's left panel follows the tool and shows pictures for everything that can be placed, and a Story
workspace edits a package's typed triggers, dialogs and variables with forms built from the vocabulary; what
is edited there runs in the game on this branch, and an imported map's raw events can be read beside it.

### Alternatives

- **B, panel only.** The tool panel and the Inspector ship; the story editor is a later map. Smallest, fixes
  the reported bug, leaves packages without a story tool.
- **C, DTMapEdit parity first.** A full raw-event form (TInfoEvents, TInfoQuest, TwPoints) before any typed
  trigger form. Imported maps become editable at once, but it rebuilds DTMapEdit on a format that D1 and D4
  of the modding spec treat as an import source, and nothing new (variables, choices) is reachable.

### Notes

- The panel fix is parity (DTMapEdit's grid follows the page) and is independent of the story work: its own
  first slice.
- Every screen here is a UI change: mockups through the `ui-design` skill, off-screen screenshots, the
  owner's yes before a push.
- Editor rules from `docs/specs/rzpack-modding-plan-2026-11-30.md`: files with stable ids are the document;
  commands are serde enums whose `apply` returns the inverse; every Studio action is also a `razdor-pack`
  subcommand with `--json`; the editor core has no macroquad.
- Without packages Razdor stays 100% DT (D10). Nothing here touches the `.DTm` path of the game.
- The Studio is a `studio` feature build (`Cargo.toml`).

### Decisions so far (settled, not reopened)

- The tool makes `.rzpack`, not `.DTm` (D1); the Studio is Rust inside Razdor (D3); events stay raw first (D4).
- From the 2026-11-04 Studio map (ticket #36, as the earlier research quotes it): Alt subtracts from a
  selection, per-layer eye and lock, a Godot-style inspector with changed markers and resets, drag-to-reorder
  lists, file keys in tooltips, Photoshop-like layout.
- The trigger and dialog vocabulary and its checks (`src/pack/vocab.rs`, `razdor-pack check`).

### Not yet specified (fog)

- How much of the `origin/v2-packages` story editor survives a port to the current Studio's commands, undo
  and docks. Needs a code read (a research ticket) before the task tickets are cut.
- Whether the runtime port drags in Lua (`start_battle rules = "lua:…"`) or can land without `src/lua/`.
- The thumbnail path and its memory cost (section 1.4).
- Where the Inspector lives when the panel already follows the tool (left under the list, or right).
- How raw events and typed triggers appear together for one imported map (two lists, or one with a badge).
- Whether the right column of the table in section 3 is correct, and which of its rows the format should gain.
- Phones: D11 says the Studio is PC only, yet `studio-on-phones-2026-11-30` is merged into this branch.

### Out of scope (proposed)

- Converting raw events into typed triggers (the importer's slice 2).
- Lua editing, UI Lua hooks (D7), glTF, format 2, converting Community Update and Evolution.
- A dialog node graph in the first round.
- Any change to the old `.DTm` editor (`src/editor/`, abandoned) or to the `dt-editor` branch.

## 7. Grilling questions

Ask one at a time, in this order. Each has a recommended answer.

1. **Destination: A (panel + story editor), B (panel only) or C (DTMapEdit parity form first)?**
   Recommended: A, with the panel as the first slice. Reason: the panel is small and is the reported bug;
   the story editor is what packages lack; C rebuilds a tool that already exists for `.DTm`.
2. **Which event system does the story editor edit: typed triggers, raw events, or both?**
   Recommended: typed triggers are edited, raw events are read-only. Reason: D1 and D4 make packages the
   product; one editable system keeps the forms and checks single.
3. **Is porting the trigger runtime (`src/rules/triggers.rs`, 2475 lines on `origin/v2-packages`) part of
   this round?** Recommended: yes, before the forms. Reason: without it nothing edited can be played or
   tested, and "Test this trigger" has nothing to run.
4. **Does the runtime port include Lua field battles (`src/lua/`, about 1250 lines)?**
   Recommended: no, unless the runtime does not build without it; `start_battle rules = "lua:…"` reports
   "not supported yet". Reason: Lua is a separate risk and no form needs it.
5. **Port the old story editor from `origin/v2-packages` or write a new one?**
   Recommended: port the model (`studio/story.rs`, `vars.rs`) and use `story_forms.rs` as the base of the
   forms, fitted to the current commands and undo; write the list and the workspace new. Reason: the
   vocabulary files are unchanged between the branches, and the row editor is generic over it.
6. **Tool panel: does the Palette body follow the tool, or do dock tabs switch on a tool change?**
   Recommended: the body follows the tool. Reason: DTMapEdit does exactly this, and tab switching fights a
   layout the user arranged.
7. **Pictures for units, buildings and objects in the panel: in the first slice?**
   Recommended: yes. Reason: a text list is what the drop-downs already are; pictures are the point.
8. **Do the Army, Building and Object drop-downs leave the options bar once the panel has the lists?**
   Recommended: yes. Reason: one place to pick; the bar keeps brush controls.
9. **Where do a picked object's properties go: an Inspector tab on the right, or under the list on the
   left?** Recommended: an Inspector tab on the right beside Layers. Reason: the settled Godot-style
   inspector decision, and the left panel stays a picker.
10. **Story editor: its own workspace, or tabs inside the Map workspace?**
    Recommended: its own «Сюжет» workspace with the map as a side tab. Reason: the forms need the width, and
    a form field must still be able to pick a cell on the map.
11. **Dialogs: a list with choices first, or a node graph first?**
    Recommended: the list; the graph is a later slice. Reason: at most 5 choices per dialog reads well as a
    form, and the graph is the largest UI piece.
12. **Should the trigger format gain what raw events have and triggers lack (time window, repeat every N
    days, hero class)?** Recommended: not in this round; first verify the gap table against the code.
    Reason: it is a format change, and the table is unverified.
13. **Event points (lantern, priorities, event list) and trigger areas: edited on the map with the Point
    tool in this round?** Recommended: areas and cells yes (forms need them), DT event points no. Reason:
    event points belong to raw events, which stay read-only.
14. **Phones: is the Studio's new UI designed for PC only (D11), or for phones too?**
    Recommended: PC only for the story editor; the panel keeps working where the Studio already runs.
    Reason: forms with many fields on a phone double the design work.
15. **Confirm out of scope: converting raw events to triggers, Lua editing, the dialog graph, scenario
    settings.** Recommended: yes to all four. Reason: each is a round of its own and none blocks A.
