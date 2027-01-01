//! `events.dtm.toml`: the raw scenario events of an imported map. Every event of the
//! scenario is kept raw, in scenario order, as one `[[event]]` table: the event's fields by
//! Rust name (nested conditions/results/flags as sub-tables), the texts as text keys
//! `event.<n>.title` / `event.<n>.question` / `event.<n>.message` in `texts/<lang>.toml`
//! (empty texts are not written). The event's `custom_picture` is not carried (the gap
//! names it). The flag script keeps `raw` — the source of truth; the parsed set/clear/
//! require_* fields are derived from it. Only fields differing from the default are written.

use serde::Deserialize;

use crate::dt::dtm::{Event, EventConditions, EventResults, FlagScript};

/// The file as parsed.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EventFile {
    /// The scenario's events, in scenario order.
    pub event: Vec<EventSpec>,
}

/// One event's raw fields. `title`/`question`/`message` are texts (text keys, see the file
/// docs) and `flags` is the raw flag script (see [`crate::pack::dtm_events::events_toml`]).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EventSpec {
    pub group_colour: u8,
    pub kind: u8,
    pub start_time: u32,
    pub repeat: u16,
    pub duration: u16,
    pub archetype: u8,
    pub conditions: ConditionsSpec,
    pub results: ResultsSpec,
    pub subordinate: u8,
    pub once: u8,
    pub unknown_23: [u8; 2],
    pub unknown_27: [u8; 2],
    pub unknown_87: [u8; 2],
    pub unknown_91: [u8; 2],
    pub generate_battle_army: u8,
    pub unknown_151: [u8; 12],
    pub unknown_165: [u8; 6],
    /// The raw flag script; the parsed set/clear/require_* are derived at build time.
    pub flags: Option<FlagsSpec>,
}

/// The conditions of an event (`EventConditions`, as a table).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConditionsSpec {
    /// 11: squad count; the sign encodes ≥ or ≤.
    pub squad_count: i16,
    /// 13: army strength.
    pub army_strength: i16,
    /// 15: army must be inactive.
    pub army_inactive: u16,
    /// 18: check "current stats".
    pub stats_check: u8,
    /// 19: level.
    pub level: i16,
    /// 21: gold.
    pub gold: i16,
    /// 25: holiness / mana.
    pub holiness_mana: i16,
    /// 29..36: building ownership.
    pub buildings_check: u8,
    pub buildings: [u16; 3],
    pub buildings_owner: [u8; 3],
    /// 36..46: named squads in some army.
    pub units_check: u8,
    pub units: [u16; 3],
    pub units_named: [u16; 3],
    pub units_owner: [u8; 3],
    /// 46..53: artifacts.
    pub artifacts_check: u8,
    pub artifacts: [u16; 3],
    pub artifacts_owner: [u8; 3],
    /// 53..56: player defeated armies.
    pub defeated_check: u8,
    pub defeated_armies: [u16; 2],
    /// 56..61: events happened with answer yes.
    pub happened_yes_check: u8,
    pub happened_yes: [u16; 2],
    /// 61..66: events not happened.
    pub not_happened_check: u8,
    pub not_happened: [u16; 2],
    /// 66..69: armies beaten by anyone.
    pub beaten_check: u8,
    pub beaten_armies: [u16; 2],
    /// 69..74: events happened with answer no.
    pub happened_no_check: u8,
    pub happened_no: [u16; 2],
    /// 74: meet army.
    pub meet_army: u16,
    /// 75: army is active.
    pub army_active: u16,
    /// 76: ask a yes/no question.
    pub confirm_question: u8,
    /// 146: army is in its home building.
    pub army_at_home: u16,
}

