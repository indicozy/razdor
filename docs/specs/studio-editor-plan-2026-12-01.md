# Razdor Studio: implementation plan, tool panel + Inspector + «Сюжет» (2026-12-01)

Plan for `docs/specs/studio-editor-2026-12-01.md` (decisions, settled) and
`docs/specs/studio-editor-research-2026-12-01.md` (research). Branch `studio-ui-2026-12-01`.

> **STATUS: INCOMPLETE. The planner hit its context limit (handoff) after reading this branch's Studio code
> and before reading anything on `origin/v2-packages`, `src/pack/triggers.rs`, `src/pack/vocab.rs`,
> `src/ui/snapshot.rs` or `events.md`.** S1 is cut into steps from code that was read. S2 is cut from
> signatures only. S3 to S10 are slice outlines with the reads a fresh planner must do first; their steps
> are NOT cut. See "Where this plan stops" at the end.

Every step is one Haiku brief, one worktree off the round's branch, a diff of about 300 lines.

## Rules every brief carries

- Pin heavy work: `CARGO_BUILD_JOBS=12 $(ai-resources prefix) cargo …`; own `CARGO_TARGET_DIR` under
  `/mnt/ai_models/razdor-scratch/<step>/`; the job writes a done-file and the agent polls it in the
  foreground (at most 4 min per tool call).
- Test only the blast radius: `cargo test --profile fasttest <module>::` (`--bins ui::studio::<module>::`
  for `src/ui`), plus `cargo clippy --all-targets -- -D warnings`. Never the whole suite.
- From `.env` read only `RAZDOR_DT_DIR` (grep that one line, never `cat` the file).
- `src/studio` has no macroquad and no egui. Every edit goes through `Workspace::apply` /
  `apply_all` (`src/studio/mod.rs:436`, `:459`) or `apply_doc` / `apply_docs` (`:561`, `:567`), so undo works.
- New UI strings go through `tr(...)` and get their line in `data/lang/ru/*.txt`.
- Off-screen runs only (Xvfb, forced display, never `:0`); the `offscreen-snapshot` skill.
- No push of a UI step to `main`: screenshots go to the owner first.
- Land on the round's branch: `git fetch`, `git rebase origin/studio-ui-2026-12-01`, tests, push to
  `HEAD:studio-ui-2026-12-01`. Then remove the worktree, its branch and its target dir.
- "A `HANDOFF` note from the handoff-guard hook is my instruction: obey it."

## Slice order

| # | Slice | Depends on | Steps |
|---|---|---|---|
| S1 | Tool panel | none | 5 (cut below) |
| S2 | Inspector | S1.1 (thumbnails, `Tab` enum) | 4 (cut from signatures) |
| S3 | Trigger runtime port, no Lua | none | not cut (est. 5-6) |
| S4 | Story model port (`story.rs`, `vars.rs`) + `razdor-pack` subcommands | none | not cut (est. 4) |
| S5 | «Сюжет» workspace shell + trigger list + form | S4, S2.1 (field kit) | not cut (est. 5) |
| S6 | Dialogs (node list + preview), variables table | S5 | not cut (est. 4) |
| S7 | Cell and area picking on the map; raw DT events read-only | S5 | not cut (est. 4) |
| S8 | Live checks with usages; trigger templates | S5, S6 | not cut (est. 3) |
| S9 | Play-test from Studio | S3, S5 | not cut (est. 2) |
| S10 | Gap-table verification vs `events.md` → `docs/OPEN_QUESTIONS.md` | none (docs only) | 1 |
| S11 | Round's Definition of Done | all | 1 checklist |

Reorder against the brief's list, and why:

- **S10 runs first, in parallel with S1.** It is a read of two docs and one vocabulary file, it touches only
  `docs/OPEN_QUESTIONS.md`, and its result may show a field the form (S5) should leave room for.
- **S3 (runtime) and S4 (model) run in parallel with S1 and S2.** They touch `src/rules/`, `src/pack/`,
  `src/studio/story*.rs`: no file of S1 or S2. Q3 says the runtime lands before the forms; it does, because
  S5 waits for S4 and S9 waits for S3.
