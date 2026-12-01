# Razdor Studio: tool panel and Story workspace (2026-12-01)

Owner's decisions from the grilling of 2026-12-01. Research behind them:
`docs/specs/studio-editor-research-2026-12-01.md`. Branch: `studio-ui-2026-12-01`.

## Destination

The Studio's left panel follows the active tool and shows pictures for everything that can be placed; a
right-hand Inspector edits what is selected; a «Сюжет» workspace edits a package's typed triggers, dialogs and
variables with forms, and what is edited there runs in the game; an imported map's raw DT events are readable
beside them. On top: play-test from Studio, live checks with usages, trigger templates.

**Studio prioritizes desktop screens** (the owner, 2026-12-01): every screen is designed and checked on desktop
first. On phones the new screens must open and work (no crash, no cut-off controls, mobile UI check run), with
no phone-specific layout this round.

## Decisions

| # | Question | Decision |
|---|---|---|
| Q1 | Destination | A (tool panel + Story workspace) plus the best extras on top; the tool panel is the first slice |
| Q2 | Which events are edited | Typed triggers and dialogs are edited; an imported map's raw DT events are shown read-only |
| Q3 | Trigger runtime | Port it from `origin/v2-packages` (`src/rules/triggers.rs`) first, before the forms. Without packages the game stays 100% DT |
| Q4 | Lua | Not this round unless the runtime cannot build without it; a trigger asking for Lua fails the package check with a clear message. Lua (custom fights, other triggers) is wanted later: backlog |
| Q5 | Old story editor | Port the story model and use `story_forms.rs` as the form base; the trigger list and the workspace are written new on today's docks, undo and commands. A code read decides what fits |
| Q6 | Sidebar | One panel whose contents follow the tool (DTMapEdit's palette does the same) |
| Q7-8 | Pictures | A grid of sprite thumbnails with names and search for units, buildings and objects; the three text drop-downs leave the options bar |
| Q9 | Selected object's properties | A new Inspector tab in the right column, Godot-style (changed markers, reset) |
| Q10 | Where Story lives | Its own «Сюжет» workspace; the map as a side tab for picking places |
| Q11 | Dialogs | A list of nodes (speaker, text, up to 5 choices, jump or actions, choices gated by variable conditions) with a preview; no node graph |
| Q12 | Format gaps vs the original (time window, repeat, hero class) | Verify the gap table against the original's spec this round and record it; the format gains fields in a later round |
| Q13 | Places for triggers | Pick a cell or paint a named area on the map; DT event points stay as imported |
| Q14 | Phones | Desktop first, phones usable (see above) |
| Q15a | Extras this round | Play-test from Studio; live checks + usages (jump to where a variable, dialog or area is used); trigger templates |
| Q15b | Out of scope | Converting raw DT events into typed triggers; Lua editing; a dialog node graph; scenario-wide settings editing |

## Changes after the grilling (the owner over Telegram, 2026-12-01)

- AI goals are IN this round: `army_goal`, `army_speed`, the `army_arrives` event (v2 `src/rules/ai/goals.rs` and its
  hooks). The hooks act only with a package loaded; a state-hash test proves a DT game's AI is unchanged.
- The editor must be AI ready: every package check and compile error carries a stable code, the file and line, the
  field, and a hint how to fix it; `razdor-pack check` / compile give `--json`; every Studio action stays a
  `razdor-pack` subcommand, so an agent can drive and fix a package without the UI. New slice S12.
- Field battles (`start_battle`) and Lua stay out (backlog).

## The owner's answers of 2026-12-01 morning (Telegram)

- «Сюжет» workspace: mockup A (three columns: triggers | form | Dialogs/Map/Inspector; Problems + Variables below).
- `start_battle`: option b, DT rules only (a normal DT battle with the named army, opened as a meeting). Field battles
  (`lua:`) stay out. `hero_figure` and `sim_victory` stay cut; `hero_figure` goes to the backlog (the owner, 2026-12-01 evening).
- Phone portrait: landscape only for now; Studio on an upright phone is not a goal this round.
- CI on `main`: fix it on its own branch (`ci-fix-2026-12-01`).

## Backlog (wanted, not this round)

- Lua for custom fights and other triggers (Q4).
- A texts table for translators: every dialog and message text of a package, ru/en side by side (Q15a).
- New trigger fields for confirmed gaps with the original (Q12). Verified table: "Package triggers vs the original's events" in `docs/OPEN_QUESTIONS.md` (new trigger fields for the confirmed gaps: see OPEN_QUESTIONS.md).
- `hero_figure` (and its sibling `army_figure`): draw the hero or an army on the map with another unit's figure or an
  army model, kept in the save. Пепельная Марка uses it 8 times and cannot open without it.
- Saving a game started with Play (F5): today it saves with no package attached (the save and a battle restart fail)
  and always as a Knight. Together with it: save a play-test run as a video (the owner, 2026-12-01).
- Converting raw DT events into typed triggers; dialog node graph; scenario settings editing (Q15b).

## Rules that apply

- Every changed screen is a UI change: off-screen screenshots to the owner and their yes before it reaches `main`.
- Editor rules from `docs/specs/rzpack-modding-plan-2026-11-30.md`: files with stable ids are the document;
  commands are serde enums whose `apply` returns the inverse; Studio actions are also `razdor-pack`
  subcommands; the editor core (`src/studio`) has no macroquad.
