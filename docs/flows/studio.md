# Razdor Studio

The package editor: «Редактор» in the main menu, `razdor --studio <folder>`, cargo feature `studio`.
The model is `src/studio/` (no UI, unit-tested); the screens are `src/ui/studio/`. Build thread, rebuild
stages and edit-in-place are in [testing-and-tools.md](testing-and-tools.md) (Razdor Studio bullets).

## Workspaces and docks

`WsKind` (`src/ui/studio/workspaces.rs`): `Map` (Карта) and `Story` (Сюжет). The Map workspace has the
canvas (`canvas.rs`, `map_tab.rs`) with the tool strip on the left and the docks on the right. The Story
workspace (`story_ws.rs`, layout A by the owner, 2026-12-01) has the trigger list (+ new, blank or from
a template), the trigger form, the dialog editor with a preview, the variables table, and the original
DT events of a converted map, read only.

## Tool panel and Inspector

- The tool panel (left) follows the active tool: terrain, armies, buildings, objects. Armies, buildings
  and objects show a picture grid with search (`grid.rs`); the pictures come from `thumbs.rs` (the
  `Thumbs` cache). The kind drop-downs above the map are gone.
- The Inspector tab (right, `inspector.rs`, widgets in `inspector_kit.rs`) edits the selected army,
  building, point or object. Its model is `src/studio/inspect.rs`: the fields of a map entry, set and
  reset as undoable edits.

## Story model

`src/studio/story.rs` reads and writes `triggers/*.toml` and `dialogs/*.toml` through `toml_edit` as
`DocEdit`s (`studio::doc`), so every form change is one undo step in the shared history
(`studio::history`). It holds the vocabulary of events, conditions and actions (`Section`, `ArgSpec`,
`KindSpec`, `validate`). Other files: `story_graph.rs` (the graph of triggers, dialogs and variables,
node ids, layout), `vars.rs` (variables, `variable_uses`, renames across the story), `templates.rs`
(a new trigger from a template). The readable words of the vocabulary are `vocab_labels.rs`.

## UI files of the Story workspace

`story_ws.rs` (shell, lists, selection), `story_forms.rs` (the Когда / Если / Тогда form),
`story_dialogs.rs` (dialog editor, preview), `story_vars.rs` (variables table with usages).

## Play

F5 calls `App::play_package` (`src/ui/mod.rs`): it opens the package's map as a game with its story and
keeps the folder in `studio_return`, so leaving the game returns to the studio.

## Package runtime

- `src/pack/open.rs` builds a game from a package map (`Content::with_package`, first map).
- `src/rules/triggers.rs`, `triggers/compile.rs`, `acts.rs`, `run.rs`: the story queue, variables,
  conditions, dialogs, actions. `start_battle` with DT rules starts a normal DT battle (the owner,
  2026-12-01). Actions and events cut this round are refused by name (T005).
- `src/rules/ai/goals.rs`: AI goals and pace for package armies.
- The journal shows a package's quests and texts (`src/rules/journal.rs`).
- Saves: `Pack { id, version, hash, path, map }` in `src/rules/save.rs`; the story is attached again from
  the opened package, a missing package gives `SaveError::PackageMissing`.
- Gaps against the original's events: `docs/OPEN_QUESTIONS.md`.

## Playing a package (spec `docs/specs/package-play-2026-12-15.md`)

- Start: `razdor --pack <folder> [--map <id>] [--hero knight|archmage|ranger]` (`ui::pack_requested`,
  `App::start_package`); Studio F5 goes through the same start (`play_package`, a Knight). The opened package
  stays in `App::pack`, so saves carry `Pack { … }` and load back; leaving for the main menu clears it.
- Dialogs: `Event::Package` opens the original's event window (`story::package_dialog`): 0 choices OK,
  2 choices Yes = the first, No = the second, choice texts not shown. The answer goes to
  `Game::answer_story_dialog` (`story::answer_package`), never to the scenario's question.
- A dialog's `picture = "art/<name>.png"` is read from the opened package (`story::set_package_root`, nearest
  filter), else the speaker's portrait. After a save is loaded the root is not set and the portrait shows.
- Endings: `story_end()` opens the original's victory window (`Dialog::package_victory`, Stnd-2) or the defeat
  window; OK leaves for the main menu (or the studio).
- Checks D003 (more than two choices, a warning), D004–D007 (the picture's path, file, PNG, at most 640x480), D008 (`scene` without a `picture`).
- A map's `music`: M003 (not a path under `music/`, or not in the package), M004 (not an Ogg file).
- Route test: `pack::open::tests::play_route_from_env` (ignored) plays `RAZDOR_PACK_PLAY` along the cells of
  `RAZDOR_PACK_ROUTE` (`x,y` or `wait N` per line), answers dialogs with the first choice, auto-fights, and
  prints the fired triggers and the story's end.
- Snapshot scene: `pack:<folder>[:<map>]`.

## Diagnostics

`src/pack/diag.rs` gives every problem a stable code and a field path. The codes (T001, T005, ...),
their text and hints are in `src/pack/codes.rs`; the trigger and dialog checks are `src/pack/triggers.rs`
and `check.rs`. CLI: `razdor-pack check <path> [--json]`, `razdor-pack explain <CODE> [--json]`,
`razdor-pack explain --list`. The Studio shows the same problems in its Problems tab.

## Snapshot scenes

`studio-start`, and `studio[:<folder>[:<map>[:<army>]]][:opts]` with opts `tool=`, `brush=`, `scale=`,
`drawer`, `ws=map|story`, `trigger=<name>`, `dialog=<name>` (parsed in `src/ui/studio/mod.rs`; `snap_ws`
keeps the workspace for every frame). Example: `studio:<folder>:<map>:ws=story:trigger=intro`. See the
`offscreen-snapshot` skill.

## Phones

Desktop first (the owner, Q11/Q14). On phones the Studio is for landscape only (the owner, 2026-12-01); an
upright phone is not a layout goal. The Story workspace shows a note that it is made for desktop screens.
On a window narrower than two 160-point leaves the workspace's tabs are shown in one panel (`guards::narrow_layout`, kept between frames, the saved layout untouched; backlog 1731), and dock splits are held to 0.1–0.9 (`guards::clamp_splits`).

## Not finished (2026-12-01)

- No hero choice screen for a package (the `--hero` flag only; Studio F5 is a Knight), no main menu entry,
  no `travel` between maps. Saving a play-test run as a video stays in the backlog (the owner, 2026-12-01).
- Edit paths (new trigger, template, row edit, choice add/remove, variable rename, map pick) are checked in
  screenshots only; the matching `razdor-pack` subcommands do not exist yet.
- Backlog (docs/specs/studio-editor-2026-12-01.md): Lua and field battles, `hero_figure`/`army_figure`,
  `sim_victory`, a translators' texts table, raw event conversion, a dialog graph, scenario settings.

## Parity guarantees

With no package loaded the game path does not change: package fields are empty and no trigger code runs.
The check is `ai_fingerprint` (`src/rules/ai/bigmap_bench.rs`): the AI state on every real map stays
identical. `src/pack/open.rs` has a smoke test that opens every example package and plays 30 days.
Update this file when the Studio's workspaces, the story model or the runtime change.