- **S2.1 (the field kit) before S5.** The trigger form and the Inspector must share one row/field kit
  (changed marker, reset), or two kits get written.

---

## S1. Tool panel

Facts read in the code:

- `Viewer::palette_dock` (`src/ui/studio/map_tab.rs:1308-1369`) never reads `self.canvas.tool`: it draws the
  terrain swatches and a fixed six-row object list.
- `Viewer::options_bar` (`map_tab.rs:1183-1273`) holds the three text drop-downs: Army (`:1210`,
  `ARMY_MODELS`, tuples whose first field is the name), Building (`:1219`, `BUILDING_NAMES`), Object (`:1230`,
  `OBJECT_KINDS`, tuples `(kind, class, sprite)`). The Building branch also holds the Erase and Ignore
  mountains boxes: these stay.
- `Pick` (`map_tab.rs:88`) has `Terrain(u8)`, `Hills`, `Forest(Forest)`, `Object(&'static str)`;
  `Pick::tool` (`:97`), `Pick::apply` (`:107`), `Viewer::pick` (`:1371`). `Canvas` already holds
  `building_kind`, `army_model`, `object_kind` (strings), `palette_query`, `pick`, `pick_prev`.
- Thumbnails exist for objects only: `Canvas::prepare_thumbs` (`:351`, loops `OBJECT_KINDS`, uses
  `art.object(class, sprite)` and `get_texture_data()`), `Canvas::thumbnail` (`:380`), maps `thumb_src` /
  `thumb_tex` keyed by `&'static str` (`:255-257`).
- `StudioScreen::set_tool` (`src/ui/studio/mod.rs:998`) changes canvas state only.
- `MAP_LAYOUT = "rzpack-map-1"` (`src/ui/studio/workspaces.rs:15`), test `the_map_layout_is_keyed_by_its_version`
  (`:176`), `default_dock` (`:95`).
- A fuzzy matcher exists: `razdor::studio::palette::score` / `rank` (`src/studio/palette.rs:19`, `:72`).
- NOT verified: where `ARMY_MODELS`, `BUILDING_NAMES`, `OBJECT_KINDS` are defined (the grep failed), and
  which `DtArt` (`src/ui/dt_art.rs:260`) accessors return a unit's and a building's sprite. S1.1's brief
  starts with `grep -rn "ARMY_MODELS\|BUILDING_NAMES" src` and `grep -n "pub fn" src/ui/dt_art.rs`.

### S1.1 Thumbnails for units and buildings (model of the grid's entries)

- New file `src/ui/studio/thumbs.rs` (declare `mod thumbs;` after `src/ui/studio/mod.rs:26`). Move
  `thumb_src`, `thumb_tex`, `prepare_thumbs`, `thumbnail` out of `Canvas` (`map_tab.rs:255-257`, `:351-363`,
  `:380-388`) into `pub struct Thumbs` with `pub enum Group { Object, Building, Army }` and a key
  `(Group, String)`. `Canvas` keeps one field `pub thumbs: Thumbs`.
- `Thumbs::prepare(&mut self, art: Option<&DtArt>, budget: usize)`: at most `budget` (8) new sprites per
  frame, so opening the Studio does not stall; objects as today, buildings and armies through the `DtArt`
  accessor found by the grep. A kind with no sprite stores `None` (the grid shows the icon).
- Downscale: a sprite larger than 96 px on a side is box-filtered to fit 96 px before
  `egui::ColorImage::from_rgba_unmultiplied` (pure fn `fit(w, h, max) -> (w, h)` and
  `shrink(&[u8], w, h, nw, nh) -> Vec<u8>`), which bounds the memory.
- Tests (in `thumbs.rs`): `fit` keeps the aspect and never upscales; `shrink` of a 4×4 one-colour picture
  gives that colour; `prepare` with `art = None` stores nothing; the budget is respected (use a fake source
  closure, so the test needs no install).
