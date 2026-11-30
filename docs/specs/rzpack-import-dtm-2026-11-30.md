# `razdor-pack import-dtm`: the `.DTm` → `.rzpack` field table (2026-11-30)

The importer's spec (decision D4 of `docs/specs/rzpack-modding-2026-11-30.md`). It reads one `.DTm` map with
`dt::dtm::Scenario::parse…` and writes one package folder with one map. Pure core: `pack::import_dtm::import(&Scenario,
&DtInstall) -> (Package model, Gaps)`; writing files is a separate step through one canonical writer.

## Three classes for every field

- **Typed**: the field has a `.rzpack` format 1 field; the importer writes it there, and `pack::compile` writes it back.
- **Raw**: no format field yet. The importer keeps the value in a namespaced table `ext.dtm` on the same record
  (`[hero.ext.dtm]`, `[[building]] … [building.ext.dtm]`, `[[army]] … [army.ext.dtm]`, `[[point]] … [point.ext.dtm]`,
  `[ext.dtm]` at the top of `map.toml` for the header) with the field's Rust name as the key and its value as an
  integer or an array of integers. `pack::compile` applies `ext.dtm` after the typed fields, so a converted map
  compiles back to the same scenario. The Studio shows raw fields read-only. Every raw field also gets a line in
  `gaps.md` ("kept raw, not editable yet"). This is the research's "preserved-opaque" class and checklist item 25: the
  only change to format 1 is that a table named `ext` is allowed on these records (`deny_unknown_fields` stays for
  everything else), and `razdor-pack check` warns when a package outside an import uses `ext.dtm`.
- **Dropped**: cannot be carried at all in this slice; listed in `gaps.md` with counts. Events are the main one.

## Header (`Header`, `Scenario`)

| Field | Class | Where |
|---|---|---|
| width, height | typed | the size of `terrain.png` (50, 100 or 200; any other size is an import error) |
| start_time | typed | `start_date` (the clock's date) |
| relations | typed | `relations` |
| heroes[3] | typed | `[hero]`: `cell`, `gold`, `mana`, `troops` from the first offered preset; `classes` = the presets in use. Presets that differ from each other beyond the class: the differences go raw (`[hero.ext.dtm]` per class) |
| HeroPreset.start_building, artifacts, spells, unknown_* | raw | `[hero.ext.dtm]` |
| generator_seed, unknown_0x34, victory_event, defeat_event, unknown_0xd4/0xda, named_character_slots, scenario_kind, carry_over, unknown_0x117, scenario_picture_index, unknown_0x121 | raw | `[ext.dtm]` |
| title, description | typed | text keys `<map>.title`, `<map>.description` in `texts/ru.toml` |
| campaign_name, next_map | raw | `[ext.dtm]` (strings allowed here); campaigns are a later slice |
| named_characters | typed where an army's leader uses it (`leader.name`); the rest raw | |
| scenario_picture | dropped | gap: a custom picture (bytes from the game author; packages carry pictures only after the asset overlay, D5) |
| terrain | typed | `terrain.png`, default palette; a surface value with no palette colour is an import error naming the cell |

## Objects (`MapObject`)

| Field | Class | Where |
|---|---|---|
| x, y | typed | `cell` |
| class, sprite | typed | `kind` from the class (hills 1, mountains 5, stones 8, trees 9, dead_trees 10, thicket 11) and `sprite` when it differs from the kind's default; an unknown class: dropped, counted in `gaps.md` |

## Buildings (`Building`)

| Field | Class | Where |
|---|---|---|
| x, y | typed | `cell` |
| kind | typed | `type` |
| size_x, size_y | typed | `size` when it differs from the type's default |
| owner_army / faction | typed | `faction` |
| gold_per_day, gold_max | typed | `income`, `gold_max` |
| garrison | typed | `garrison` (units as `dt:` aliases, level shown from 1) |
| barracks / has_barracks | typed | `recruit` |
| name | typed | text key `building.<id>.name` (ids: `<type>-<n>` in file order, deterministic) |
| picture_variant, picture_type, event_slots, artifact_slots, event_count, linked_building, random_artifacts_for_sale, stale_artifacts, spells_for_sale, garrison_extra_defence, price_min, price_max, relations, mana_per_day, every unknown_* | raw | `[building.ext.dtm]` |

## Armies (`Army`)

| Field | Class | Where |
|---|---|---|
| x, y | typed | `cell` |
| id | typed | `id` = `army-<id>` |
| model | typed | `model` (feudal, bandits, …) when the model has a name; else raw |
| faction | typed | `faction` |
| troops | typed | `troops` |
| leader_unit, leader_level, named_character | typed | `leader` (name as a text key) |
| gold_income | typed | `gold` |
| tactical_cost_1, speed_correction, exp_like_player, hire_bonus_exp, home_building, artifacts, behaviour, patrols, patrol_radius, no_money, inactive, relations, aggression, every unknown_* | raw | `[army.ext.dtm]` |

## Points (`Point`)

| Field | Class | Where |
|---|---|---|
| x, y, radius, active | typed | `cell`, `radius`, `active` |
| id, model, serial, event_slots, priorities, active_duration, event_count, unknown_41 | raw | `[point.ext.dtm]` |

## Events (`Event`)

Revised 2026-11-30 during step 7 (Claude's call while the owner slept; reported to the owner): events are kept raw instead of
dropped, so nothing is lost and a converted map plays like the original once the runtime is ported.

- Every event goes into `maps/<id>/events.dtm.toml` as `[[event]]` with every field of `Event`, `EventConditions`,
  `EventResults` and `FlagScript` by its Rust name. Its texts (`title`, `question`, `message`) go into `texts/ru.toml`
  under `event.<n>.title` etc., and the event holds the keys. `custom_picture` is dropped with a gap (pictures wait for
  the asset overlay, D5).
- `[victory]`: when the scenario's victory event is exactly one of the format's kinds (`defeat_all`, `defeat_army`,
  `capture`, `reach`), it is typed. Otherwise `kind = "dtm"`: the victory is the raw event that `header.victory_event`
  names. With `events.dtm.toml` present, compile takes the event list from it verbatim and generates no victory event or
  point of its own.
- Each raw event gets one `raw` gap line (its index, kind, archetype; never its texts). Converting raw events into the
  format's triggers is slice 2, after reading the gap report.

## Determinism and tests

- Same input, same bytes: ids from file order, keys sorted, one canonical writer, no floats, no timestamps.
- Unit tests build scenarios in code (no game files in git).
- The corpus test (skipped unless `RAZDOR_DT_DIR` and `RAZDOR_COMMUNITY_DIR` are set): every map of the install and of
  every community install imports, passes `razdor-pack check`, compiles back to a scenario whose canonical dump equals
  the original's except the dropped fields, and imports twice to identical bytes. The committed ratchet holds counts
  per gap kind only.
- The canonical dump destructures every struct without `..`, and a test shows that changing any field changes the dump.
