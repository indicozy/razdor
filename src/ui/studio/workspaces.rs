//! Razdor Studio's Map workspace (rzpack slice 2): one workspace, its own dock layout
//! (egui_dock, saved per user in the settings) and its default, built for the window's width.
//! The drawer (Problems, Output) is not a dock: it is the frame's bottom panel (`mod.rs`).

use egui_dock::{DockState, NodeIndex};
use razdor::i18n::n_;
use egui_phosphor::regular as ic;

use super::theme;
use super::Tab;

/// The width the layouts are first made at, before the window's width is known (points).
pub const NOMINAL_W: f32 = 1280.0;
/// The layout's version: a change of the Map layout resets the layouts an earlier version saved.
const MAP_LAYOUT: &str = "rzpack-map-3";
/// The layout's version: a change of the Story layout resets the layouts an earlier version saved.
const STORY_LAYOUT: &str = "rzpack-story-1";
/// The width of the Story's trigger list at the left (points).
const STORY_LIST_W: f32 = 200.0;
/// The width of the Story's right column (points).
const STORY_RIGHT_W: f32 = 300.0;

/// The workspaces of the studio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsKind {
    Map,
    Story,
}

impl WsKind {
    /// The workspaces in the switcher's order.
    pub const ALL: [WsKind; 2] = [WsKind::Map, WsKind::Story];

    /// The index into the screen's array of docks.
    pub fn index(self) -> usize {
        self as usize
    }

    /// The key the layout is saved under (also the dock's id).
    pub fn key(self) -> &'static str {
        match self {
            WsKind::Map => MAP_LAYOUT,
            WsKind::Story => STORY_LAYOUT,
        }
    }

    /// The command that switches to this workspace.
    pub fn command(self) -> &'static str {
        match self {
            WsKind::Map => "ws-map",
            WsKind::Story => "ws-story",
        }
    }

    /// The workspace of a switcher command, if the id is one.
    pub fn of_command(id: &str) -> Option<WsKind> {
        WsKind::ALL.into_iter().find(|k| k.command() == id)
    }

    /// The English name (the catalogue key).
    pub fn name(self) -> &'static str {
        match self {
            WsKind::Map => n_("Map workspace"),
            WsKind::Story => n_("Story workspace"),
        }
    }

    /// The Phosphor icon of the switcher's button.
    pub fn icon(self) -> &'static str {
        match self {
            WsKind::Map => ic::MAP_TRIFOLD,
            WsKind::Story => ic::BOOK_OPEN,
        }
    }
}

/// The drawer's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawer {
    Problems,
    Output,
}

impl Drawer {
    pub const ALL: [Drawer; 2] = [Drawer::Problems, Drawer::Output];

    pub fn name(self) -> &'static str {
        match self {
            Drawer::Problems => n_("Problems"),
            Drawer::Output => n_("Output"),
        }
    }
}

/// The share of the first node when a node of `of` points is split into `px` points and the rest:
/// egui_dock's fraction (clamped so that neither side vanishes).
pub fn share(px: f32, of: f32) -> f32 {
    if of <= 1.0 {
        return 0.5;
    }
    (px / of).clamp(0.05, 0.95)
}

/// The default layout of the Map workspace for a window `width` points wide. `side` puts the Script beside
/// the Map's map.
pub fn default_dock(kind: WsKind, width: f32, side: bool) -> DockState<Tab> {
    let w = if width > 1.0 { width } else { NOMINAL_W };
    match kind {
        WsKind::Map => {
            // The palette column at the left; the canvas; the file tree, minimap and layers on the right.
            let dock_w = (w - theme::TOOL_W).max(1.0);
            let mut dock = DockState::new(vec![Tab::Map]);
            let tree = dock.main_surface_mut();
            let [centre, tray] = tree.split_right(NodeIndex::root(), share(dock_w - theme::RIGHT_W, dock_w), vec![Tab::Inspector, Tab::Layers, Tab::Minimap]);
            let _ = tree.split_above(tray, 0.45, vec![Tab::FileSystem]);
            let [centre, _palette] = tree.split_left(centre, share(theme::PALETTE_W, dock_w - theme::RIGHT_W), vec![Tab::Palette, Tab::Stamps]);
            if side {
                let _ = tree.split_right(centre, 0.5, vec![Tab::Script]);
            }
            dock
        }
        WsKind::Story => {
            // The trigger list at the left; the trigger form in the centre, the variables under it; the
            // dialogs and the inspector in the right column.
            let mut dock = DockState::new(vec![Tab::TriggerForm]);
            let tree = dock.main_surface_mut();
            let [centre, _list] = tree.split_left(NodeIndex::root(), share(STORY_LIST_W, w), vec![Tab::Triggers]);
            let [centre, _right] = tree.split_right(centre, share(w - STORY_LIST_W - STORY_RIGHT_W, w - STORY_LIST_W), vec![Tab::Dialogs, Tab::Map, Tab::Inspector]);
            let _ = tree.split_below(centre, 0.72, vec![Tab::Variables]);
            dock
        }
    }
}

