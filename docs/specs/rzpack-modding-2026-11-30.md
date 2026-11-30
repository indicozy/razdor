# Razdor packages: `.DTm` import, the Studio, and modding everything (2026-11-30)

The owner's decisions from the grilling session of 2026-11-30 (Telegram, questions Q1–Q11). Branch
`rzpack-import-2026-11-30`. The implementation plan is in `docs/specs/rzpack-modding-plan-2026-11-30.md`;
the design research behind it (local notes, not in git) is folded into the plan.

## Goal

Anything in Discord Times can be modded through Razdor packages: maps, campaigns, units and other game
data, sounds, pictures, sprites, later 3D models, the main menu and the UI. The road there:

1. **Import:** `.DTm` maps convert to `.rzpack` packages.
2. **Edit:** Razdor Studio edits `.rzpack` packages.
3. **Extend:** a modular core where new features that `.DTm` never had (asset overlays, data patches, UI
   layouts as data, models) plug in without touching the importer or the editor's core.

This reverses the 2026-11-06 decision "Razdor's editor is abandoned" for the Studio on `.rzpack`. The old
`.DTm` editor (`src/editor`, `src/ui/editor`) stays abandoned; map makers who target the original keep using
DTMapEdit.

## Decisions

| # | Decision |
|---|---|
| D1 | The tool makes Razdor packages (`.rzpack`), not `.DTm` maps (Q1: B). The first job is importing `.DTm` files and converting them to `.rzpack`. |
| D2 | The format is the existing `.rzpack` from branch `v2-packages` (format 1; the format 2 design is written, not built). `src/pack/` and `razdor-pack` move from `v2-packages` onto current `main` on this branch, without the Studio at first (Q2). |
| D3 | The editor is Razdor Studio, Rust inside Razdor, ported from `v2-packages` after `src/pack/`. Not Godot: Battlewright's engine cannot run inside Razdor, and a second codebase would duplicate the DT readers (Q3: A). |
| D4 | First slice, `razdor-pack import-dtm`: terrain, hills, forests and other objects, buildings, armies and heroes, map texts (name, description, dialogs). Events are kept raw in `maps/<id>/events.dtm.toml` (revised 2026-11-30, see `docs/specs/rzpack-import-dtm-2026-11-30.md`); fields format 1 lacks are kept raw in `ext.dtm`; both are listed in `gaps.md`, never a near stand-in. Done when every map of the original campaign and of Community Update converts and passes `razdor-pack check`, with the gaps listed. Then a converted map is played in Razdor next to the original. Converting all events is a second slice, after the gap report is read (Q4). |
| D5 | Asset overlay: a package file at the same relative path as in the DT install replaces the original while the package is active. Modern formats are accepted (PNG, OGG, WAV; glTF later). New assets that DT lacks are added by id in their own folder and referenced from TOML (Q6). |
| D6 | Two kinds of package. **Content** (a map or a campaign): its overlay and patches apply only while one of its maps is played. **Mod** (global): turned on in a mod list with a load order; applies everywhere, the main menu and UI included; when two mods replace the same file, the one higher in the list wins (Q7: A). |
| D7 | UI modding: level 1 (pictures, sounds, fonts, texts through the overlay) and level 2 (screen layouts as TOML data on `src/ui/flex.rs`; a mod can move, hide or add buttons and change sizes and colours) now; screens move to data one at a time, the main menu first. Level 3 (Lua hooks in the UI, in the map scripts' sandbox) later; the format leaves room for it from the start (Q8). |
| D8 | Sprites (unit, building, army figure, battle animations, with their frames) are replaceable now through the overlay. glTF models for figures on the 2.5D map and in battle are a later slice; `models/` and a `model = …` field are reserved now so packages need no change later (Q9). |
| D9 | Game data (units, spells, items, buildings, economy: today DT's ini files) is patched by TOML files keyed by the `dt:` alias, holding only the changed fields, applied in load order. Community Update and Evolution become expressible as `.rzpack` mods (their difference from the base game); converting them is its own slice after the overlay (Q10). |
| D10 | Without packages Razdor stays 100% DT (the hard rule). Packages and mods are always the player's choice, off by default. |
| D11 | The Studio runs on PC only (Linux, Windows, macOS). Playing packages and mods works on every platform, phones included, installed from the Hub as now. A save records the active mods (id, version, hash) in load order; loading with a different set warns and offers to turn on the same mods from the Hub (Q11). |
| D12 | The code is written by Inkling 2 Mini on Basalt 0.6.0 (local, RTX 5060 Ti, away mode only) through OpenCode, one step at a time from a written brief. Claude reviews each step's diff, runs the changed modules' tests and clippy, and grades the step; a step Inkling fails twice goes to a Haiku agent. Pushes go to this branch only; the owner decides merges. Basalt's performance (tokens, requests, decode and prefill speed, context, RAM and VRAM, wall time) and every step's message log are recorded under `/mnt/ai_models/llm-bench/results/rzpack-inkling/`. |

## Out of scope for now

- Lua hooks in the UI (D7 level 3), glTF models (D8), converting Community Update and Evolution (D9): later
  slices, each with its own plan.
- Format 2 of `.rzpack` (`docs/superpowers/specs/2026-11-05-rzpack-format-2-design.md` on `v2-packages`):
  not started; the importer writes format 1 unless the plan decides otherwise.
- Any change to how Razdor plays the original's own maps.
