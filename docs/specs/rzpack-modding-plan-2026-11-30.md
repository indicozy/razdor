# Implementation plan: `.DTm` import, the Studio, the mod layer (2026-11-30)

Plan for `docs/specs/rzpack-modding-2026-11-30.md`. Written with an advisor review (Fable). Each step is one brief,
one fresh Inkling session, one commit by Claude after review. The ledger of every step (builds, tests, clippy, rework
rounds, defects, verdict, Basalt numbers) is kept outside git in `/mnt/ai_models/llm-bench/results/rzpack-inkling/`.

## Approach

Do not merge `v2-packages` (51 conflicts, field battles, the Studio and runtime changes all at once). Transplant only
the pure package core (`src/pack` without campaign, open, playtest, runner, sim, playthroughs, trust; the
`razdor-pack` CLI), make it compile on `main`, and build the importer as the inverse of `pack::compile`: a converted
map compiles back to the original scenario, which is the strongest test the project can have. The runtime port
(playing a converted map in the UI) comes after, as its own slice.

## Slice 1: the importer

| Step | What | Done when |
|---|---|---|
| 1 | Make the transplanted core compile on `main` (API drift only; cut the links to modules not ported) | `cargo test --profile fasttest --lib pack::`, the `razdor-pack` build and clippy pass |
| 2 | A canonical dump of `dt::dtm::Scenario` (every field, structs destructured without `..`) | a test changes each field and sees the dump change |
| 3 | `razdor-pack import-dtm`: header, terrain, the canonical writer, the CLI; `ext` tables allowed and applied by compile | a scenario built in code round-trips through import → compile |
| 4 | Objects | round trip with objects |
| 5 | Buildings (typed + raw) | round trip with buildings |
| 6 | Armies, heroes, troops, named characters | round trip with armies |
| 7 | Every event kept raw in `events.dtm.toml` (texts in `texts/ru.toml`); `[victory]` typed when it matches, else `kind = "dtm"` | the round trip is exact except pictures |
| 8 | The corpus test over the install and the community installs (skipped without the env vars); the gaps ratchet (counts only) | every map imports, checks, compiles back equal except pictures, and imports twice to the same bytes |
| 9 | Original and compiled-back maps play 30 days (the real-maps helpers) | the same game-state fingerprint on every map |

State 2026-11-30: steps 1–9 done (65 of 65 maps). Texts were done inside steps 3–7. Report of the run:
`/mnt/ai_models/llm-bench/results/rzpack-inkling/` (local).

Field mapping: `docs/specs/rzpack-import-dtm-2026-11-30.md`.

## Slice 2 and later (each gets its own plan when it starts)

- Playing a converted map needs no runtime port: it compiles to a plain scenario the engine already plays (step 9).
  The UI entry for opening a package, the trigger runtime and events into triggers are later work.
- The Studio: port from `v2-packages` behind the `studio` cargo feature (desktop only).
- The mod layer: VFS overlay, mod list and load order, data patches, UI layouts as data, saves with mod lists.

## Rules from the design research (local notes, summarised)

Importer: field table first; a pure `bytes → (model, gaps)` core and a separate writer; deterministic ids; one
canonical TOML writer with `fmt --check` and `save(load(F)) == F`; one PNG per grid layer; a gaps ratchet; verify by
compiling both sides and comparing a canonical dump; fuzz the reader; goldens in git are hashes and counts only.
Editor: files with stable ids are the document, editor state only in `.editor/`, view state never saved; commands are
serde enums whose `apply` returns the inverse, absolute and idempotent, atomic on failure; brush strokes are one
transaction; every Studio action is also a `razdor-pack` subcommand with `--json`; per-file content hashes, atomic
writes; a debounced watcher with a base hash per file, reload when clean, entity-level three-way merge when dirty;
the editor core has no macroquad; property tests (do/undo = identity). Mod layer: VFS layers (base, community base,
mods in order, the active content package) with provenance; replacement by original path, new content by
`<package>:<id>`; keyed data patches with a loud error on a missing target and a conflict report; manifests with kind,
load order hints, conflicts, features, capabilities; saves store `(id, version, sim_hash, asset_hash)`; UI node ids as
a versioned contract, patches by id, sizes in sp/dp with the phone minimums enforced; Lua with no `io/os/debug`,
instruction and memory limits and a replay-determinism test; glTF as an ordinary asset kind with size budgets;
unknown fields stay errors except a namespaced `ext` table preserved on round trip.