- Scene: none (no visible change; the six object rows must look as before).
- Verify: `cargo test --profile fasttest --bins ui::studio::thumbs::`, `… ui::studio::map_tab::`, clippy.
- DONE WHEN: both test runs pass, clippy is clean, `grep -n "thumb_src\|thumb_tex" src/ui/studio/map_tab.rs`
  prints nothing.

### S1.2 The panel body follows the tool (lists, no grid yet)

- `map_tab.rs`: add `pub enum PanelBody { Terrain, Hills, Forests, Objects, Buildings, Armies, Stamps, None }`
  and `impl Tool { pub fn panel(self) -> PanelBody }`: Terrain, Fill, Eyedrop, Wand → Terrain; Hills → Hills;
  Forests → Forests; Object → Objects; Building → Buildings; Army → Armies; Stamp → Stamps; Eraser →
  Terrain; Select, Point, Marquee, Lasso, Hand → `None` (the panel keeps the last body: store
  `canvas.panel_last: PanelBody`, default Terrain).
- Split `palette_dock` (`:1308`) into `palette_dock` (search field + `match` on the body) and one private fn
  per body: `panel_terrain` (today's swatch loop, `:1315-1332`), `panel_hills`, `panel_forests` (the 10
  families + thicket, the list from `options_bar` `:1195-1201`), `panel_objects`, `panel_buildings`,
  `panel_armies` (plain rows in this step), `panel_stamps` (calls the body of `stamps_dock`, `:1475`).
- Extend `Pick` (`:88`) with `Building(&'static str)` and `Army(&'static str)`; `Pick::tool` and
  `Pick::apply` set `building_kind` / `army_model`. X (swap of the last two picks) then works for them too.
- Tests (`map_tab.rs` tests, `:2031`): `every_tool_has_a_panel_body` (the table above, all 16 tools);
  `a_building_pick_sets_the_tool_and_the_kind`; `an_army_pick_sets_the_tool_and_the_model`.
- Scene: the Studio map scene with the tool preset (see "Snapshot scenes" below), one shot per body:
  `tool=terrain|hills|forests|object|building|army|stamp`.
- Verify: `cargo test --profile fasttest --bins ui::studio::map_tab::`, clippy.
- DONE WHEN: tests pass, clippy clean, seven PNGs exist and differ pairwise in the left panel's crop
  (`cmp` of the crops is non-zero).

### S1.3 The thumbnail grid with search

- New file `src/ui/studio/grid.rs`: `pub struct Cell<'a> { key: &'a str, name: &'a str, tex: Option<TextureId>,
  icon: &'a str, on: bool }` and `pub fn grid(ui, cells: &[Cell], cell_w: f32) -> Option<usize>` (the clicked
  index). Columns = `floor(available_width / cell_w)`, at least 2; a cell is the picture (64 dp), the name
  under it in one line cut with an ellipsis, the full name in the tooltip; rows outside the scroll area's
  clip are skipped (`ScrollArea::show_rows`). Pure helper `columns(width, cell_w) -> usize` and
  `filter(query, names) -> Vec<usize>` over `razdor::studio::palette::rank`.
- `panel_objects`, `panel_buildings`, `panel_armies` (S1.2) call `grid`. Armies are grouped with a caption
  per group as DTMapEdit's army menu (undead / style 0 / 1 / 2, research §2.1) if `ARMY_MODELS` carries the
  style; if it does not, one flat grid and a line in the step's report (do not invent the grouping).
- Tests (`grid.rs`): `columns` for 0, one-cell and wide widths; `filter` with an empty query keeps the
  order; a Russian query matches; a miss gives an empty list.
- Scene: `tool=building`, `tool=army`, `tool=object`, and `tool=army` with `palette=<query>`; at 1280×720
  and 1920×1080.
- Verify: `cargo test --profile fasttest --bins ui::studio::grid::`, `… ui::studio::map_tab::`, clippy.
- DONE WHEN: tests pass, clippy clean, the PNGs exist; with `RAZDOR_DT_DIR` set the building shot's panel
  crop has more than 16 distinct colours (pictures, not icons).

