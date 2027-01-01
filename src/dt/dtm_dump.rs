//! A canonical line-by-line dump of a [`Scenario`]: one line per leaf field
//! (`path = value`), with a per-index line per array/Vec element. Used to compare a scenario
//! before and after an import/compile round trip; the dump must change whenever any field
//! changes, so it destructures every struct without a `..` pattern.

use sha2::{Digest, Sha256};

use super::dtm::{
    Army, Building, Event, EventConditions, EventResults, FlagScript, NamedCharacter, Scenario,
    Troop, HeroPreset, Header, MapObject, Point, RecruitSlot,
};

/// One line per leaf field: `path = value`, in a fixed order, e.g. `header.width = 100`,
/// `buildings[3].garrison[0].unit = 17`, `events[2].results.gold = -50`, `title = "…"`.
pub fn dump(s: &Scenario) -> Vec<String> {
    let Scenario {
        header,
        terrain,
        objects,
        buildings,
        armies,
        points,
        events,
        title,
        description,
        campaign_name,
        next_map,
        named_characters,
        scenario_picture,
        long_events,
        wide: _,
    } = s;
    let mut lines = Vec::new();
    dump_header(&mut lines, "header", header);
    lines.push(format!("terrain = {}", blob(terrain)));
    for (i, MapObject { x, y, sprite, class }) in objects.iter().enumerate() {
        let p = format!("objects[{i}]");
        lines.push(format!("{p}.x = {x}"));
        lines.push(format!("{p}.y = {y}"));
        lines.push(format!("{p}.sprite = {sprite}"));
        lines.push(format!("{p}.class = {class}"));
    }
    for (i, b) in buildings.iter().enumerate() {
        dump_building(&mut lines, &format!("buildings[{i}]"), b);
    }
    for (i, a) in armies.iter().enumerate() {
        dump_army(&mut lines, &format!("armies[{i}]"), a);
    }
    for (i, p) in points.iter().enumerate() {
        dump_point(&mut lines, &format!("points[{i}]"), p);
    }
    for (i, e) in events.iter().enumerate() {
        dump_event(&mut lines, &format!("events[{i}]"), e);
    }
    lines.push(format!("title = {title:?}"));
    lines.push(format!("description = {description:?}"));
    lines.push(format!("campaign_name = {campaign_name:?}"));
    lines.push(format!("next_map = {next_map:?}"));
    for (i, NamedCharacter { unit, name }) in named_characters.iter().enumerate() {
        let p = format!("named_characters[{i}]");
        lines.push(format!("{p}.unit = {unit}"));
        lines.push(format!("{p}.name = {name:?}"));
    }
    lines.push(format!("scenario_picture = {}", opt_blob(scenario_picture)));
    for (i, v) in long_events.iter().enumerate() {
        lines.push(format!("long_events[{i}] = {v}"));
    }
    lines
}

/// The lines that differ between two scenarios: each as `path: left -> right`, plus lines
/// present on one side only (lists of different length). Lines whose path starts with one
/// of `skip` are ignored (e.g. `"events"`, `"scenario_picture"`).
pub fn diff(a: &Scenario, b: &Scenario, skip: &[&str]) -> Vec<String> {
    let left: Vec<(String, String)> = dump(a)
        .into_iter()
        .map(|l| parse_line(&l))
        .filter(|(p, _)| !skipped(p, skip))
        .collect();
    let right: Vec<(String, String)> = dump(b)
        .into_iter()
        .map(|l| parse_line(&l))
        .filter(|(p, _)| !skipped(p, skip))
        .collect();
    let right_map: std::collections::BTreeMap<&str, &str> =
        right.iter().map(|(p, v)| (p.as_str(), v.as_str())).collect();
    let left_set: std::collections::BTreeSet<&str> =
        left.iter().map(|(p, _)| p.as_str()).collect();

    let mut out = Vec::new();
    for (p, v) in &left {
        match right_map.get(p.as_str()) {
            Some(rv) if rv == v => {}
            Some(rv) => out.push(format!("{p}: {v} -> {rv}")),
            None => out.push(format!("{p}: {v} -> <absent>")),
        }
    }
    for (p, v) in &right {
        if !left_set.contains(p.as_str()) {
            out.push(format!("{p}: <absent> -> {v}"));
        }
    }
    out
}

fn skipped(path: &str, skip: &[&str]) -> bool {
    skip.iter().any(|s| path == *s || path.starts_with(&format!("{s}.")) || path.starts_with(&format!("{s}[")))
}

fn parse_line(l: &str) -> (String, String) {
    let (p, v) = l.split_once(" = ").expect("dump line has no ` = `");
    (p.to_string(), v.to_string())
}

fn blob(bytes: &[u8]) -> String {
    let hash = hex(&Sha256::digest(bytes));
    format!("len={} sha256={hash}", bytes.len())
}