/// The results of an event (`EventResults`, as a table).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ResultsSpec {
    /// 16: army whose patrol changes.
    pub patrol_army: u16,
    /// 17: patrol delta.
    pub patrol_delta: i8,
    /// 77: relative event.
    pub relative_event: u16,
    /// 79: relative event delay in hours.
    pub relative_delay_hours: u16,
    /// 81: spell to activate on the player.
    pub cast_spell: u16,
    /// 82: picture: 200 defeat, 201 victory, otherwise a unit id.
    pub picture: u8,
    /// 83: experience change.
    pub experience: i16,
    /// 85: gold change.
    pub gold: i16,
    /// 89: mana change.
    pub mana: i16,
    /// 93: spells learned.
    pub spells_learned: [u16; 4],
    /// 97: units added.
    pub units_add: [u16; 4],
    /// 101: named characters for the added units.
    pub units_add_named: [u16; 4],
    /// 105: units removed.
    pub units_remove: [u16; 4],
    /// 109: named characters for the removed units.
    pub units_remove_named: [u16; 4],
    /// 113: artifacts gained.
    pub artifacts_add: [u16; 4],
    /// 117: artifacts lost.
    pub artifacts_remove: [u16; 4],
    /// 121: armies activated.
    pub activate_armies: [u16; 2],
    /// 123: army deactivated.
    pub deactivate_army: u16,
    /// 124: quest completed (event id).
    pub completes_quest: u16,
    /// 126: delay in hours.
    pub delay_hours: u16,
    /// 128: lanterns lit (point ids).
    pub light_lanterns: [u16; 4],
    /// 136: army that removed units go to.
    pub removed_units_to_army: u16,
    /// 137: new hero class (unit id).
    pub new_hero_class: u16,
    /// 138: chained (subordinate) event, run at once.
    pub chained_event: u16,
    /// 142: army that added units are taken from.
    pub units_from_army: u16,
    /// 143: move that army to the hero.
    pub move_to_hero: u8,
    /// 144: show army.
    pub show_army: u16,
    /// 145: a condition: the hero has exactly 1 HP.
    pub hero_one_hp: u8,
    /// 147: start a battle with this army.
    pub start_battle_with: u16,
    /// 148: "no meeting with army" (also a community opcode switch).
    pub no_meeting: u8,
    /// 149: repeat after a yes answer.
    pub repeat_after_yes: u8,
}

/// The raw flag script of an event (`[event.flags]`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FlagsSpec {
    /// Everything after the first `%` of the event's title, verbatim.
    pub raw: String,
}

impl EventSpec {
    /// The raw event, with the texts given. `custom_picture` is not carried by the file and
    /// stays `None`.
    pub fn to_event(&self, title: String, question: String, message: String) -> Event {
        let conditions = EventConditions {
            squad_count: self.conditions.squad_count,
            army_strength: self.conditions.army_strength,
            army_inactive: self.conditions.army_inactive,
            stats_check: self.conditions.stats_check,
            level: self.conditions.level,
            gold: self.conditions.gold,
            holiness_mana: self.conditions.holiness_mana,
            buildings_check: self.conditions.buildings_check,
            buildings: self.conditions.buildings,
            buildings_owner: self.conditions.buildings_owner,
            units_check: self.conditions.units_check,
            units: self.conditions.units,
            units_named: self.conditions.units_named,
            units_owner: self.conditions.units_owner,
            artifacts_check: self.conditions.artifacts_check,
            artifacts: self.conditions.artifacts,
            artifacts_owner: self.conditions.artifacts_owner,
            defeated_check: self.conditions.defeated_check,
            defeated_armies: self.conditions.defeated_armies,
            happened_yes_check: self.conditions.happened_yes_check,
            happened_yes: self.conditions.happened_yes,
            not_happened_check: self.conditions.not_happened_check,
            not_happened: self.conditions.not_happened,
            beaten_check: self.conditions.beaten_check,
            beaten_armies: self.conditions.beaten_armies,
            happened_no_check: self.conditions.happened_no_check,
            happened_no: self.conditions.happened_no,
            meet_army: self.conditions.meet_army,
            army_active: self.conditions.army_active,
            confirm_question: self.conditions.confirm_question,
            army_at_home: self.conditions.army_at_home,
        };
        let results = EventResults {
            patrol_army: self.results.patrol_army,
            patrol_delta: self.results.patrol_delta,
            relative_event: self.results.relative_event,
            relative_delay_hours: self.results.relative_delay_hours,
            cast_spell: self.results.cast_spell,
            picture: self.results.picture,
            experience: self.results.experience,
            gold: self.results.gold,
            mana: self.results.mana,
            spells_learned: self.results.spells_learned,
            units_add: self.results.units_add,
            units_add_named: self.results.units_add_named,
            units_remove: self.results.units_remove,
            units_remove_named: self.results.units_remove_named,
            artifacts_add: self.results.artifacts_add,
            artifacts_remove: self.results.artifacts_remove,
            activate_armies: self.results.activate_armies,
            deactivate_army: self.results.deactivate_army,
            completes_quest: self.results.completes_quest,
            delay_hours: self.results.delay_hours,
            light_lanterns: self.results.light_lanterns,
            removed_units_to_army: self.results.removed_units_to_army,
            new_hero_class: self.results.new_hero_class,
            chained_event: self.results.chained_event,
            units_from_army: self.results.units_from_army,
            move_to_hero: self.results.move_to_hero,
            show_army: self.results.show_army,
            hero_one_hp: self.results.hero_one_hp,
            start_battle_with: self.results.start_battle_with,
            no_meeting: self.results.no_meeting,
            repeat_after_yes: self.results.repeat_after_yes,
        };
        Event {
            group_colour: self.group_colour,
            kind: self.kind,
            start_time: self.start_time,
            repeat: self.repeat,
            duration: self.duration,
            archetype: self.archetype,
            conditions,
            results,
            subordinate: self.subordinate,
            once: self.once,
            unknown_23: self.unknown_23,
            unknown_27: self.unknown_27,
            unknown_87: self.unknown_87,
            unknown_91: self.unknown_91,
            generate_battle_army: self.generate_battle_army,
            unknown_151: self.unknown_151,
            unknown_165: self.unknown_165,
            title,
            question,
            message,
            flags: self.flags.as_ref().map(|f| flag_script(&f.raw)),
            custom_picture: None,
        }
    }
}