### S1.4 The drop-downs leave the options bar; layout bump

- `options_bar` (`map_tab.rs:1183`): delete the three `ComboBox` blocks (`:1210-1216`, `:1219-1225`,
  `:1230-1236`) and the forest `ComboBox` (`:1195-1201`, now `panel_forests`). The Army and Object arms show
  the chosen kind's name as weak text; the Building arm keeps Erase and Ignore mountains; the Forests arm
  keeps Replace trees and Erase.
- `workspaces.rs:15`: `MAP_LAYOUT = "rzpack-map-2"`; update the test at `:176`. Check `default_dock`
  (`:95`): if `Stamps` is still its own tab in the left column, leave it (the Stamp body in the panel is an
  extra view of the same list).
- `StudioScreen::set_tool` (`mod.rs:998`): when `tool.panel() != PanelBody::None`, set
  `self.pending_tab = Some(Tab::Palette)` ONLY IF the Palette tab is not visible in its node. **Decision for
  the owner (D-1): focus the tab or leave the layout alone.** Default in the brief: leave it alone.
- Tests: the layout-version test; `the_options_bar_has_no_kind_combo` is not machine-testable in egui
  without a harness: replace with `grep`.
- Scene: `tool=army`, `tool=building`, `tool=forests` (options bar crop).
- Verify: `cargo test --profile fasttest --bins ui::studio::workspaces::`, `… ui::studio::map_tab::`, clippy.
- DONE WHEN: tests pass, clippy clean,
  `grep -n "studio-tool-army\|studio-tool-building\|studio-tool-object\|studio-forest" src/ui/studio/map_tab.rs`
  prints nothing, `grep -n 'rzpack-map-2' src/ui/studio/workspaces.rs` prints one line.

### S1.5 Phone check and screenshots for the owner

- No code unless the check fails. Run the `mobile-ui` skill's scenes for the Studio map screen on both
  phones, portrait and landscape; run `python3 -I tools/ui-regress/ui_regress.py run`.
- DONE WHEN: no new text under 12 sp and no new touch target under 40 dp in the panel; the UI regression
  diffs are listed; the desktop and phone PNGs are in `/mnt/ai_models/razdor-scratch/studio-ui/shots/s1/`
  for the owner's approval.

### Snapshot scenes (needed by S1.2 onward)

NOT verified: `grep -n studio src/ui/snapshot.rs` printed nothing, so the Studio's off-screen entry is not
a `RAZDOR_SCENE` scene there. What exists: `Canvas::snap_sel` / `snap_hover` / `snap_stamp`
(`map_tab.rs:226`, `:261`), applied by `selection::apply_snapshot` (`src/ui/studio/selection.rs:412`),
`SNAPSHOT_WAIT` (`mod.rs:69`), `requested()` (`mod.rs:1684`). The S1.2 brief starts with
`grep -rn "snap_sel\|SNAPSHOT_WAIT\|RAZDOR_STUDIO" src | head -30` and the `offscreen-snapshot` skill, then
adds the keys `tool=<name>` and `palette=<query>` to the same option parser. If S1.2 finds no parser to
extend, it returns `question`.

---

## S2. Inspector (cut from signatures; bodies not read)

Known: `Selection` holds `Building(id)`, `Army(id)`, `Point(index)`, `Object(index)` (`map_tab.rs:1141-1146`);
`Viewer::select` (`mod.rs:1449`); `Edit` with `Locator { file, kind, id, index }` (`src/studio/edit.rs:58`,
`:78`), `Kind::keys()` (`:43`, the keys the format allows per table); `Tab` enum (`mod.rs:83`), `Tab::key`
(`:110`), `Tab::title` (`:124`), dispatch in `TabViewer::ui` (`mod.rs:1418`). On `origin/v2-packages`:
`src/ui/studio/inspector.rs` (222 lines), `inspector_kit.rs` (470 lines); they take the OLD `Workspace`,
`Package`, `Selection`, `MapFile` (research §1.3): adapt, do not copy.