fn opt_blob(bytes: &Option<Vec<u8>>) -> String {
    match bytes {
        Some(b) => blob(b),
        None => "<none>".to_string(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn opt_str(s: &Option<String>) -> String {
    match s {
        Some(x) => format!("{x:?}"),
        None => "<none>".to_string(),
    }
}

fn dump_header(lines: &mut Vec<String>, p: &str, h: &Header) {
    let Header {
        width,
        height,
        generator_seed,
        unknown_0x34,
        start_time,
        heroes,
        victory_event,
        unknown_0xd4,
        defeat_event,
        unknown_0xda,
        relations,
        named_character_slots,
        scenario_kind,
        carry_over,
        unknown_0x117,
        scenario_picture_index,
        unknown_0x121,
    } = h;
    lines.push(format!("{p}.width = {width}"));
    lines.push(format!("{p}.height = {height}"));
    lines.push(format!("{p}.generator_seed = {generator_seed}"));
    lines.push(format!("{p}.unknown_0x34 = {unknown_0x34}"));
    lines.push(format!("{p}.start_time = {start_time}"));
    for (i, preset) in heroes.iter().enumerate() {
        dump_hero_preset(lines, &format!("{p}.heroes[{i}]"), preset);
    }
    lines.push(format!("{p}.victory_event = {victory_event}"));
    for (i, v) in unknown_0xd4.iter().enumerate() {
        lines.push(format!("{p}.unknown_0xd4[{i}] = {v}"));
    }
    lines.push(format!("{p}.defeat_event = {defeat_event}"));
    for (i, v) in unknown_0xda.iter().enumerate() {
        lines.push(format!("{p}.unknown_0xda[{i}] = {v}"));
    }
    for (i, row) in relations.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            lines.push(format!("{p}.relations[{i}][{j}] = {v}"));
        }
    }
    for (i, v) in named_character_slots.iter().enumerate() {
        lines.push(format!("{p}.named_character_slots[{i}] = {v}"));
    }
    lines.push(format!("{p}.scenario_kind = {scenario_kind}"));
    for (i, v) in carry_over.iter().enumerate() {
        lines.push(format!("{p}.carry_over[{i}] = {v}"));
    }
    for (i, v) in unknown_0x117.iter().enumerate() {
        lines.push(format!("{p}.unknown_0x117[{i}] = {v}"));
    }
    lines.push(format!("{p}.scenario_picture_index = {scenario_picture_index}"));
    for (i, v) in unknown_0x121.iter().enumerate() {
        lines.push(format!("{p}.unknown_0x121[{i}] = {v}"));
    }
}

fn dump_hero_preset(lines: &mut Vec<String>, p: &str, hp: &HeroPreset) {
    let HeroPreset {
        unknown_0,
        unknown_4,
        gold,
        mana,
        start_building,
        unknown_17,
        troops,
        x,
        y,
        artifacts,
        spells,
    } = hp;
    lines.push(format!("{p}.unknown_0 = {unknown_0}"));
    lines.push(format!("{p}.unknown_4 = {unknown_4}"));
    lines.push(format!("{p}.gold = {gold}"));
    lines.push(format!("{p}.mana = {mana}"));
    lines.push(format!("{p}.start_building = {start_building}"));
    for (i, v) in unknown_17.iter().enumerate() {
        lines.push(format!("{p}.unknown_17[{i}] = {v}"));
    }
    for (i, t) in troops.iter().enumerate() {
        dump_troop(lines, &format!("{p}.troops[{i}]"), t);
    }
    lines.push(format!("{p}.x = {x}"));
    lines.push(format!("{p}.y = {y}"));
    for (i, v) in artifacts.iter().enumerate() {
        lines.push(format!("{p}.artifacts[{i}] = {v}"));
    }
    for (i, v) in spells.iter().enumerate() {
        lines.push(format!("{p}.spells[{i}] = {v}"));
    }
}

fn dump_troop(lines: &mut Vec<String>, p: &str, t: &Troop) {
    let Troop { unit, level, count } = t;
    lines.push(format!("{p}.unit = {unit}"));
    lines.push(format!("{p}.level = {level}"));
    lines.push(format!("{p}.count = {count}"));
}

fn dump_recruit_slot(lines: &mut Vec<String>, p: &str, s: &RecruitSlot) {
    let RecruitSlot { unit, start_count, max_count } = s;
    lines.push(format!("{p}.unit = {unit}"));
    lines.push(format!("{p}.start_count = {start_count}"));
    lines.push(format!("{p}.max_count = {max_count}"));
}

fn dump_building(lines: &mut Vec<String>, p: &str, b: &Building) {
    let Building {
        x,
        y,
        picture_variant,
        picture_type,
        kind,
        unknown_7,
        event_slots,
        artifact_slots,
        barracks,
        gold_per_day,
        gold_max,
        unknown_286,
        event_count,
        size_x,
        size_y,
        unknown_291,
        owner_army,
        linked_building,
        has_barracks,
        random_artifacts_for_sale,
        stale_artifacts,
        unknown_302,
        spells_for_sale,
        garrison,
        garrison_extra_defence,
        price_min,
        price_max,
        faction,
        relations,
        unknown_342,
        mana_per_day,
        mana_max,
        unknown_352,
        start_for,
        recruit_all_types,
        garrison_ai_only,
        name,
        owner_name,
        description,
    } = b;
    lines.push(format!("{p}.x = {x}"));
    lines.push(format!("{p}.y = {y}"));
    lines.push(format!("{p}.picture_variant = {picture_variant}"));
    lines.push(format!("{p}.picture_type = {picture_type}"));
    lines.push(format!("{p}.kind = {kind}"));
    lines.push(format!("{p}.unknown_7 = {unknown_7}"));
    for (i, v) in event_slots.iter().enumerate() {
        lines.push(format!("{p}.event_slots[{i}] = {v}"));
    }
    for (i, v) in artifact_slots.iter().enumerate() {
        lines.push(format!("{p}.artifact_slots[{i}] = {v}"));
    }
    for (i, s) in barracks.iter().enumerate() {
        dump_recruit_slot(lines, &format!("{p}.barracks[{i}]"), s);
    }
    lines.push(format!("{p}.gold_per_day = {gold_per_day}"));
    lines.push(format!("{p}.gold_max = {gold_max}"));
    lines.push(format!("{p}.unknown_286 = {unknown_286}"));
    lines.push(format!("{p}.event_count = {event_count}"));
    lines.push(format!("{p}.size_x = {size_x}"));
    lines.push(format!("{p}.size_y = {size_y}"));
    lines.push(format!("{p}.unknown_291 = {unknown_291}"));
    lines.push(format!("{p}.owner_army = {owner_army}"));
    lines.push(format!("{p}.linked_building = {linked_building}"));
    lines.push(format!("{p}.has_barracks = {has_barracks}"));
    lines.push(format!("{p}.random_artifacts_for_sale = {random_artifacts_for_sale}"));
    for (i, v) in stale_artifacts.iter().enumerate() {
        lines.push(format!("{p}.stale_artifacts[{i}] = {v}"));
    }
    for (i, v) in unknown_302.iter().enumerate() {
        lines.push(format!("{p}.unknown_302[{i}] = {v}"));
    }
    for (i, v) in spells_for_sale.iter().enumerate() {
        lines.push(format!("{p}.spells_for_sale[{i}] = {v}"));
    }
    for (i, t) in garrison.iter().enumerate() {
        dump_troop(lines, &format!("{p}.garrison[{i}]"), t);
    }
    lines.push(format!("{p}.garrison_extra_defence = {garrison_extra_defence}"));
    lines.push(format!("{p}.price_min = {price_min}"));
    lines.push(format!("{p}.price_max = {price_max}"));
    lines.push(format!("{p}.faction = {faction}"));
    for (i, v) in relations.iter().enumerate() {
        lines.push(format!("{p}.relations[{i}] = {v}"));
    }
    for (i, v) in unknown_342.iter().enumerate() {
        lines.push(format!("{p}.unknown_342[{i}] = {v}"));
    }
    lines.push(format!("{p}.mana_per_day = {mana_per_day}"));
    lines.push(format!("{p}.mana_max = {mana_max}"));
    lines.push(format!("{p}.unknown_352 = {unknown_352}"));
    for (i, v) in start_for.iter().enumerate() {
        lines.push(format!("{p}.start_for[{i}] = {v}"));
    }
    lines.push(format!("{p}.recruit_all_types = {recruit_all_types}"));
    lines.push(format!("{p}.garrison_ai_only = {garrison_ai_only}"));
    lines.push(format!("{p}.name = {name:?}"));
    lines.push(format!("{p}.owner_name = {owner_name:?}"));
    lines.push(format!("{p}.description = {description:?}"));
}

fn dump_army(lines: &mut Vec<String>, p: &str, a: &Army) {
    let Army {
        x,
        y,
        id,
        model,
        tactical_cost_1,
        unknown_8,
        unknown_9,
        speed_correction,
        exp_like_player,
        unknown_15,
        gold_income,
        hire_bonus_exp,
        unknown_21,
        home_building,
        leader_unit,
        leader_level,
        troops,
        unknown_46,
        artifacts,
        unknown_53,
        named_character,
        behaviour,
        patrols,
        patrol_radius,
        no_money,
        inactive,
        faction,
        relations,
        aggression,
        respawn_days,
        exp_correction,
        ship,
        unknown_73,
        tactical_cost_2,
        ignored_by_ai,
        hunts_player_only,
        no_random_targets,
        no_socialising,
        unknown_80,
        no_building_interest,
        garrison_strength,
        respawn_all,
        spell,
        target_model,
        unknown_86,
        name,
        leader_name,
        description,
    } = a;
    lines.push(format!("{p}.x = {x}"));
    lines.push(format!("{p}.y = {y}"));
    lines.push(format!("{p}.id = {id}"));
    lines.push(format!("{p}.model = {model}"));
    lines.push(format!("{p}.tactical_cost_1 = {tactical_cost_1}"));
    lines.push(format!("{p}.unknown_8 = {unknown_8}"));
    for (i, v) in unknown_9.iter().enumerate() {
        lines.push(format!("{p}.unknown_9[{i}] = {v}"));
    }
    lines.push(format!("{p}.speed_correction = {speed_correction}"));
    lines.push(format!("{p}.exp_like_player = {exp_like_player}"));
    for (i, v) in unknown_15.iter().enumerate() {
        lines.push(format!("{p}.unknown_15[{i}] = {v}"));
    }
    lines.push(format!("{p}.gold_income = {gold_income}"));
    lines.push(format!("{p}.hire_bonus_exp = {hire_bonus_exp}"));
    for (i, v) in unknown_21.iter().enumerate() {
        lines.push(format!("{p}.unknown_21[{i}] = {v}"));
    }
    lines.push(format!("{p}.home_building = {home_building}"));
    lines.push(format!("{p}.leader_unit = {leader_unit}"));
    lines.push(format!("{p}.leader_level = {leader_level}"));
    for (i, t) in troops.iter().enumerate() {
        dump_troop(lines, &format!("{p}.troops[{i}]"), t);
    }
    for (i, v) in unknown_46.iter().enumerate() {
        lines.push(format!("{p}.unknown_46[{i}] = {v}"));
    }
    for (i, v) in artifacts.iter().enumerate() {
        lines.push(format!("{p}.artifacts[{i}] = {v}"));
    }
    for (i, v) in unknown_53.iter().enumerate() {
        lines.push(format!("{p}.unknown_53[{i}] = {v}"));
    }
    lines.push(format!("{p}.named_character = {named_character}"));
    lines.push(format!("{p}.behaviour = {behaviour}"));
    lines.push(format!("{p}.patrols = {patrols}"));
    lines.push(format!("{p}.patrol_radius = {patrol_radius}"));
    lines.push(format!("{p}.no_money = {no_money}"));
    lines.push(format!("{p}.inactive = {inactive}"));
    lines.push(format!("{p}.faction = {faction}"));
    for (i, v) in relations.iter().enumerate() {
        lines.push(format!("{p}.relations[{i}] = {v}"));
    }
    lines.push(format!("{p}.aggression = {aggression}"));
    lines.push(format!("{p}.respawn_days = {respawn_days}"));
    lines.push(format!("{p}.exp_correction = {exp_correction}"));
    lines.push(format!("{p}.ship = {ship}"));
    lines.push(format!("{p}.unknown_73 = {unknown_73}"));
    lines.push(format!("{p}.tactical_cost_2 = {tactical_cost_2}"));
    lines.push(format!("{p}.ignored_by_ai = {ignored_by_ai}"));
    lines.push(format!("{p}.hunts_player_only = {hunts_player_only}"));
    lines.push(format!("{p}.no_random_targets = {no_random_targets}"));
    lines.push(format!("{p}.no_socialising = {no_socialising}"));
    lines.push(format!("{p}.unknown_80 = {unknown_80}"));
    lines.push(format!("{p}.no_building_interest = {no_building_interest}"));
    lines.push(format!("{p}.garrison_strength = {garrison_strength}"));
    lines.push(format!("{p}.respawn_all = {respawn_all}"));
    lines.push(format!("{p}.spell = {spell}"));
    lines.push(format!("{p}.target_model = {target_model}"));
    for (i, v) in unknown_86.iter().enumerate() {
        lines.push(format!("{p}.unknown_86[{i}] = {v}"));
    }
    lines.push(format!("{p}.name = {name:?}"));
    lines.push(format!("{p}.leader_name = {leader_name:?}"));
    lines.push(format!("{p}.description = {description:?}"));
}

fn dump_point(lines: &mut Vec<String>, p: &str, pt: &Point) {
    let Point {
        x,
        y,
        id,
        model,
        serial,
        event_slots,
        priorities,
        active_duration,
        radius,
        event_count,
        active,
        unknown_41,
    } = pt;
    lines.push(format!("{p}.x = {x}"));
    lines.push(format!("{p}.y = {y}"));
    lines.push(format!("{p}.id = {id}"));
    lines.push(format!("{p}.model = {model}"));
    lines.push(format!("{p}.serial = {serial}"));
    for (i, v) in event_slots.iter().enumerate() {
        lines.push(format!("{p}.event_slots[{i}] = {v}"));
    }
    for (i, v) in priorities.iter().enumerate() {
        lines.push(format!("{p}.priorities[{i}] = {v}"));
    }
    lines.push(format!("{p}.active_duration = {active_duration}"));
    lines.push(format!("{p}.radius = {radius}"));
    lines.push(format!("{p}.event_count = {event_count}"));
    lines.push(format!("{p}.active = {active}"));
    for (i, v) in unknown_41.iter().enumerate() {
        lines.push(format!("{p}.unknown_41[{i}] = {v}"));
    }
}

fn dump_event(lines: &mut Vec<String>, p: &str, e: &Event) {
    let Event {
        group_colour,
        kind,
        start_time,
        repeat,
        duration,
        archetype,
        conditions,
        results,
        subordinate,
        once,
        unknown_23,
        unknown_27,
        unknown_87,
        unknown_91,
        generate_battle_army,
        unknown_151,
        unknown_165,
        title,
        question,
        message,
        flags,
        custom_picture,
    } = e;
    lines.push(format!("{p}.group_colour = {group_colour}"));
    lines.push(format!("{p}.kind = {kind}"));
    lines.push(format!("{p}.start_time = {start_time}"));
    lines.push(format!("{p}.repeat = {repeat}"));
    lines.push(format!("{p}.duration = {duration}"));
    lines.push(format!("{p}.archetype = {archetype}"));
    dump_conditions(lines, &format!("{p}.conditions"), conditions);
    dump_results(lines, &format!("{p}.results"), results);
    lines.push(format!("{p}.subordinate = {subordinate}"));
    lines.push(format!("{p}.once = {once}"));
    for (i, v) in unknown_23.iter().enumerate() {
        lines.push(format!("{p}.unknown_23[{i}] = {v}"));
    }
    for (i, v) in unknown_27.iter().enumerate() {
        lines.push(format!("{p}.unknown_27[{i}] = {v}"));
    }
    for (i, v) in unknown_87.iter().enumerate() {
        lines.push(format!("{p}.unknown_87[{i}] = {v}"));
    }
    for (i, v) in unknown_91.iter().enumerate() {
        lines.push(format!("{p}.unknown_91[{i}] = {v}"));
    }
    lines.push(format!("{p}.generate_battle_army = {generate_battle_army}"));
    for (i, v) in unknown_151.iter().enumerate() {
        lines.push(format!("{p}.unknown_151[{i}] = {v}"));
    }
    for (i, v) in unknown_165.iter().enumerate() {
        lines.push(format!("{p}.unknown_165[{i}] = {v}"));
    }
    lines.push(format!("{p}.title = {title:?}"));
    lines.push(format!("{p}.question = {question:?}"));
    lines.push(format!("{p}.message = {message:?}"));
    match flags {
        Some(f) => {
            let FlagScript { raw, set, clear, require_set, require_unset } = f;
            let fp = format!("{p}.flags");
            lines.push(format!("{fp}.raw = {raw:?}"));
            lines.push(format!("{fp}.set = {}", opt_str(set)));
            lines.push(format!("{fp}.clear = {}", opt_str(clear)));
            lines.push(format!("{fp}.require_set = {}", opt_str(require_set)));
            lines.push(format!("{fp}.require_unset = {}", opt_str(require_unset)));
        }
        None => lines.push(format!("{p}.flags = <none>")),
    }
    lines.push(format!("{p}.custom_picture = {}", opt_blob(custom_picture)));
}

fn dump_conditions(lines: &mut Vec<String>, p: &str, c: &EventConditions) {
    let EventConditions {
        squad_count,
        army_strength,
        army_inactive,
        stats_check,
        level,
        gold,
        holiness_mana,
        buildings_check,
        buildings,
        buildings_owner,
        units_check,
        units,
        units_named,
        units_owner,
        artifacts_check,
        artifacts,
        artifacts_owner,
        defeated_check,
        defeated_armies,
        happened_yes_check,
        happened_yes,
        not_happened_check,
        not_happened,
        beaten_check,
        beaten_armies,
        happened_no_check,
        happened_no,
        meet_army,
        army_active,
        confirm_question,
        army_at_home,
    } = c;
    lines.push(format!("{p}.squad_count = {squad_count}"));
    lines.push(format!("{p}.army_strength = {army_strength}"));
    lines.push(format!("{p}.army_inactive = {army_inactive}"));
    lines.push(format!("{p}.stats_check = {stats_check}"));
    lines.push(format!("{p}.level = {level}"));
    lines.push(format!("{p}.gold = {gold}"));
    lines.push(format!("{p}.holiness_mana = {holiness_mana}"));
    lines.push(format!("{p}.buildings_check = {buildings_check}"));
    for (i, v) in buildings.iter().enumerate() {
        lines.push(format!("{p}.buildings[{i}] = {v}"));
    }
    for (i, v) in buildings_owner.iter().enumerate() {
        lines.push(format!("{p}.buildings_owner[{i}] = {v}"));
    }
    lines.push(format!("{p}.units_check = {units_check}"));
    for (i, v) in units.iter().enumerate() {
        lines.push(format!("{p}.units[{i}] = {v}"));
    }
    for (i, v) in units_named.iter().enumerate() {
        lines.push(format!("{p}.units_named[{i}] = {v}"));
    }
    for (i, v) in units_owner.iter().enumerate() {
        lines.push(format!("{p}.units_owner[{i}] = {v}"));
    }
    lines.push(format!("{p}.artifacts_check = {artifacts_check}"));
    for (i, v) in artifacts.iter().enumerate() {
        lines.push(format!("{p}.artifacts[{i}] = {v}"));
    }
    for (i, v) in artifacts_owner.iter().enumerate() {
        lines.push(format!("{p}.artifacts_owner[{i}] = {v}"));
    }
    lines.push(format!("{p}.defeated_check = {defeated_check}"));
    for (i, v) in defeated_armies.iter().enumerate() {
        lines.push(format!("{p}.defeated_armies[{i}] = {v}"));
    }
    lines.push(format!("{p}.happened_yes_check = {happened_yes_check}"));
    for (i, v) in happened_yes.iter().enumerate() {
        lines.push(format!("{p}.happened_yes[{i}] = {v}"));
    }
    lines.push(format!("{p}.not_happened_check = {not_happened_check}"));
    for (i, v) in not_happened.iter().enumerate() {
        lines.push(format!("{p}.not_happened[{i}] = {v}"));
    }
    lines.push(format!("{p}.beaten_check = {beaten_check}"));
    for (i, v) in beaten_armies.iter().enumerate() {
        lines.push(format!("{p}.beaten_armies[{i}] = {v}"));
    }
    lines.push(format!("{p}.happened_no_check = {happened_no_check}"));
    for (i, v) in happened_no.iter().enumerate() {
        lines.push(format!("{p}.happened_no[{i}] = {v}"));
    }
    lines.push(format!("{p}.meet_army = {meet_army}"));
    lines.push(format!("{p}.army_active = {army_active}"));
    lines.push(format!("{p}.confirm_question = {confirm_question}"));
    lines.push(format!("{p}.army_at_home = {army_at_home}"));
}

fn dump_results(lines: &mut Vec<String>, p: &str, r: &EventResults) {
    let EventResults {
        patrol_army,
        patrol_delta,
        relative_event,
        relative_delay_hours,
        cast_spell,
        picture,
        experience,
        gold,
        mana,
        spells_learned,
        units_add,
        units_add_named,
        units_remove,
        units_remove_named,
        artifacts_add,
        artifacts_remove,
        activate_armies,
        deactivate_army,
        completes_quest,
        delay_hours,
        light_lanterns,
        removed_units_to_army,
        new_hero_class,
        chained_event,
        units_from_army,
        move_to_hero,
        show_army,
        hero_one_hp,
        start_battle_with,
        no_meeting,
        repeat_after_yes,
    } = r;
    lines.push(format!("{p}.patrol_army = {patrol_army}"));
    lines.push(format!("{p}.patrol_delta = {patrol_delta}"));
    lines.push(format!("{p}.relative_event = {relative_event}"));
    lines.push(format!("{p}.relative_delay_hours = {relative_delay_hours}"));
    lines.push(format!("{p}.cast_spell = {cast_spell}"));
    lines.push(format!("{p}.picture = {picture}"));
    lines.push(format!("{p}.experience = {experience}"));
    lines.push(format!("{p}.gold = {gold}"));
    lines.push(format!("{p}.mana = {mana}"));
    for (i, v) in spells_learned.iter().enumerate() {
        lines.push(format!("{p}.spells_learned[{i}] = {v}"));
    }
    for (i, v) in units_add.iter().enumerate() {
        lines.push(format!("{p}.units_add[{i}] = {v}"));
    }
    for (i, v) in units_add_named.iter().enumerate() {
        lines.push(format!("{p}.units_add_named[{i}] = {v}"));
    }
    for (i, v) in units_remove.iter().enumerate() {
        lines.push(format!("{p}.units_remove[{i}] = {v}"));
    }
    for (i, v) in units_remove_named.iter().enumerate() {
        lines.push(format!("{p}.units_remove_named[{i}] = {v}"));
    }
    for (i, v) in artifacts_add.iter().enumerate() {
        lines.push(format!("{p}.artifacts_add[{i}] = {v}"));
    }
    for (i, v) in artifacts_remove.iter().enumerate() {
        lines.push(format!("{p}.artifacts_remove[{i}] = {v}"));
    }
    for (i, v) in activate_armies.iter().enumerate() {
        lines.push(format!("{p}.activate_armies[{i}] = {v}"));
    }
    lines.push(format!("{p}.deactivate_army = {deactivate_army}"));
    lines.push(format!("{p}.completes_quest = {completes_quest}"));
    lines.push(format!("{p}.delay_hours = {delay_hours}"));
    for (i, v) in light_lanterns.iter().enumerate() {
        lines.push(format!("{p}.light_lanterns[{i}] = {v}"));
    }
    lines.push(format!("{p}.removed_units_to_army = {removed_units_to_army}"));
    lines.push(format!("{p}.new_hero_class = {new_hero_class}"));
    lines.push(format!("{p}.chained_event = {chained_event}"));
    lines.push(format!("{p}.units_from_army = {units_from_army}"));
    lines.push(format!("{p}.move_to_hero = {move_to_hero}"));
    lines.push(format!("{p}.show_army = {show_army}"));
    lines.push(format!("{p}.hero_one_hp = {hero_one_hp}"));
    lines.push(format!("{p}.start_battle_with = {start_battle_with}"));
    lines.push(format!("{p}.no_meeting = {no_meeting}"));
    lines.push(format!("{p}.repeat_after_yes = {repeat_after_yes}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dt::dtm::*;

    fn preset() -> HeroPreset {
        HeroPreset {
            unknown_0: 1,
            unknown_4: 2,
            gold: 500,
            mana: 300,
            start_building: 3,
            unknown_17: [7, 7],
            troops: [Troop { unit: 4, level: 1, count: 2 }; 6],
            x: 2,
            y: 5,
            artifacts: [11, 12, 13],
            spells: [1, 2, 3, 4, 5, 6],
        }
    }

    fn building() -> Building {
        Building {
            x: 3,
            y: 4,
            picture_variant: 1,
            picture_type: 2,
            kind: 3,
            unknown_7: 7,
            event_slots: [7u16; 64],
            artifact_slots: [8u16; 64],
            barracks: [RecruitSlot { unit: 4, start_count: 1, max_count: 9 }; 6],
            gold_per_day: 55,
            gold_max: 120,
            unknown_286: 6,
            event_count: 2,
            size_x: 2,
            size_y: 3,
            unknown_291: 2,
            owner_army: 0x1F,
            linked_building: 1,
            has_barracks: 1,
            random_artifacts_for_sale: 2,
            stale_artifacts: [3; 6],
            unknown_302: [4; 6],
            spells_for_sale: [5; 6],
            garrison: [Troop { unit: 9, level: 1, count: 2 }; 6],
            garrison_extra_defence: 1,
            price_min: 10,
            price_max: 20,
            faction: 4,
            relations: [1, -2, 3, -3],
            unknown_342: [8; 8],
            mana_per_day: 2,
            mana_max: 50,
            unknown_352: 1,
            start_for: [1, 2, 3],
            recruit_all_types: 1,
            garrison_ai_only: 1,
            name: "B".to_string(),
            owner_name: "O".to_string(),
            description: "D".to_string(),
        }
    }

    fn army() -> Army {
        Army {
            id: 1,
            model: 5,
            x: 1,
            y: 2,
            tactical_cost_1: 7,
            unknown_8: 1,
            unknown_9: [2; 4],
            speed_correction: -3,
            exp_like_player: 1,
            unknown_15: [2; 2],
            gold_income: 500,
            hire_bonus_exp: 3,
            unknown_21: [2; 4],
            home_building: 1,
            leader_unit: 4,
            leader_level: 2,
            troops: [Troop { unit: 9, level: 1, count: 2 }; 6],
            unknown_46: [2; 4],
            artifacts: [1, 2, 3],
            unknown_53: [2; 5],
            named_character: 1,
            behaviour: 1,
            patrols: 2,
            patrol_radius: 3,
            no_money: 1,
            inactive: 1,
            faction: 2,
            relations: [1, -2, 3, -1],
            aggression: -20,
            respawn_days: 5,
            exp_correction: 100,
            ship: 1,
            unknown_73: 1,
            tactical_cost_2: 9,
            ignored_by_ai: 1,
            hunts_player_only: 1,
            no_random_targets: 1,
            no_socialising: 1,
            unknown_80: 4,
            no_building_interest: 1,
            garrison_strength: 50,
            respawn_all: 1,
            spell: 2,
            target_model: 1,
            unknown_86: [2; 3],
            name: "A".to_string(),
            leader_name: "L".to_string(),
            description: "D".to_string(),
        }
    }

    fn point() -> Point {
        Point {
            x: 1,
            y: 1,
            id: 2,
            model: 8,
            serial: 3,
            event_slots: [1; 10],
            priorities: [1, 2, 3, 4],
            active_duration: 5,
            radius: 24,
            event_count: 1,
            active: 1,
            unknown_41: [2; 58],
        }
    }

    fn conditions() -> EventConditions {
        EventConditions {
            squad_count: -5,
            army_strength: 100,
            army_inactive: 1,
            stats_check: 1,
            level: -3,
            gold: -50,
            holiness_mana: 30,
            buildings_check: 1,
            buildings: [1, 2, 3],
            buildings_owner: [4, 5, 6],
            units_check: 1,
            units: [7, 8, 9],
            units_named: [1, 2, 3],
            units_owner: [1, 2, 3],
            artifacts_check: 1,
            artifacts: [1, 2, 3],
            artifacts_owner: [1, 2, 3],
            defeated_check: 1,
            defeated_armies: [1, 2],
            happened_yes_check: 1,
            happened_yes: [10, 11],
            not_happened_check: 1,
            not_happened: [12, 13],
            beaten_check: 1,
            beaten_armies: [1, 2],
            happened_no_check: 1,
            happened_no: [14, 15],
            meet_army: 3,
            army_active: 1,
            confirm_question: 1,
            army_at_home: 1,
        }
    }

    fn results() -> EventResults {
        EventResults {
            patrol_army: 1,
            patrol_delta: -1,
            relative_event: 2,
            relative_delay_hours: 3,
            cast_spell: 1,
            picture: 200,
            experience: -10,
            gold: -50,
            mana: 20,
            spells_learned: [1, 2, 3, 4],
            units_add: [5, 6, 7, 8],
            units_add_named: [1, 2, 3, 4],
            units_remove: [9, 10, 11, 12],
            units_remove_named: [1, 2, 3, 4],
            artifacts_add: [5, 6, 7, 8],
            artifacts_remove: [9, 10, 11, 12],
            activate_armies: [1, 2],
            deactivate_army: 3,
            completes_quest: 4,
            delay_hours: 5,
            light_lanterns: [1, 2, 3, 4],
            removed_units_to_army: 5,
            new_hero_class: 6,
            chained_event: 7,
            units_from_army: 8,
            move_to_hero: 1,
            show_army: 2,
            hero_one_hp: 1,
            start_battle_with: 3,
            no_meeting: 1,
            repeat_after_yes: 1,
        }
    }

    fn event() -> Event {
        Event {
            group_colour: 2,
            kind: 3,
            start_time: 1000,
            repeat: 1440,
            duration: 3600,
            archetype: 2,
            conditions: conditions(),
            results: results(),
            subordinate: 1,
            once: 1,
            unknown_23: [1, 2],
            unknown_27: [3, 4],
            unknown_87: [5, 6],
            unknown_91: [7, 8],
            generate_battle_army: 1,
            unknown_151: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            unknown_165: [1, 2, 3, 4, 5, 6],
            title: "T%+Foo=bar".to_string(),
            question: "Q".to_string(),
            message: "M".to_string(),
            flags: Some(FlagScript::from_title("T%+Foo=bar").unwrap()),
            custom_picture: Some(vec![1, 2, 3, 4]),
        }
    }

    fn header() -> Header {
        Header {
            width: 100,
            height: 50,
            generator_seed: 42,
            unknown_0x34: 1,
            start_time: 1000,
            heroes: [preset(), preset(), preset()],
            victory_event: 1,
            unknown_0xd4: [1, 2, 3, 4],
            defeat_event: 2,
            unknown_0xda: [5, 6, 7, 8],
            relations: [[1, 0, 0, -2], [2, 0, 0, -2], [3, 0, 0, -2], [4, 0, 0, -2]],
            named_character_slots: [74u8; 32],
            scenario_kind: 2,
            carry_over: [1, 2, 3, 4, 5, 6, 7],
            unknown_0x117: [1, 2, 3, 4, 5],
            scenario_picture_index: 3,
            unknown_0x121: [9; 14],
        }
    }

    fn base() -> Scenario {
        Scenario {
            header: header(),
            terrain: vec![5, 6, 7, 8, 9],
            objects: vec![MapObject { x: 2, y: 1, sprite: 42, class: 9 }],
            buildings: vec![building()],
            armies: vec![army()],
            points: vec![point()],
            events: vec![event()],
            title: "Title".to_string(),
            description: "Desc".to_string(),
            campaign_name: "Camp".to_string(),
            next_map: "next.DTm".to_string(),
            named_characters: vec![NamedCharacter { unit: 74, name: "Hero".to_string() }],
            scenario_picture: Some(vec![1, 2, 3]),
            long_events: vec![],
            wide: Default::default(),
        }
    }

    macro_rules! one {
        ($name:ident, $path_prefix:literal, $mut:expr) => {
            #[test]
            fn $name() {
                let orig = base();
                let mut changed = base();
                ($mut)(&mut changed);
                let lines = diff(&orig, &changed, &[]);
                assert_eq!(lines.len(), 1, "diff lines: {lines:?}");
                let expected = $path_prefix.trim_end().strip_suffix('=').map(|x| x.trim_end()).unwrap_or($path_prefix.trim_end());
                assert!(
                    lines[0].starts_with(expected) && lines[0].contains(": "),
                    "line: {} (wanted prefix: {})", lines[0], $path_prefix
                );
            }
        };
    }

    one!(hdr_width, "header.width = ", |s: &mut Scenario| s.header.width = 101);
    one!(hdr_height, "header.height = ", |s: &mut Scenario| s.header.height = 51);
    one!(hdr_seed, "header.generator_seed = ", |s: &mut Scenario| s.header.generator_seed = 43);
    one!(hdr_0x34, "header.unknown_0x34 = ", |s: &mut Scenario| s.header.unknown_0x34 = 2);
    one!(hdr_start, "header.start_time = ", |s: &mut Scenario| s.header.start_time = 1001);
    one!(hdr_victory, "header.victory_event = ", |s: &mut Scenario| s.header.victory_event = 2);
    one!(hdr_0xd4_0, "header.unknown_0xd4[0] = ", |s: &mut Scenario| s.header.unknown_0xd4[0] = 9);
    one!(hdr_defeat, "header.defeat_event = ", |s: &mut Scenario| s.header.defeat_event = 3);
    one!(hdr_0xda_3, "header.unknown_0xda[3] = ", |s: &mut Scenario| s.header.unknown_0xda[3] = 9);
    one!(hdr_relations_00, "header.relations[0][0] = ", |s: &mut Scenario| s.header.relations[0][0] = 9);
    one!(hdr_slot_5, "header.named_character_slots[5] = ", |s: &mut Scenario| s.header.named_character_slots[5] = 75);
    one!(hdr_kind, "header.scenario_kind = ", |s: &mut Scenario| s.header.scenario_kind = 3);
    one!(hdr_carry_1, "header.carry_over[1] = ", |s: &mut Scenario| s.header.carry_over[1] = 9);
    one!(hdr_0x117_2, "header.unknown_0x117[2] = ", |s: &mut Scenario| s.header.unknown_0x117[2] = 9);
    one!(hdr_picture_idx, "header.scenario_picture_index = ", |s: &mut Scenario| s.header.scenario_picture_index = 4);
    one!(hdr_0x121_13, "header.unknown_0x121[13] = ", |s: &mut Scenario| s.header.unknown_0x121[13] = 8);
    one!(hdr_heroes_0_gold, "header.heroes[0].gold = ", |s: &mut Scenario| s.header.heroes[0].gold = 501);

    one!(preset_0, "header.heroes[0].unknown_0 = ", |s: &mut Scenario| s.header.heroes[0].unknown_0 = 2);
    one!(preset_4, "header.heroes[0].unknown_4 = ", |s: &mut Scenario| s.header.heroes[0].unknown_4 = 3);
    one!(preset_mana, "header.heroes[0].mana = ", |s: &mut Scenario| s.header.heroes[0].mana = 301);
    one!(preset_start_building, "header.heroes[0].start_building = ", |s: &mut Scenario| s.header.heroes[0].start_building = 4);
    one!(preset_17_1, "header.heroes[0].unknown_17[1] = ", |s: &mut Scenario| s.header.heroes[0].unknown_17[1] = 8);
    one!(preset_troops_2, "header.heroes[0].troops[2].unit = ", |s: &mut Scenario| s.header.heroes[0].troops[2].unit = 5);
    one!(preset_x, "header.heroes[0].x = ", |s: &mut Scenario| s.header.heroes[0].x = 3);
    one!(preset_y, "header.heroes[0].y = ", |s: &mut Scenario| s.header.heroes[0].y = 6);
    one!(preset_artifacts_1, "header.heroes[0].artifacts[1] = ", |s: &mut Scenario| s.header.heroes[0].artifacts[1] = 13);
    one!(preset_spells_5, "header.heroes[0].spells[5] = ", |s: &mut Scenario| s.header.heroes[0].spells[5] = 7);

    one!(troop_level, "header.heroes[0].troops[0].level = ", |s: &mut Scenario| s.header.heroes[0].troops[0].level = 2);
    one!(troop_count, "header.heroes[0].troops[0].count = ", |s: &mut Scenario| s.header.heroes[0].troops[0].count = 3);

    one!(recruit_unit, "buildings[0].barracks[0].unit = ", |s: &mut Scenario| s.buildings[0].barracks[0].unit = 5);
    one!(recruit_start, "buildings[0].barracks[0].start_count = ", |s: &mut Scenario| s.buildings[0].barracks[0].start_count = 2);
    one!(recruit_max, "buildings[0].barracks[0].max_count = ", |s: &mut Scenario| s.buildings[0].barracks[0].max_count = 10);

    one!(map_x, "objects[0].x = ", |s: &mut Scenario| s.objects[0].x = 3);
    one!(map_y, "objects[0].y = ", |s: &mut Scenario| s.objects[0].y = 2);
    one!(map_sprite, "objects[0].sprite = ", |s: &mut Scenario| s.objects[0].sprite = 43);
    one!(map_class, "objects[0].class = ", |s: &mut Scenario| s.objects[0].class = 10);

    one!(bld_x, "buildings[0].x = ", |s: &mut Scenario| s.buildings[0].x = 4);
    one!(bld_y, "buildings[0].y = ", |s: &mut Scenario| s.buildings[0].y = 5);
    one!(bld_pv, "buildings[0].picture_variant = ", |s: &mut Scenario| s.buildings[0].picture_variant = 2);
    one!(bld_pt, "buildings[0].picture_type = ", |s: &mut Scenario| s.buildings[0].picture_type = 3);
    one!(bld_kind, "buildings[0].kind = ", |s: &mut Scenario| s.buildings[0].kind = 4);
    one!(bld_7, "buildings[0].unknown_7 = ", |s: &mut Scenario| s.buildings[0].unknown_7 = 8);
    one!(bld_event_slot_3, "buildings[0].event_slots[3] = ", |s: &mut Scenario| s.buildings[0].event_slots[3] = 9);
    one!(bld_artifact_slot_2, "buildings[0].artifact_slots[2] = ", |s: &mut Scenario| s.buildings[0].artifact_slots[2] = 9);
    one!(bld_gold_p_day, "buildings[0].gold_per_day = ", |s: &mut Scenario| s.buildings[0].gold_per_day = 56);
    one!(bld_gold_max, "buildings[0].gold_max = ", |s: &mut Scenario| s.buildings[0].gold_max = 121);
    one!(bld_286, "buildings[0].unknown_286 = ", |s: &mut Scenario| s.buildings[0].unknown_286 = 7);
    one!(bld_event_count, "buildings[0].event_count = ", |s: &mut Scenario| s.buildings[0].event_count = 3);
    one!(bld_size_x, "buildings[0].size_x = ", |s: &mut Scenario| s.buildings[0].size_x = 3);
    one!(bld_size_y, "buildings[0].size_y = ", |s: &mut Scenario| s.buildings[0].size_y = 4);
    one!(bld_291, "buildings[0].unknown_291 = ", |s: &mut Scenario| s.buildings[0].unknown_291 = 3);
    one!(bld_owner, "buildings[0].owner_army = ", |s: &mut Scenario| s.buildings[0].owner_army = 0x20);
    one!(bld_linked, "buildings[0].linked_building = ", |s: &mut Scenario| s.buildings[0].linked_building = 2);
    one!(bld_has_barracks, "buildings[0].has_barracks = ", |s: &mut Scenario| s.buildings[0].has_barracks = 2);
    one!(bld_random_artifacts, "buildings[0].random_artifacts_for_sale = ", |s: &mut Scenario| s.buildings[0].random_artifacts_for_sale = 3);
    one!(bld_stale_2, "buildings[0].stale_artifacts[2] = ", |s: &mut Scenario| s.buildings[0].stale_artifacts[2] = 4);
    one!(bld_302_1, "buildings[0].unknown_302[1] = ", |s: &mut Scenario| s.buildings[0].unknown_302[1] = 5);
    one!(bld_spells_2, "buildings[0].spells_for_sale[2] = ", |s: &mut Scenario| s.buildings[0].spells_for_sale[2] = 6);
    one!(bld_garrison_3, "buildings[0].garrison[3].unit = ", |s: &mut Scenario| s.buildings[0].garrison[3].unit = 10);
    one!(bld_extra_def, "buildings[0].garrison_extra_defence = ", |s: &mut Scenario| s.buildings[0].garrison_extra_defence = 2);
    one!(bld_price_min, "buildings[0].price_min = ", |s: &mut Scenario| s.buildings[0].price_min = 11);
    one!(bld_price_max, "buildings[0].price_max = ", |s: &mut Scenario| s.buildings[0].price_max = 21);
    one!(bld_faction, "buildings[0].faction = ", |s: &mut Scenario| s.buildings[0].faction = 5);
    one!(bld_relations_2, "buildings[0].relations[2] = ", |s: &mut Scenario| s.buildings[0].relations[2] = 4);
    one!(bld_342_7, "buildings[0].unknown_342[7] = ", |s: &mut Scenario| s.buildings[0].unknown_342[7] = 9);
    one!(bld_mana_p_day, "buildings[0].mana_per_day = ", |s: &mut Scenario| s.buildings[0].mana_per_day = 3);
    one!(bld_mana_max, "buildings[0].mana_max = ", |s: &mut Scenario| s.buildings[0].mana_max = 51);
    one!(bld_352, "buildings[0].unknown_352 = ", |s: &mut Scenario| s.buildings[0].unknown_352 = 2);
    one!(bld_start_for_1, "buildings[0].start_for[1] = ", |s: &mut Scenario| s.buildings[0].start_for[1] = 9);
    one!(bld_recruit_all, "buildings[0].recruit_all_types = ", |s: &mut Scenario| s.buildings[0].recruit_all_types = 2);
    one!(bld_garrison_ai, "buildings[0].garrison_ai_only = ", |s: &mut Scenario| s.buildings[0].garrison_ai_only = 2);
    one!(bld_name, "buildings[0].name = ", |s: &mut Scenario| s.buildings[0].name = "B2".to_string());
    one!(bld_owner_name, "buildings[0].owner_name = ", |s: &mut Scenario| s.buildings[0].owner_name = "O2".to_string());
    one!(bld_desc, "buildings[0].description = ", |s: &mut Scenario| s.buildings[0].description = "D2".to_string());

    one!(army_id, "armies[0].id = ", |s: &mut Scenario| s.armies[0].id = 2);
    one!(army_model, "armies[0].model = ", |s: &mut Scenario| s.armies[0].model = 6);
    one!(army_x, "armies[0].x = ", |s: &mut Scenario| s.armies[0].x = 3);
    one!(army_y, "armies[0].y = ", |s: &mut Scenario| s.armies[0].y = 4);
    one!(army_tc1, "armies[0].tactical_cost_1 = ", |s: &mut Scenario| s.armies[0].tactical_cost_1 = 8);
    one!(army_8, "armies[0].unknown_8 = ", |s: &mut Scenario| s.armies[0].unknown_8 = 2);
    one!(army_9_2, "armies[0].unknown_9[2] = ", |s: &mut Scenario| s.armies[0].unknown_9[2] = 3);
    one!(army_speed, "armies[0].speed_correction = ", |s: &mut Scenario| s.armies[0].speed_correction = -4);
    one!(army_exp_player, "armies[0].exp_like_player = ", |s: &mut Scenario| s.armies[0].exp_like_player = 2);
    one!(army_15_1, "armies[0].unknown_15[1] = ", |s: &mut Scenario| s.armies[0].unknown_15[1] = 3);
    one!(army_gold, "armies[0].gold_income = ", |s: &mut Scenario| s.armies[0].gold_income = 501);
    one!(army_hire, "armies[0].hire_bonus_exp = ", |s: &mut Scenario| s.armies[0].hire_bonus_exp = 4);
    one!(army_21_0, "armies[0].unknown_21[0] = ", |s: &mut Scenario| s.armies[0].unknown_21[0] = 3);
    one!(army_home, "armies[0].home_building = ", |s: &mut Scenario| s.armies[0].home_building = 2);
    one!(army_leader_unit, "armies[0].leader_unit = ", |s: &mut Scenario| s.armies[0].leader_unit = 5);
    one!(army_leader_level, "armies[0].leader_level = ", |s: &mut Scenario| s.armies[0].leader_level = 3);
    one!(army_troops_3, "armies[0].troops[3].unit = ", |s: &mut Scenario| s.armies[0].troops[3].unit = 10);
    one!(army_46_1, "armies[0].unknown_46[1] = ", |s: &mut Scenario| s.armies[0].unknown_46[1] = 3);
    one!(army_artifacts_1, "armies[0].artifacts[1] = ", |s: &mut Scenario| s.armies[0].artifacts[1] = 3);
    one!(army_53_4, "armies[0].unknown_53[4] = ", |s: &mut Scenario| s.armies[0].unknown_53[4] = 3);
    one!(army_named, "armies[0].named_character = ", |s: &mut Scenario| s.armies[0].named_character = 2);
    one!(army_behaviour, "armies[0].behaviour = ", |s: &mut Scenario| s.armies[0].behaviour = 2);
    one!(army_patrols, "armies[0].patrols = ", |s: &mut Scenario| s.armies[0].patrols = 3);
    one!(army_radius, "armies[0].patrol_radius = ", |s: &mut Scenario| s.armies[0].patrol_radius = 4);
    one!(army_no_money, "armies[0].no_money = ", |s: &mut Scenario| s.armies[0].no_money = 2);
    one!(army_inactive, "armies[0].inactive = ", |s: &mut Scenario| s.armies[0].inactive = 2);
    one!(army_faction, "armies[0].faction = ", |s: &mut Scenario| s.armies[0].faction = 3);
    one!(army_relations_3, "armies[0].relations[3] = ", |s: &mut Scenario| s.armies[0].relations[3] = -2);
    one!(army_aggression, "armies[0].aggression = ", |s: &mut Scenario| s.armies[0].aggression = -21);
    one!(army_respawn_days, "armies[0].respawn_days = ", |s: &mut Scenario| s.armies[0].respawn_days = 6);
    one!(army_exp_correction, "armies[0].exp_correction = ", |s: &mut Scenario| s.armies[0].exp_correction = 101);
    one!(army_ship, "armies[0].ship = ", |s: &mut Scenario| s.armies[0].ship = 2);
    one!(army_73, "armies[0].unknown_73 = ", |s: &mut Scenario| s.armies[0].unknown_73 = 2);
    one!(army_tc2, "armies[0].tactical_cost_2 = ", |s: &mut Scenario| s.armies[0].tactical_cost_2 = 10);
    one!(army_ignored, "armies[0].ignored_by_ai = ", |s: &mut Scenario| s.armies[0].ignored_by_ai = 2);
    one!(army_hunts, "armies[0].hunts_player_only = ", |s: &mut Scenario| s.armies[0].hunts_player_only = 2);
    one!(army_no_targets, "armies[0].no_random_targets = ", |s: &mut Scenario| s.armies[0].no_random_targets = 2);
    one!(army_socialising, "armies[0].no_socialising = ", |s: &mut Scenario| s.armies[0].no_socialising = 2);
    one!(army_80, "armies[0].unknown_80 = ", |s: &mut Scenario| s.armies[0].unknown_80 = 5);
    one!(army_no_interest, "armies[0].no_building_interest = ", |s: &mut Scenario| s.armies[0].no_building_interest = 2);
    one!(army_garrison_strength, "armies[0].garrison_strength = ", |s: &mut Scenario| s.armies[0].garrison_strength = 51);
    one!(army_respawn_all, "armies[0].respawn_all = ", |s: &mut Scenario| s.armies[0].respawn_all = 2);
    one!(army_spell, "armies[0].spell = ", |s: &mut Scenario| s.armies[0].spell = 3);
    one!(army_target_model, "armies[0].target_model = ", |s: &mut Scenario| s.armies[0].target_model = 2);
    one!(army_86_1, "armies[0].unknown_86[1] = ", |s: &mut Scenario| s.armies[0].unknown_86[1] = 3);
    one!(army_name, "armies[0].name = ", |s: &mut Scenario| s.armies[0].name = "A2".to_string());
    one!(army_leader_name, "armies[0].leader_name = ", |s: &mut Scenario| s.armies[0].leader_name = "L2".to_string());
    one!(army_desc, "armies[0].description = ", |s: &mut Scenario| s.armies[0].description = "D2".to_string());

    one!(point_x, "points[0].x = ", |s: &mut Scenario| s.points[0].x = 2);
    one!(point_y, "points[0].y = ", |s: &mut Scenario| s.points[0].y = 2);
    one!(point_id, "points[0].id = ", |s: &mut Scenario| s.points[0].id = 3);
    one!(point_model, "points[0].model = ", |s: &mut Scenario| s.points[0].model = 9);
    one!(point_serial, "points[0].serial = ", |s: &mut Scenario| s.points[0].serial = 4);
    one!(point_event_slot_2, "points[0].event_slots[2] = ", |s: &mut Scenario| s.points[0].event_slots[2] = 2);
    one!(point_priorities_2, "points[0].priorities[2] = ", |s: &mut Scenario| s.points[0].priorities[2] = 9);
    one!(point_active_duration, "points[0].active_duration = ", |s: &mut Scenario| s.points[0].active_duration = 6);
    one!(point_radius, "points[0].radius = ", |s: &mut Scenario| s.points[0].radius = 25);
    one!(point_event_count, "points[0].event_count = ", |s: &mut Scenario| s.points[0].event_count = 2);
    one!(point_active, "points[0].active = ", |s: &mut Scenario| s.points[0].active = 2);
    one!(point_41_10, "points[0].unknown_41[10] = ", |s: &mut Scenario| s.points[0].unknown_41[10] = 3);

    one!(cond_squad_count, "events[0].conditions.squad_count = ", |s: &mut Scenario| s.events[0].conditions.squad_count = -6);
    one!(cond_army_strength, "events[0].conditions.army_strength = ", |s: &mut Scenario| s.events[0].conditions.army_strength = 101);
    one!(cond_army_inactive, "events[0].conditions.army_inactive = ", |s: &mut Scenario| s.events[0].conditions.army_inactive = 2);
    one!(cond_stats_check, "events[0].conditions.stats_check = ", |s: &mut Scenario| s.events[0].conditions.stats_check = 2);
    one!(cond_level, "events[0].conditions.level = ", |s: &mut Scenario| s.events[0].conditions.level = -4);
    one!(cond_gold, "events[0].conditions.gold = ", |s: &mut Scenario| s.events[0].conditions.gold = -51);
    one!(cond_mana, "events[0].conditions.holiness_mana = ", |s: &mut Scenario| s.events[0].conditions.holiness_mana = 31);
    one!(cond_buildings_check, "events[0].conditions.buildings_check = ", |s: &mut Scenario| s.events[0].conditions.buildings_check = 2);
    one!(cond_buildings_1, "events[0].conditions.buildings[1] = ", |s: &mut Scenario| s.events[0].conditions.buildings[1] = 9);
    one!(cond_buildings_owner_1, "events[0].conditions.buildings_owner[1] = ", |s: &mut Scenario| s.events[0].conditions.buildings_owner[1] = 9);
    one!(cond_units_check, "events[0].conditions.units_check = ", |s: &mut Scenario| s.events[0].conditions.units_check = 2);
    one!(cond_units_1, "events[0].conditions.units[1] = ", |s: &mut Scenario| s.events[0].conditions.units[1] = 9);
    one!(cond_units_named_1, "events[0].conditions.units_named[1] = ", |s: &mut Scenario| s.events[0].conditions.units_named[1] = 4);
    one!(cond_units_owner_1, "events[0].conditions.units_owner[1] = ", |s: &mut Scenario| s.events[0].conditions.units_owner[1] = 4);
    one!(cond_artifacts_check, "events[0].conditions.artifacts_check = ", |s: &mut Scenario| s.events[0].conditions.artifacts_check = 2);
    one!(cond_artifacts_1, "events[0].conditions.artifacts[1] = ", |s: &mut Scenario| s.events[0].conditions.artifacts[1] = 9);
    one!(cond_artifacts_owner_1, "events[0].conditions.artifacts_owner[1] = ", |s: &mut Scenario| s.events[0].conditions.artifacts_owner[1] = 9);
    one!(cond_defeated_check, "events[0].conditions.defeated_check = ", |s: &mut Scenario| s.events[0].conditions.defeated_check = 2);
    one!(cond_defeated_1, "events[0].conditions.defeated_armies[1] = ", |s: &mut Scenario| s.events[0].conditions.defeated_armies[1] = 9);
    one!(cond_happened_yes_check, "events[0].conditions.happened_yes_check = ", |s: &mut Scenario| s.events[0].conditions.happened_yes_check = 2);
    one!(cond_happened_yes_1, "events[0].conditions.happened_yes[1] = ", |s: &mut Scenario| s.events[0].conditions.happened_yes[1] = 9);
    one!(cond_not_happened_check, "events[0].conditions.not_happened_check = ", |s: &mut Scenario| s.events[0].conditions.not_happened_check = 2);
    one!(cond_not_happened_1, "events[0].conditions.not_happened[1] = ", |s: &mut Scenario| s.events[0].conditions.not_happened[1] = 9);
    one!(cond_beaten_check, "events[0].conditions.beaten_check = ", |s: &mut Scenario| s.events[0].conditions.beaten_check = 2);
    one!(cond_beaten_1, "events[0].conditions.beaten_armies[1] = ", |s: &mut Scenario| s.events[0].conditions.beaten_armies[1] = 9);
    one!(cond_happened_no_check, "events[0].conditions.happened_no_check = ", |s: &mut Scenario| s.events[0].conditions.happened_no_check = 2);
    one!(cond_happened_no_1, "events[0].conditions.happened_no[1] = ", |s: &mut Scenario| s.events[0].conditions.happened_no[1] = 9);
    one!(cond_meet_army, "events[0].conditions.meet_army = ", |s: &mut Scenario| s.events[0].conditions.meet_army = 4);
    one!(cond_army_active, "events[0].conditions.army_active = ", |s: &mut Scenario| s.events[0].conditions.army_active = 2);
    one!(cond_confirm, "events[0].conditions.confirm_question = ", |s: &mut Scenario| s.events[0].conditions.confirm_question = 2);
    one!(cond_at_home, "events[0].conditions.army_at_home = ", |s: &mut Scenario| s.events[0].conditions.army_at_home = 2);

    one!(res_patrol_army, "events[0].results.patrol_army = ", |s: &mut Scenario| s.events[0].results.patrol_army = 2);
    one!(res_patrol_delta, "events[0].results.patrol_delta = ", |s: &mut Scenario| s.events[0].results.patrol_delta = -2);
    one!(res_relative_event, "events[0].results.relative_event = ", |s: &mut Scenario| s.events[0].results.relative_event = 3);
    one!(res_relative_delay, "events[0].results.relative_delay_hours = ", |s: &mut Scenario| s.events[0].results.relative_delay_hours = 4);
    one!(res_cast_spell, "events[0].results.cast_spell = ", |s: &mut Scenario| s.events[0].results.cast_spell = 2);
    one!(res_picture, "events[0].results.picture = ", |s: &mut Scenario| s.events[0].results.picture = 201);
    one!(res_experience, "events[0].results.experience = ", |s: &mut Scenario| s.events[0].results.experience = -11);
    one!(res_gold, "events[0].results.gold = ", |s: &mut Scenario| s.events[0].results.gold = -51);
    one!(res_mana, "events[0].results.mana = ", |s: &mut Scenario| s.events[0].results.mana = 21);
    one!(res_spells_learned_1, "events[0].results.spells_learned[1] = ", |s: &mut Scenario| s.events[0].results.spells_learned[1] = 9);
    one!(res_units_add_1, "events[0].results.units_add[1] = ", |s: &mut Scenario| s.events[0].results.units_add[1] = 9);
    one!(res_units_add_named_1, "events[0].results.units_add_named[1] = ", |s: &mut Scenario| s.events[0].results.units_add_named[1] = 9);
    one!(res_units_remove_1, "events[0].results.units_remove[1] = ", |s: &mut Scenario| s.events[0].results.units_remove[1] = 9);
    one!(res_units_remove_named_1, "events[0].results.units_remove_named[1] = ", |s: &mut Scenario| s.events[0].results.units_remove_named[1] = 9);
    one!(res_artifacts_add_1, "events[0].results.artifacts_add[1] = ", |s: &mut Scenario| s.events[0].results.artifacts_add[1] = 9);
    one!(res_artifacts_remove_1, "events[0].results.artifacts_remove[1] = ", |s: &mut Scenario| s.events[0].results.artifacts_remove[1] = 9);
    one!(res_activate_armies_1, "events[0].results.activate_armies[1] = ", |s: &mut Scenario| s.events[0].results.activate_armies[1] = 9);
    one!(res_deactivate_army, "events[0].results.deactivate_army = ", |s: &mut Scenario| s.events[0].results.deactivate_army = 4);
    one!(res_completes_quest, "events[0].results.completes_quest = ", |s: &mut Scenario| s.events[0].results.completes_quest = 5);
    one!(res_delay_hours, "events[0].results.delay_hours = ", |s: &mut Scenario| s.events[0].results.delay_hours = 6);
    one!(res_light_lanterns_1, "events[0].results.light_lanterns[1] = ", |s: &mut Scenario| s.events[0].results.light_lanterns[1] = 9);
    one!(res_removed_to_army, "events[0].results.removed_units_to_army = ", |s: &mut Scenario| s.events[0].results.removed_units_to_army = 6);
    one!(res_new_hero_class, "events[0].results.new_hero_class = ", |s: &mut Scenario| s.events[0].results.new_hero_class = 7);
    one!(res_chained_event, "events[0].results.chained_event = ", |s: &mut Scenario| s.events[0].results.chained_event = 8);
    one!(res_units_from_army, "events[0].results.units_from_army = ", |s: &mut Scenario| s.events[0].results.units_from_army = 9);
    one!(res_move_to_hero, "events[0].results.move_to_hero = ", |s: &mut Scenario| s.events[0].results.move_to_hero = 2);
    one!(res_show_army, "events[0].results.show_army = ", |s: &mut Scenario| s.events[0].results.show_army = 3);
    one!(res_hero_one_hp, "events[0].results.hero_one_hp = ", |s: &mut Scenario| s.events[0].results.hero_one_hp = 2);
    one!(res_start_battle_with, "events[0].results.start_battle_with = ", |s: &mut Scenario| s.events[0].results.start_battle_with = 4);
    one!(res_no_meeting, "events[0].results.no_meeting = ", |s: &mut Scenario| s.events[0].results.no_meeting = 2);
    one!(res_repeat_after_yes, "events[0].results.repeat_after_yes = ", |s: &mut Scenario| s.events[0].results.repeat_after_yes = 2);

    one!(flag_raw, "events[0].flags.raw = ", |s: &mut Scenario| {
        let f = s.events[0].flags.as_mut().unwrap();
        f.raw = "X+Other=bar".to_string();
    });
    one!(flag_set, "events[0].flags.set = ", |s: &mut Scenario| {
        let f = s.events[0].flags.as_mut().unwrap();
        f.set = Some("Other".to_string());
    });
    one!(flag_clear, "events[0].flags.clear = ", |s: &mut Scenario| {
        let f = s.events[0].flags.as_mut().unwrap();
        f.clear = Some("Other".to_string());
    });
    one!(flag_req_set, "events[0].flags.require_set = ", |s: &mut Scenario| {
        let f = s.events[0].flags.as_mut().unwrap();
        f.require_set = Some("Other".to_string());
    });
    one!(flag_req_unset, "events[0].flags.require_unset = ", |s: &mut Scenario| {
        let f = s.events[0].flags.as_mut().unwrap();
        f.require_unset = Some("Other".to_string());
    });

    one!(event_group_colour, "events[0].group_colour = ", |s: &mut Scenario| s.events[0].group_colour = 3);
    one!(event_kind, "events[0].kind = ", |s: &mut Scenario| s.events[0].kind = 4);
    one!(event_start_time, "events[0].start_time = ", |s: &mut Scenario| s.events[0].start_time = 1001);
    one!(event_repeat, "events[0].repeat = ", |s: &mut Scenario| s.events[0].repeat = 1441);
    one!(event_duration, "events[0].duration = ", |s: &mut Scenario| s.events[0].duration = 3601);
    one!(event_archetype, "events[0].archetype = ", |s: &mut Scenario| s.events[0].archetype = 3);
    one!(event_subordinate, "events[0].subordinate = ", |s: &mut Scenario| s.events[0].subordinate = 2);
    one!(event_once, "events[0].once = ", |s: &mut Scenario| s.events[0].once = 2);
    one!(event_23_1, "events[0].unknown_23[1] = ", |s: &mut Scenario| s.events[0].unknown_23[1] = 9);
    one!(event_27_0, "events[0].unknown_27[0] = ", |s: &mut Scenario| s.events[0].unknown_27[0] = 9);
    one!(event_87_1, "events[0].unknown_87[1] = ", |s: &mut Scenario| s.events[0].unknown_87[1] = 9);
    one!(event_91_0, "events[0].unknown_91[0] = ", |s: &mut Scenario| s.events[0].unknown_91[0] = 9);
    one!(event_generate, "events[0].generate_battle_army = ", |s: &mut Scenario| s.events[0].generate_battle_army = 2);
    one!(event_151_1, "events[0].unknown_151[1] = ", |s: &mut Scenario| s.events[0].unknown_151[1] = 9);
    one!(event_165_1, "events[0].unknown_165[1] = ", |s: &mut Scenario| s.events[0].unknown_165[1] = 9);
    one!(event_title, "events[0].title = ", |s: &mut Scenario| s.events[0].title = "T+Other".to_string());
    one!(event_question, "events[0].question = ", |s: &mut Scenario| s.events[0].question = "Q2".to_string());
    one!(event_message, "events[0].message = ", |s: &mut Scenario| s.events[0].message = "M2".to_string());

    one!(named_unit, "named_characters[0].unit = ", |s: &mut Scenario| s.named_characters[0].unit = 75);
    one!(named_name, "named_characters[0].name = ", |s: &mut Scenario| s.named_characters[0].name = "Hero2".to_string());

    one!(sc_title, "title = ", |s: &mut Scenario| s.title = "Title2".to_string());
    one!(sc_desc, "description = ", |s: &mut Scenario| s.description = "Desc2".to_string());
    one!(sc_campaign, "campaign_name = ", |s: &mut Scenario| s.campaign_name = "Camp2".to_string());
    one!(sc_next_map, "next_map = ", |s: &mut Scenario| s.next_map = "next2.DTm".to_string());

    #[test]
    fn scenario_terrain_changes() {
        let orig = base();
        let mut changed = base();
        changed.terrain[0] = 6;
        let lines = diff(&orig, &changed, &[]);
        assert_eq!(lines.len(), 1, "diff lines: {lines:?}");
        assert!(lines[0].starts_with("terrain: "));
    }

    #[test]
    fn scenario_picture_changes() {
        let orig = base();
        let mut changed = base();
        changed.scenario_picture = Some(vec![1, 2, 4]);
        let lines = diff(&orig, &changed, &[]);
        assert_eq!(lines.len(), 1, "diff lines: {lines:?}");
        assert!(lines[0].starts_with("scenario_picture: "));
    }

    #[test]
    fn objects_extra_element_reports_added_lines() {
        let orig = base();
        let mut changed = base();
        changed.objects.push(MapObject { x: 5, y: 5, sprite: 1, class: 1 });
        let lines = diff(&orig, &changed, &[]);
        assert!(lines.iter().any(|l| l.starts_with("objects[1].x: ")), "lines: {lines:?}");
        assert!(lines.iter().all(|l| l.contains("-> <absent>") || l.contains("<absent> ->")));
    }

    #[test]
    fn diff_skip_ignores_events_change() {
        let orig = base();
        let mut changed = base();
        changed.events[0].title = "T+Other".to_string();
        let lines = diff(&orig, &changed, &["events"]);
        assert!(lines.is_empty(), "lines: {lines:?}");
    }

    #[test]
    fn dump_first_lines_shape() {
        let lines = dump(&base());
        assert_eq!(lines[0], "header.width = 100");
        assert_eq!(lines[1], "header.height = 50");
        assert_eq!(lines[2], "header.generator_seed = 42");
    }
}
