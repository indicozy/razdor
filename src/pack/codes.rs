//! Stable codes of package diagnostics. A code never changes meaning once shipped: an agent or a
//! script may match on it. `razdor-pack explain <CODE>` prints the entry from here.

/// One diagnostic code: its id, a short title and a plain explanation of the problem and its fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Code {
    /// `T` triggers, `D` dialogs, `V` variables, `M` maps, `P` package files; then three digits.
    pub id: &'static str,
    pub title: &'static str,
    pub explain: &'static str,
}

/// Every code, in id order.
pub const CODES: &[Code] = &[
    Code {
        id: "D001",
        title: "dialog choice jumps to an unknown node",
        explain: "A choice in a dialog names a node that the dialog does not have, so the\n\
                  player would be sent nowhere.\n\
                  Fix: spell the node id as it is written in the dialog, or add that node.\n\
                  Example: choice = { text = \"Leave\", goto = \"bye\" } needs a node named bye.",
    },
    Code {
        id: "D002",
        title: "more than 5 dialog choices",
        explain: "A dialog node offers more than 5 choices. The original game's window has room for 5,\n\
                  and the rest would not be shown.\n\
                  Fix: move some choices to a follow-up node, or merge similar ones.",
    },
    Code {
        id: "D003",
        title: "more than 2 dialog choices",
        explain: "A dialog has more than 2 choices (a warning). The game's dialog window shows at most two\n\
                  choices, and a list window for more does not exist yet.\n\
                  Fix: keep two choices, or split the dialog into several dialogs.",
    },
    Code {
        id: "D004",
        title: "dialog picture path is not inside the package",
        explain: "The picture of a dialog (`picture = \"…\"`) is an absolute path, or it goes up with `..`,\n\
                  so it does not name a file in the package.\n\
                  Fix: write a relative path under the package, such as picture = \"pictures/gate.png\".",
    },
    Code {
        id: "D005",
        title: "dialog picture file is missing",
        explain: "The picture named by a dialog's `picture` is not in the package.\n\
                  Fix: add the PNG file at that path, or correct the name in the dialog.",
    },
    Code {
        id: "D006",
        title: "dialog picture is not a PNG",
        explain: "The file named by a dialog's `picture` cannot be read as a PNG picture.\n\
                  Fix: save the picture as a PNG file and give its path in the dialog.",
    },
    Code {
        id: "D007",
        title: "dialog picture is too large",
        explain: "The dialog's picture is wider than 640 pixels or taller than 480 pixels, the size of\n\
                  the original game's event picture.\n\
                  Fix: scale the picture down to at most 640 by 480 pixels.",
    },
    Code {
        id: "D008",
        title: "scene dialog has no picture",
        explain: "A dialog with `scene = true` is shown as its picture in full, so it needs a `picture`.\n\
                  Fix: give the dialog a picture, or drop `scene`.",
    },
    Code {
        id: "M001",
        title: "map entry is outside the map",
        explain: "A map entry (a unit, a building or a start point) has coordinates outside the map's\n\
                  width and height.\n\
                  Fix: move the entry inside the map. Coordinates start at 0 in the top left corner.",
    },
    Code {
        id: "M002",
        title: "buildings overlap",
        explain: "Two buildings cover the same tiles, so one of them cannot be placed.\n\
                  Fix: move one of the buildings, or shrink its footprint.",
    },
    Code {
        id: "M003",
        title: "map music is not a file in the package",
        explain: "The map's `music` is not a path under `music/` that is in the package.\n\
                  Fix: put the Ogg file under music/ and give its path, such as music/theme.ogg.",
    },
    Code {
        id: "M004",
        title: "map music is not an Ogg file",
        explain: "The map's `music` file does not start with the Ogg header (OggS).\n\
                  Fix: save the music as an Ogg Vorbis file.",
    },
    Code {
        id: "M005",
        title: "map picture is not a usable PNG",
        explain: "The `picture` of a map's [[picture]] is not a path inside the package, is not there, is not a\n\
                  PNG, or is wider or taller than 256 pixels.\n\
                  Fix: put a PNG of at most 256 by 256 pixels in the package and give its path.",
    },
    Code {
        id: "M006",
        title: "map picture's flag is not declared",
        explain: "The `if_true` or `if_false` of a map's [[picture]] is not a true/false variable of the story.\n\
                  Fix: declare it in a [vars] table with the value true or false, or fix the name.",
    },
    Code {
        id: "M007",
        title: "map look or picture light is out of range",
        explain: "A value of a map's `[look]` or `[[look.at]]` is out of range: `hour` is from 0 to 24, `snow` from 0 to 1.\n\
                  A [[picture]]'s `light` is from 0 to 8 cells.\n\
                  Fix: write a value in that range.",
    },
    Code {
        id: "M008",
        title: "map look's flag is not declared",
        explain: "The `if_true` or `if_false` of a map's [[look.at]] is not a true/false variable of the story.\n\
                  Fix: declare it in a [vars] table with the value true or false, or fix the name.",
    },
    Code {
        id: "P001",
        title: "TOML syntax error",
        explain: "A file is not valid TOML, so Razdor cannot read it. The line in the message is where\n\
                  the parser stopped; the real mistake is often just before it.\n\
                  Common causes: a missing quote, a missing \"]\" in a table name, or two keys\n\
                  with the same name in one table.",
    },
    Code {
        id: "T001",
        title: "unknown trigger event",
        explain: "A trigger's `when` names an event that Razdor does not have.\n\
                  Fix: use an event from `razdor-pack schema`, or check the spelling.\n\
                  Example: when = \"on_turn_start\" (not \"turn_start\").",
    },
    Code {
        id: "T002",
        title: "unknown trigger condition",
        explain: "A condition in a trigger's `if` list is not one of the known conditions.\n\
                  Fix: use a condition from `razdor-pack schema`, or check the spelling.",
    },
    Code {
        id: "T003",
        title: "unknown trigger action",
        explain: "An action in a trigger's `then` list is not one of the known actions.\n\
                  Fix: use an action from `razdor-pack schema`, or check the spelling.",
    },
    Code {
        id: "T004",
        title: "unknown name in a trigger",
        explain: "A trigger refers to a unit, item, army, building or text key that the package or the\n\
                  install does not define.\n\
                  Fix: use the id of an existing entry. Install names are written as dt:<name>,\n\
                  for example unit = \"dt:knight\".",
    },
    Code {
        id: "T005",
        title: "action not supported yet",
        explain: "This action (victory_to, travel, end_campaign, hero_figure or army_figure) is not\n\
                  supported yet in Razdor packages, and neither is start_battle with `rules = \"lua:…\"`\n\
                  (a field battle). start_battle with `rules = \"dt\"` is supported: a DT battle with\n\
                  that army. The package cannot use the rest.\n\
                  Fix: remove the action, or replace it with one that is supported (see\n\
                  `razdor-pack schema`).",
    },
    Code {
        id: "T006",
        title: "army action before call_off_battle",
        explain: "A trigger's or a dialog choice's `then` list has an action on an army (army_goal, army_speed,\n\
                  army_figure, remove_army, start_battle) before `call_off_battle`. A call-off puts the armies back\n\
                  as the battle began, so that action is undone (a warning).\n\
                  Fix: move `call_off_battle` above the army action, or put the army action after it.",
    },
    Code {
        id: "V001",
        title: "unknown variable",
        explain: "A trigger or dialog reads or sets a variable that no file declares.\n\
                  Fix: declare the variable in the package's variables file, or fix its name.\n\
                  Example: [variables] gold = 0 declares gold.",
    },
    Code {
        id: "V002",
        title: "variable used with the wrong kind",
        explain: "A variable is used as the wrong kind of value, for example a number is compared\n\
                  with a text, or a flag is increased.\n\
                  Fix: use the variable as its declared kind, or change its declaration.",
    },
];

/// The code with this id, if there is one.
pub fn find(id: &str) -> Option<&'static Code> {
    CODES.iter().find(|code| code.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for code in CODES {
            assert!(seen.insert(code.id), "duplicate code {}", code.id);
            let b = code.id.as_bytes();
            assert_eq!(b.len(), 4, "{} is not 4 characters", code.id);
            assert!(b[0].is_ascii_uppercase(), "{} does not start with a letter", code.id);
            assert!(b[1..].iter().all(u8::is_ascii_digit), "{} does not end in three digits", code.id);
        }
    }

    #[test]
    fn every_code_has_a_title_and_an_explanation() {
        for code in CODES {
            assert!(!code.title.is_empty() && !code.explain.is_empty(), "{} is empty", code.id);
        }
    }

    #[test]
    fn find_returns_the_code() {
        assert_eq!(find("T005").map(|c| c.id), Some("T005"));
        assert!(find("X999").is_none());
    }
}