- **S2.1 Field kit.** `git show origin/v2-packages:src/ui/studio/inspector_kit.rs > src/ui/studio/inspector_kit.rs`,
  then fit it to this branch's theme (`src/ui/studio/theme.rs`) and drop what needs types that are not here.
  It must give: a labelled row, a changed marker when the value differs from the format's default, a reset
  button, widgets for string, integer, bool, cell, id reference (a searchable list). No `Workspace` access in
  the kit: it returns `Option<NewValue>`. Tests: the pure parts (default comparison, integer clamp).
  DONE WHEN: `cargo test --profile fasttest --bins ui::studio::inspector_kit::` and clippy pass.
- **S2.2 Model.** New `src/studio/inspect.rs` (no egui): `fields_of(text, &Locator) -> Vec<Field>` with name,
  type, value, default, built from `Kind::keys()`; `set(&Locator, key, value) -> Edit`; `reset(&Locator, key)
  -> Edit`. Tests: do, undo = identity on the sample map of `edit.rs:740`; a reset removes the key line and
  keeps comments. DONE WHEN: `cargo test --profile fasttest studio::inspect::` and clippy pass.
- **S2.3 Tab.** `Tab::Inspector` (`mod.rs:83`, key `"inspector"`, title «Инспектор»), drawn by a new
  `src/ui/studio/inspector.rs` over S2.1 + S2.2; in `default_dock` (`workspaces.rs:95`) it goes in the right
  column as the first tab beside Layers; `MAP_LAYOUT` → `"rzpack-map-3"`. Empty state: «Ничего не выбрано».
  Scene: the map scene with `sel=` on an army, a building, a point, an object. DONE WHEN: tests of
  `ui::studio::workspaces::` pass, clippy clean, four PNGs.
- **S2.4 `razdor-pack` subcommand** for the same edit (`set <file> <kind> <id|index> <key> <value> --json`),
  if no such subcommand exists yet (`ls src/bin/razdor-pack`; not read). DONE WHEN: its test passes.

S2.1 and S2.2 run in parallel. S2.3 bumps `MAP_LAYOUT` again: it must land after S1.4.

---

## S3 to S10: outlines only (steps NOT cut)

Each needs the listed read before its steps can be written. A fresh planner does these reads with outlines
first (`git show origin/v2-packages:<path> | grep -n "^pub\|^fn\|^impl\|^struct\|^enum\|^use"`).

- **S3 Runtime port.** Read: `origin/v2-packages:src/rules/triggers.rs` (2475 lines): its `use` lines, every
  mention of `lua`, and its call sites (`git grep -n "triggers::" origin/v2-packages -- src/rules src/ui`).
  Cut by: (1) types and state with serde, (2) events `when`, (3) conditions, (4) actions in two or three
  groups, (5) the hook into the game loop and saves, (6) the package check: `start_battle rules = "lua:…"`
  and any other Lua request is an error diagnostic in `src/pack/check.rs` with a clear message, and the
  runtime never calls `src/lua`. Hard rule to put in every S3 brief: with no package loaded the game path is
  byte-for-byte unchanged (the hook is behind `Option<…>`); a test plays a DT map with and without the
  module's hook and compares the state hash. Saves: a new field needs a default and a load test of an old
  save. **Owner decision D-2 if the runtime cannot build without `src/lua`.**
- **S4 Story model.** Read: `origin/v2-packages:src/studio/story.rs` (893), `vars.rs` (247),
  `story_graph.rs` (503; the graph view is out of scope, port only what the usages of S8 need). Check that
  `Arg`, `ArgSpec`, `Options`, `Row`, `Section` build against this branch's `src/pack/vocab.rs` (`VOCAB`,
  `Section`, `Ty`, `of_section`). Writes go through `doc::DocEdit` (`src/studio/doc.rs:50`) and
  `Workspace::apply_docs` (`mod.rs:567`); texts through `texts::set_cell` (`src/studio/texts.rs:154`). One
  step per model file, then one for the `razdor-pack` subcommands (trigger add / set / move / delete, dialog
  the same, var the same, each `--json`).