/// The parsed flag script of a raw script (the same derivation as `FlagScript::from_title`).
fn flag_script(raw: &str) -> FlagScript {
    let mut f = FlagScript { raw: raw.to_string(), ..FlagScript::default() };
    let (action, test) = match raw.split_once('=') {
        Some((a, t)) => (a, Some(t)),
        None => (raw, None),
    };
    if let Some(x) = action.strip_prefix('+') {
        f.set = Some(x.to_string());
    } else if let Some(x) = action.strip_prefix('-') {
        f.clear = Some(x.to_string());
    }
    if let Some(t) = test {
        match t.strip_prefix('/') {
            Some(x) => f.require_unset = Some(x.to_string()),
            None => f.require_set = Some(t.to_string()),
        }
    }
    f
}

/// The canonical `events.dtm.toml` text: one `[[event]]` per event, in order, only fields
/// differing from the default, the nested condition/result/flags sub-tables only when
/// non-default, and the flag script's `raw` only (the parsed set/clear/require_* fields are
/// derived at load). Returns the TOML text and the text block (`[event.<n>]` tables) written
/// into the package's `texts/<lang>.toml` (only non-empty texts).
pub fn events_toml(events: &[Event]) -> (String, String) {
    let mut out = String::new();
    let mut texts = String::new();
    for (i, ev) in events.iter().enumerate() {
        out.push_str("[[event]]\n");
        let line = |k: &str, v: &str, out: &mut String| {
            out.push_str(&crate::pack::write::line(k, v));
            out.push('\n');
        };
        // Top-level scalar fields.
        if ev.group_colour != 0 { line("group_colour", &ev.group_colour.to_string(), &mut out); }
        if ev.kind != 0 { line("kind", &ev.kind.to_string(), &mut out); }
        if ev.start_time != 0 { line("start_time", &ev.start_time.to_string(), &mut out); }
        if ev.repeat != 0 { line("repeat", &ev.repeat.to_string(), &mut out); }
        if ev.duration != 0 { line("duration", &ev.duration.to_string(), &mut out); }
        if ev.archetype != 0 { line("archetype", &ev.archetype.to_string(), &mut out); }
        if ev.subordinate != 0 { line("subordinate", &ev.subordinate.to_string(), &mut out); }
        if ev.once != 0 { line("once", &ev.once.to_string(), &mut out); }
        if ev.unknown_23 != [0; 2] { line("unknown_23", &int_array_i32(&ev.unknown_23.map(u8::into)), &mut out); }
        if ev.unknown_27 != [0; 2] { line("unknown_27", &int_array_i32(&ev.unknown_27.map(u8::into)), &mut out); }
        if ev.unknown_87 != [0; 2] { line("unknown_87", &int_array_i32(&ev.unknown_87.map(u8::into)), &mut out); }
        if ev.unknown_91 != [0; 2] { line("unknown_91", &int_array_i32(&ev.unknown_91.map(u8::into)), &mut out); }
        if ev.generate_battle_army != 0 { line("generate_battle_army", &ev.generate_battle_army.to_string(), &mut out); }
        if ev.unknown_151 != [0; 12] { line("unknown_151", &int_array_i32(&ev.unknown_151.map(u8::into)), &mut out); }
        if ev.unknown_165 != [0; 6] { line("unknown_165", &int_array_i32(&ev.unknown_165.map(u8::into)), &mut out); }
        // Conditions.
        let c = &ev.conditions;
        let cdefault = EventConditions::default();
        if *c != cdefault {
            out.push_str("\n[event.conditions]\n");
            write_conditions(&mut out, c);
        }
        // Results.
        let r = &ev.results;
        if *r != EventResults::default() {
            out.push_str("\n[event.results]\n");
            write_results(&mut out, r);
        }
        // Flags (raw only).
        if let Some(f) = &ev.flags {
            if !f.raw.is_empty() {
                out.push_str("\n[event.flags]\n");
                out.push_str(&crate::pack::write::line("raw", &crate::pack::write::string(&f.raw)));
                out.push('\n');
            }
        }
        out.push('\n');
        // Texts (only non-empty).
        let mut block = String::new();
        let mut wrote_any = false;
        if !ev.title.is_empty() { wrote_any = true; block.push_str(&crate::pack::write::line("title", &crate::pack::write::string(&ev.title))); block.push('\n'); }
        if !ev.question.is_empty() { wrote_any = true; block.push_str(&crate::pack::write::line("question", &crate::pack::write::string(&ev.question))); block.push('\n'); }
        if !ev.message.is_empty() { wrote_any = true; block.push_str(&crate::pack::write::line("message", &crate::pack::write::string(&ev.message))); block.push('\n'); }
        if wrote_any {
            texts.push_str(&format!("\n[event.{i}]\n"));
            texts.push_str(&block);
        }
    }
    (out, texts)
}

