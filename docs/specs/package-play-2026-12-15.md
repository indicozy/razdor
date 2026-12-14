# Playing a package as a game (2026-12-15)

A Razdor package (`.rzpack`, `docs/flows/studio.md`) can be edited and test-played from the Studio,
but it cannot be played to its end: the game draws none of its dialogs, an ending does not end the
game, and the only start (Studio «Играть») is always a Knight and saves without the package. This
round closes those gaps so that a one-map story package plays from start to ending and its saves
load back. All of it is Razdor's own package feature: with no package loaded nothing changes
(`ai_fingerprint`, `docs/flows/studio.md` "Parity guarantees").

Out of scope: `travel` (map to map; cut, T005), dialogs with more than two choices in the game,
a package list in the main menu, the Hub, the asset overlay (D5 of `rzpack-modding-2026-11-30.md`).

## P1. Package dialogs in the original's event window

- `handle_events` (`src/ui/world_view.rs`, `Event::Package(_) => {}`) builds a `ui::dialog::Dialog`
  from the `PendingDialog` and its `DialogDef` (`src/rules/triggers.rs`): title and text from the
  story's texts, the speaker's portrait as `Picture::Unit`.
- Buttons: no choices, one OK («Далее»); two choices, the window's two question buttons, labelled with
  the choices' texts; the answer calls `Game::answer_story_dialog(id, choice)` and its events go back
  through `handle_events`. One choice: OK answers it.
- More than two visible choices: `razdor-pack check` refuses them with a new code until a list window
  exists (Studio keeps editing them).
- Same look and sizes as the DT event window, on desktop and phones. It is still a UI change: the
  owner approves screenshots (desktop + phones, `razdor-ui` skill) before `main`.

## P2. A picture in a dialog

- `dialogs/*.toml` gets an optional `picture = "pictures/<name>.png"` (a path in the package).
  `razdor-pack check`: the file exists, is a PNG, at most the DT event picture's size; new codes with hints.
- The game shows it as `Picture::Image` in place of the speaker's portrait (both set: the picture wins).
- Saves carry nothing new: the picture is read from the opened package.

## P3. Endings end the game

- After any package events, `story_end()` is checked: `Victory` shows the original's victory window
  (picture `Stnd-2`), `Defeat` its defeat window (`Stnd-1`, `Dialog::defeat`), as a scenario's own
  ending does; OK goes to the main menu. An optional ending text (`victory`/`defeat` action argument)
  goes in the window.

## P4. Starting a package

- `razdor --pack <folder> [--map <id>]`: opens the package (`pack::open::open`), shows the new-game
  hero choice, then starts the map with that class. No main menu entry this round.
- Studio «Играть» goes through the same start, so it also asks for the class.
- Saves made in such a game carry `Pack { … }` (`src/rules/save.rs`), so save, load and battle restart
  work; a load without the package open gives `SaveError::PackageMissing` as now.

## Tests

- rules: a test package whose story opens a dialog with a picture, answers both choices and reaches
  each ending; save in the middle, load, finish.
- `razdor-pack check`: the new codes (too many choices, missing or oversized picture).
- UI: snapshot scenes for a package dialog (no choice, two choices, picture) and both endings, desktop
  and phones; the UI regression check; the mobile UI check.
- The example packages' smoke test (`src/pack/open.rs`) and the community map smoke test stay green.

## Steps

1. P3 + P4 (rules and start, no new look).
2. P2 (format and check).
3. P1 (the window), screenshots to the owner.
4. Flow doc `docs/flows/studio.md` updated; changelog and wiki only when the owner makes it public.