/// A layout as the settings keep it: egui_dock's laid-out rectangles (`rect`, `viewport`) are not part of
/// it. The next frame lays the tabs out again, so they are written as zeros; a layout not drawn yet has
/// infinite rectangles, which JSON cannot hold, so they are zeros from the start. Two layouts that are
/// arranged the same give the same text.
pub fn to_json(dock: &DockState<Tab>) -> Option<String> {
    let mut v = serde_json::to_value(dock).ok()?;
    tidy(&mut v);
    serde_json::to_string(&v).ok()
}

fn tidy(v: &mut serde_json::Value) {
    use serde_json::{json, Value};
    match v {
        Value::Object(map) => {
            for (key, val) in map.iter_mut() {
                if key == "rect" || key == "viewport" {
                    *val = json!({ "min": { "x": 0.0, "y": 0.0 }, "max": { "x": 0.0, "y": 0.0 } });
                } else {
                    tidy(val);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(tidy),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(dock: &DockState<Tab>) -> Vec<Tab> {
        dock.iter_all_tabs().map(|(_, t)| *t).collect()
    }

    #[test]
    fn the_map_workspace_has_the_canvas_and_its_own_tabs() {
        for width in [1280.0, 1920.0] {
            let t = tabs(&default_dock(WsKind::Map, width, false));
            for tab in [Tab::Map, Tab::Palette, Tab::Stamps, Tab::Minimap, Tab::Layers, Tab::Inspector, Tab::FileSystem] {
                assert!(t.contains(&tab), "{tab:?} at {width}");
            }
        }
    }

    #[test]
    fn the_side_option_puts_the_script_beside_the_map() {
        assert!(!tabs(&default_dock(WsKind::Map, 1280.0, false)).contains(&Tab::Script));
        assert!(tabs(&default_dock(WsKind::Map, 1280.0, true)).contains(&Tab::Script));
    }

    #[test]
    fn a_saved_layout_round_trips_with_its_stable_tab_keys() {
        let dock = default_dock(WsKind::Map, 1920.0, false);
        let json = to_json(&dock).expect("the layout is JSON");
        let back: DockState<Tab> = serde_json::from_str(&json).expect("and reads back");
        assert_eq!(to_json(&back).as_deref(), Some(json.as_str()), "a saved layout is the same text again");
        assert_eq!(tabs(&back), tabs(&dock));
        assert!(json.contains("palette"), "{json}");
    }

    #[test]
    fn the_map_layout_is_keyed_by_its_version() {
        assert_eq!(WsKind::Map.key(), "rzpack-map-3", "a change of the Map layout bumps the key, so saved layouts reset");
    }

    #[test]
    fn the_workspace_keys_and_commands_are_fixed() {
        assert_eq!(WsKind::of_command("ws-map"), Some(WsKind::Map));
        assert_eq!(WsKind::Map.index(), 0);
    }

    #[test]
    fn share_clamps_and_handles_a_tiny_node() {
        assert!((share(380.0, 1280.0) - 0.296875).abs() < 1e-6);
        assert_eq!(share(2000.0, 1000.0), 0.95);
        assert_eq!(share(10.0, 0.5), 0.5);
    }
}