fn int_array_i32<const N: usize>(values: &[i32; N]) -> String {
    crate::pack::write::int_array(values.map(i64::from).as_slice())
}

fn write_conditions(out: &mut String, c: &EventConditions) {
    let mut line = |k: &str, v: String| {
        out.push_str(&crate::pack::write::line(k, &v));
        out.push('\n');
    };
    if c.squad_count != 0 { line("squad_count", c.squad_count.to_string()); }
    if c.army_strength != 0 { line("army_strength", c.army_strength.to_string()); }
    if c.army_inactive != 0 { line("army_inactive", c.army_inactive.to_string()); }
    if c.stats_check != 0 { line("stats_check", c.stats_check.to_string()); }
    if c.level != 0 { line("level", c.level.to_string()); }
    if c.gold != 0 { line("gold", c.gold.to_string()); }
    if c.holiness_mana != 0 { line("holiness_mana", c.holiness_mana.to_string()); }
    if c.buildings_check != 0 { line("buildings_check", c.buildings_check.to_string()); }
    if c.buildings != [0; 3] { line("buildings", int_array_u16(&c.buildings)); }
    if c.buildings_owner != [0; 3] { line("buildings_owner", int_array_u8(&c.buildings_owner)); }
    if c.units_check != 0 { line("units_check", c.units_check.to_string()); }
    if c.units != [0; 3] { line("units", int_array_u16(&c.units)); }
    if c.units_named != [0; 3] { line("units_named", int_array_u16(&c.units_named)); }
    if c.units_owner != [0; 3] { line("units_owner", int_array_u8(&c.units_owner)); }
    if c.artifacts_check != 0 { line("artifacts_check", c.artifacts_check.to_string()); }
    if c.artifacts != [0; 3] { line("artifacts", int_array_u16(&c.artifacts)); }
    if c.artifacts_owner != [0; 3] { line("artifacts_owner", int_array_u8(&c.artifacts_owner)); }
    if c.defeated_check != 0 { line("defeated_check", c.defeated_check.to_string()); }
    if c.defeated_armies != [0; 2] { line("defeated_armies", int_array_u16(&c.defeated_armies)); }
    if c.happened_yes_check != 0 { line("happened_yes_check", c.happened_yes_check.to_string()); }
    if c.happened_yes != [0; 2] { line("happened_yes", int_array_u16(&c.happened_yes)); }
    if c.not_happened_check != 0 { line("not_happened_check", c.not_happened_check.to_string()); }
    if c.not_happened != [0; 2] { line("not_happened", int_array_u16(&c.not_happened)); }
    if c.beaten_check != 0 { line("beaten_check", c.beaten_check.to_string()); }
    if c.beaten_armies != [0; 2] { line("beaten_armies", int_array_u16(&c.beaten_armies)); }
    if c.happened_no_check != 0 { line("happened_no_check", c.happened_no_check.to_string()); }
    if c.happened_no != [0; 2] { line("happened_no", int_array_u16(&c.happened_no)); }
    if c.meet_army != 0 { line("meet_army", c.meet_army.to_string()); }
    if c.army_active != 0 { line("army_active", c.army_active.to_string()); }
    if c.confirm_question != 0 { line("confirm_question", c.confirm_question.to_string()); }
    if c.army_at_home != 0 { line("army_at_home", c.army_at_home.to_string()); }
}

