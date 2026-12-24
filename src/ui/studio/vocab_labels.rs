//! Player-facing labels for the «Сюжет» trigger vocabulary: the kinds of a trigger's event, its
//! conditions and its actions, and the names of their arguments. The ids stay the file's words;
//! the screen shows these labels, with the id in the hover text. An id or key with no label
//! falls back to itself.

use razdor::i18n::tr;
use razdor::studio::story::Section;

/// The label of a kind (an event, a condition or an action) of the given section.
pub fn kind_label(section: Section, id: &str) -> String {
    let label = match (section, id) {
        (Section::Event, "game_start") => tr("Game starts"),
        (Section::Event, "day_start") => tr("A new day starts"),
        (Section::Event, "week_start") => tr("A new week starts"),
        (Section::Event, "new_moon") => tr("New moon"),
        (Section::Event, "hero_enters") => tr("Hero enters a place"),
        (Section::Event, "hero_enters_building") => tr("Hero enters a building"),
        (Section::Event, "army_defeated") => tr("Army is defeated"),
        (Section::Event, "building_captured") => tr("Building is captured"),
        (Section::Event, "building_lost") => tr("Building is lost"),
        (Section::Event, "sim_victory") => tr("Simulated victory"),
        (Section::Event, "dialog_choice") => tr("Player picks a dialog choice"),
        (Section::Event, "var_changed") => tr("A variable changes"),
        (Section::Event, "army_arrives") => tr("Army arrives"),
        (Section::Event, "hero_meets_army") => tr("Hero meets an army"),
        (Section::Event, "battle_round") => tr("Battle reaches a round"),
        (Section::Cond, "var") => tr("Variable check"),
        (Section::Cond, "random") => tr("Random chance"),
        (Section::Cond, "hero_at") => tr("Hero is at a place"),
        (Section::Cond, "army_at") => tr("Army is at a place"),
        (Section::Cond, "has_named_unit") => tr("Has a named unit"),
        (Section::Cond, "has_item") => tr("Has an item"),
        (Section::Cond, "gold") => tr("Gold check"),
        (Section::Cond, "army_alive") => tr("Army is alive"),
        (Section::Cond, "building_owner") => tr("Building's owner"),
        (Section::Cond, "has_spell") => tr("Has a spell"),
        (Section::Action, "set") => tr("Set a variable"),
        (Section::Action, "add") => tr("Add to a variable"),
        (Section::Action, "random_var") => tr("Random value into a variable"),
        (Section::Action, "dialog") => tr("Open a dialog"),
        (Section::Action, "give_gold") => tr("Give gold"),
        (Section::Action, "give_item") => tr("Give an item"),
        (Section::Action, "give_unit") => tr("Give a unit"),
        (Section::Action, "give_xp") => tr("Give experience"),
        (Section::Action, "spawn_army") => tr("Spawn an army"),
        (Section::Action, "remove_army") => tr("Remove an army"),
        (Section::Action, "start_battle") => tr("Start a battle"),
        (Section::Action, "teleport_hero") => tr("Teleport the hero"),
        (Section::Action, "teleport_army") => tr("Teleport an army"),
        (Section::Action, "set_faction") => tr("Change faction"),
        (Section::Action, "set_relation") => tr("Set relation"),
        (Section::Action, "add_units") => tr("Add units"),
        (Section::Action, "cast_on_army") => tr("Cast a spell on an army"),
        (Section::Action, "remove_spells") => tr("Remove spells"),
        (Section::Action, "remove_spell_from_book") => tr("Remove a spell from the book"),
        (Section::Action, "victory") => tr("Victory"),
        (Section::Action, "defeat") => tr("Defeat"),
        (Section::Action, "army_goal") => tr("Army goal"),
        (Section::Action, "army_speed") => tr("Army speed"),
        (Section::Action, "hero_figure") => tr("Hero's figure"),
        (Section::Action, "army_figure") => tr("Army's figure"),
        (Section::Action, "remove_unit") => tr("Remove a unit"),
        (Section::Action, "travel") => tr("Travel to a map"),
        (Section::Action, "ending") => tr("Ending"),
        (Section::Action, "quest") => tr("Add a quest"),
        (Section::Action, "complete_quest") => tr("Complete a quest"),
        (Section::Action, "restore_army") => tr("Restore an army"),
        (Section::Action, "arrange_army") => tr("Line up an army"),
        (Section::Action, "music") => tr("Change the music"),
        (Section::Action, "call_off_battle") => tr("Call off the battle"),
        (Section::Action, "wait_hours") => tr("Wait for hours"),
        (Section::Action, "reveal") => tr("Reveal a place"),
        _ => return id.to_string(),
    };
    label.to_string()
}

/// The label of an argument of a kind, by the argument's key.
pub fn arg_label(key: &str) -> String {
    let label = match key {
        "value" => tr("Value"),
        "op" => tr("Comparison"),
        "at" => tr("Place"),
        "faction" => tr("Faction"),
        "to" => tr("To"),
        "of" => tr("Of kind"),
        "in" => tr("Held by"),
        "unit" => tr("Unit"),
        "named" => tr("Named unit"),
        "all" => tr("All"),
        "building" => tr("Building"),
        "army" => tr("Army"),
        "min" => tr("Minimum"),
        "max" => tr("Maximum"),
        "minutes" => tr("Minutes"),
        "permanent" => tr("Permanent"),
        "towards" => tr("Towards"),
        "troops" => tr("Troops"),
        "model" => tr("Model"),
        "choice" => tr("Choice"),
        "garrison" => tr("Garrison"),
        "percent" => tr("Percent"),
        "round" => tr("Round"),
        "radius" => tr("Radius"),
        "go_to" => tr("Go to"),
        "go_to_building" => tr("Go to a building"),
        "follow" => tr("Follow"),
        "patrol" => tr("Patrol"),
        "attack" => tr("Attack"),
        "clear" => tr("Clear the goal"),
        "next" => tr("Next map"),
        "var" => tr("Variable"),
        "title" => tr("Title"),
        "text" => tr("Text"),
        "rules" => tr("Rules"),
        "dialog" => tr("Dialog"),
        "none" => tr("none"),
        _ => return key.to_string(),
    };
    label.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use razdor::studio::story::spec;

    #[test]
    fn every_kind_has_a_label() {
        for section in [Section::Event, Section::Cond, Section::Action] {
            for id in section.kinds() {
                assert_ne!(kind_label(section, id), *id, "no label for {id}");
            }
        }
    }

    #[test]
    fn every_arg_has_a_label() {
        for section in [Section::Event, Section::Cond, Section::Action] {
            for id in section.kinds() {
                let Some(kind) = spec(section, id) else { continue };
                for arg in kind.args {
                    assert_ne!(arg_label(arg.key), arg.key, "no label for {}", arg.key);
                }
            }
        }
    }
}