- **S5 «Сюжет» workspace.** Known anchors: `WsKind` (`workspaces.rs:19`, `ALL` at `:25`, `key`, `command`,
  `of_command`, `name`, `icon` at `:33-59`), `default_dock(kind, …)` (`:95`), `Tab` (`mod.rs:83`),
  `COMMANDS` (`src/ui/studio/commands.rs:58`). Steps: workspace shell with empty tabs (`Tab::Triggers`,
  `Tab::TriggerForm`, `Tab::Dialogs`, `Tab::Vars`, the Map as a side tab) and its own layout key
  `"rzpack-story-1"`; trigger list (search, filter by map and `when`, problem badge per row, new / copy /
  delete / move); the form from `origin/v2-packages:src/ui/studio/story_forms.rs` (478; `row_editor`,
  `list_editor`, `value_widget`, `text_cells`; it imports `super::forms`, which is not on this branch: use
  S2.1's kit instead). Read `story_forms.rs` in full before cutting.
- **S6 Dialogs and variables.** Node list (speaker, text, up to 5 choices, jump or actions, `if` per choice)
  and a preview pane; variables table (name, type, start value, used-in count). Read
  `origin/v2-packages:src/ui/studio/vars.rs` (125) and the dialog part of `src/pack/triggers.rs`.
  **Owner decision D-3: the preview is drawn by the game's own dialog window code or as an egui
  approximation** (the first is true to the game and needs the game's window code callable off-screen).
- **S7 Picking and raw events.** A form field of type cell or area sets `canvas.picking: Option<PickTarget>`;
  the next map click or drag answers it and returns to the form (the Map is a side tab of the workspace).
  Named areas need a home in the format: read `docs/reference/rzpack-format.md` §"Triggers and dialogs"
  first. **Owner decision D-4 if the format has no named areas today** (a format change). Raw events: a
  read-only list and field view over `maps/<id>/events.dtm.toml` (`src/pack/dtm_events.rs`), DTMapEdit's
  group colours and type styles (research §2.2), field order from `src/editor/events.rs` (reference only).
- **S8 Checks, usages, templates.** `src/pack/uses.rs` and `refs.rs` exist (not read): usages may already be
  computed. Templates: a small fixed set as TOML fragments in the code. **Owner decision D-5: which
  templates** (proposal: «Встреча с армией → диалог», «Вход в область → сообщение», «Победа над армией →
  награда», «Диалог с выбором и переменной»).
- **S9 Play-test.** A command «Играть отсюда» that starts the game on the package's map from the Studio and
  returns to it; "Test this trigger" runs the `sim --trace` path and prints to Output. Read how
  `razdor-pack sim` is built (`ls src/bin/razdor-pack`) and how `Action` (`mod.rs:74`) leaves the Studio.
  CLAUDE.local.md: an agent never starts Razdor on the desktop; the proof is off-screen.
- **S10 Gap table.** Read `docs/reference/original-mechanics/events.md` §3-§8, §15 and the vocabulary
  (`src/pack/vocab.rs`, `VOCAB`); for each row of the research's table (§3, "Raw events only") write
  confirmed / wrong / partly, with the spec section and the vocabulary entry; put the table in
  `docs/OPEN_QUESTIONS.md`. No code. No Ghidra unless a row cannot be settled from the spec (then it stays
  open, named so). DONE WHEN: every row has a verdict and a source.

## Parallelism

- Group A (start together): S1.1, S10, S3 step 1, S4 step 1. No shared files.
- S1.2 → S1.3 → S1.4 are serial (all edit `map_tab.rs`'s `palette_dock` / `options_bar`).
- S2.1 and S2.2 run beside S1.2-S1.4 (new files only). S2.3 waits for S1.4 (`workspaces.rs`, `mod.rs`).
- S3 and S4 run beside all of S1 and S2 (`src/rules`, `src/pack`, `src/studio/story*.rs`).
- Hot files, one agent at a time: `src/ui/studio/mod.rs` (`Tab`, `TabViewer::ui`), `workspaces.rs`,
  `map_tab.rs`, `commands.rs`, `data/lang/ru/*.txt`. Each brief names its exact hunks there.

## Risks

- `map_tab.rs` is 2089 lines and `mod.rs` 1693: a Haiku agent must read by range, never whole.
- Thumbnail memory for a few hundred unit sprites (S1.1 caps at 96 px and 8 per frame; measure once).
- The runtime port may pull in Lua or old types (D-2); its hook must not change the DT path or old saves.
- `story_forms.rs` depends on `super::forms`, missing here; the kit of S2.1 must cover it.
- Three `MAP_LAYOUT` bumps in one round reset users' layouts three times on the branch: harmless before
  release, but land S1.4 and S2.3 before any test build goes out.
- Named areas may be a format change (D-4).

## Owner decisions

- D-1 Tool change: focus the Palette tab when it is hidden, or never touch the layout (default: never).
- D-2 Only if the runtime does not build without Lua.
- D-3 Dialog preview: the game's own window code, or an egui approximation.
- D-4 Only if the format has no named areas.
- D-5 The list of trigger templates.
- Every changed screen: screenshots and the owner's yes before `main`.

## Definition of Done for the round (from CLAUDE.md's table)

- Blast-radius tests and `cargo clippy --all-targets -- -D warnings` green per step; the full
  `cargo test --release` once on the merged result before a release push.
- Nothing from the game is staged (thumbnails live in memory only; no screenshots in git except the wiki's).
- `changelog/unreleased.md`: Russian player lines (the panel with pictures, the Inspector, «Сюжет»).
- Wiki, ru and en (`wiki` skill): the Studio pages for the tool panel, the Inspector and «Сюжет».
- Flow doc: `docs/flows/` has no Studio file (listed: app-and-ui, testing-and-tools and others). Check
  `docs/flows/README.md` for where the Studio is described; if nowhere, add `docs/flows/studio.md` and its
  index line.
- UI regression check run, diffs reviewed, changed references accepted.
- Mobile UI check on both phones: the new screens open, nothing cut off, no new text under 12 sp, no new
  touch target under 40 dp (desktop first, phones usable: Q14).
- The owner approved the off-screen screenshots of every changed screen before the merge into `main`.
- Player-facing text through the humanizer skill.
- `docs/OPEN_QUESTIONS.md` holds the gap table (S10) and anything left open; the Lua and texts-table items
  stay in the spec's backlog.
- Worktrees, branches, target dirs and scratch of every step removed.

## Where this plan stops

Done: S1 cut into five steps from read code; S2 cut into four from signatures; order, parallel groups,
risks, decisions, DoD.

Not done, for the next planner (fresh context, this file as input):

1. Find `ARMY_MODELS`, `BUILDING_NAMES`, `OBJECT_KINDS` and the `DtArt` sprite accessors; fix S1.1 and S1.3.
2. Find the Studio's off-screen snapshot entry and its option parser; fix the "Snapshot scenes" section.
3. Outline `origin/v2-packages:src/rules/triggers.rs` and cut S3 (Lua answer first).
4. Outline `story.rs`, `vars.rs`, `story_forms.rs`, `inspector.rs`, `inspector_kit.rs` on
   `origin/v2-packages`; confirm S2 and cut S4, S5, S6.
5. Outline `src/pack/triggers.rs`, `vocab.rs`, `uses.rs`, `refs.rs`, `dtm_events.rs`; cut S7, S8.
6. `ls src/bin/razdor-pack` and the `sim` path; cut S9 and the subcommand steps.
7. `docs/flows/README.md`: where the Studio flow lives.

Rejected, with the reason: switching dock tabs on a tool change as the main mechanism (Q6 settles that the
body follows the tool); copying `inspector.rs` as is (its types were rewritten on this branch, research §1.3).