fn write_results(out: &mut String, r: &EventResults) {
    let mut line = |k: &str, v: String| {
        out.push_str(&crate::pack::write::line(k, &v));
        out.push('\n');
    };
    if r.patrol_army != 0 { line("patrol_army", r.patrol_army.to_string()); }
    if r.patrol_delta != 0 { line("patrol_delta", r.patrol_delta.to_string()); }
    if r.relative_event != 0 { line("relative_event", r.relative_event.to_string()); }
    if r.relative_delay_hours != 0 { line("relative_delay_hours", r.relative_delay_hours.to_string()); }
    if r.cast_spell != 0 { line("cast_spell", r.cast_spell.to_string()); }
    if r.picture != 0 { line("picture", r.picture.to_string()); }
    if r.experience != 0 { line("experience", r.experience.to_string()); }
    if r.gold != 0 { line("gold", r.gold.to_string()); }
    if r.mana != 0 { line("mana", r.mana.to_string()); }
    if r.spells_learned != [0; 4] { line("spells_learned", int_array_u16(&r.spells_learned)); }
    if r.units_add != [0; 4] { line("units_add", int_array_u16(&r.units_add)); }
    if r.units_add_named != [0; 4] { line("units_add_named", int_array_u16(&r.units_add_named)); }
    if r.units_remove != [0; 4] { line("units_remove", int_array_u16(&r.units_remove)); }
    if r.units_remove_named != [0; 4] { line("units_remove_named", int_array_u16(&r.units_remove_named)); }
    if r.artifacts_add != [0; 4] { line("artifacts_add", int_array_u16(&r.artifacts_add)); }
    if r.artifacts_remove != [0; 4] { line("artifacts_remove", int_array_u16(&r.artifacts_remove)); }
    if r.activate_armies != [0; 2] { line("activate_armies", int_array_u16(&r.activate_armies)); }
    if r.deactivate_army != 0 { line("deactivate_army", r.deactivate_army.to_string()); }
    if r.completes_quest != 0 { line("completes_quest", r.completes_quest.to_string()); }
    if r.delay_hours != 0 { line("delay_hours", r.delay_hours.to_string()); }
    if r.light_lanterns != [0; 4] { line("light_lanterns", int_array_u16(&r.light_lanterns)); }
    if r.removed_units_to_army != 0 { line("removed_units_to_army", r.removed_units_to_army.to_string()); }
    if r.new_hero_class != 0 { line("new_hero_class", r.new_hero_class.to_string()); }
    if r.chained_event != 0 { line("chained_event", r.chained_event.to_string()); }
    if r.units_from_army != 0 { line("units_from_army", r.units_from_army.to_string()); }
    if r.move_to_hero != 0 { line("move_to_hero", r.move_to_hero.to_string()); }
    if r.show_army != 0 { line("show_army", r.show_army.to_string()); }
    if r.hero_one_hp != 0 { line("hero_one_hp", r.hero_one_hp.to_string()); }
    if r.start_battle_with != 0 { line("start_battle_with", r.start_battle_with.to_string()); }
    if r.no_meeting != 0 { line("no_meeting", r.no_meeting.to_string()); }
    if r.repeat_after_yes != 0 { line("repeat_after_yes", r.repeat_after_yes.to_string()); }
}

fn int_array_u8<const N: usize>(values: &[u8; N]) -> String {
    crate::pack::write::int_array(values.map(i64::from).as_slice())
}

fn int_array_u16<const N: usize>(values: &[u16; N]) -> String {
    crate::pack::write::int_array(values.map(i64::from).as_slice())
}
