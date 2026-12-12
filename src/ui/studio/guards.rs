//! Guards for the Studio's egui frames on Android (Razdor's guards, backlogs 1730 and 1731).

use egui_dock::{DockState, Node, NodeIndex, SurfaceIndex, TabIndex};
use egui_macroquad::egui;

/// The narrowest a dock leaf may be: below twice this the docks are not drawn (a narrow phone).
const MIN_LEAF_W: f32 = 160.0;

/// The split fractions the docks are held to: no leaf is squeezed to nothing.
const FRACTION_MIN: f32 = 0.1;
const FRACTION_MAX: f32 = 0.9;

/// Takes the link clicks out of the frame's output and opens them through the app's own opener.
/// egui's hyperlinks reach `webbrowser`, which panics on Android ("android context was not
/// initialized"), so the URLs are not left for egui to open. Razdor's guard, backlog 1730.
pub(super) fn open_links(ctx: &egui::Context) {
    let urls: Vec<String> = ctx.output_mut(|o| {
        let mut urls = Vec::new();
        o.commands.retain(|command| match command {
            egui::OutputCommand::OpenUrl(open) => {
                urls.push(open.url.clone());
                false
            }
            _ => true,
        });
        urls
    });
    for url in urls {
        crate::ui::main_menu::open_link(&url);
    }
}

/// True when the window is too narrow for the docks: a leaf would have no width, and egui_dock
/// asserts on that (its tab bar, backlog 1731). The solo Map dock is drawn instead.
pub(super) fn too_narrow(ctx: &egui::Context) -> bool {
    ctx.available_rect().width() < 2.0 * MIN_LEAF_W
}

/// A split's fraction held to [FRACTION_MIN, FRACTION_MAX]; NaN becomes the middle.
fn clamp_fraction(fraction: f32) -> f32 {
    if fraction.is_nan() {
        0.5
    } else {
        fraction.clamp(FRACTION_MIN, FRACTION_MAX)
    }
}

/// Holds every split of the dock to a usable fraction before it is drawn, so no leaf has zero
/// width (egui_dock's tab-bar assert, backlog 1731). A saved layout may hold any fraction.
pub(super) fn clamp_splits<Tab>(dock: &mut DockState<Tab>) {
    for surface in dock.iter_surfaces_mut() {
        for node in surface.iter_nodes_mut() {
            if let Node::Horizontal { fraction, .. } | Node::Vertical { fraction, .. } = node {
                *fraction = clamp_fraction(*fraction);
            }
        }
    }
}

/// The index, among all tabs in iteration order, of the active tab of the focused leaf.
fn focused_tab_position<Tab>(dock: &DockState<Tab>) -> Option<usize> {
    let (surface, node) = dock.focused_leaf()?;
    let active = match &dock[surface][node] {
        Node::Leaf { active, .. } => active.0,
        _ => return None,
    };
    let mut within = 0;
    let mut last: Option<(SurfaceIndex, NodeIndex)> = None;
    for (position, ((s, n), _)) in dock.iter_all_tabs().enumerate() {
        if last != Some((s, n)) {
            last = Some((s, n));
            within = 0;
        }
        if (s, n) == (surface, node) && within == active {
            return Some(position);
        }
        within += 1;
    }
    None
}

/// A one-leaf layout holding every tab of `dock` in its order, with the focused tab active. It is
/// drawn on a narrow window (backlog 1731) so no workspace hides its tabs behind the Map alone.
/// The saved layout is not touched.
pub(super) fn narrow_layout<Tab: Clone>(dock: &DockState<Tab>) -> DockState<Tab> {
    let tabs: Vec<Tab> = dock.iter_all_tabs().map(|(_, tab)| tab.clone()).collect();
    let focused = focused_tab_position(dock);
    let mut narrow = DockState::new(tabs);
    if let Some(position) = focused {
        narrow.set_active_tab((SurfaceIndex::main(), NodeIndex::root(), TabIndex(position)));
        narrow.set_focused_node_and_surface((SurfaceIndex::main(), NodeIndex::root()));
    }
    narrow
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractions_are_held_to_the_range() {
        assert_eq!(clamp_fraction(0.0), FRACTION_MIN);
        assert_eq!(clamp_fraction(-3.0), FRACTION_MIN);
        assert_eq!(clamp_fraction(1.0), FRACTION_MAX);
        assert_eq!(clamp_fraction(7.5), FRACTION_MAX);
        assert_eq!(clamp_fraction(0.25), 0.25);
        assert_eq!(clamp_fraction(f32::NAN), 0.5);
    }

    #[test]
    fn splits_of_a_dock_are_clamped() {
        use egui_dock::NodeIndex;
        let mut dock = DockState::new(vec!["a", "b"]);
        dock.main_surface_mut().split_right(NodeIndex::root(), 0.5, vec!["c"]);
        dock.main_surface_mut().split_below(NodeIndex::root(), 0.5, vec!["d"]);
        for node in dock.main_surface_mut().iter_mut() {
            if let Node::Horizontal { fraction, .. } | Node::Vertical { fraction, .. } = node {
                *fraction = 0.0;
            }
        }
        clamp_splits(&mut dock);
        let mut seen = 0;
        for node in dock.main_surface().iter() {
            if let Node::Horizontal { fraction, .. } | Node::Vertical { fraction, .. } = node {
                assert_eq!(*fraction, FRACTION_MIN);
                seen += 1;
            }
        }
        assert!(seen >= 2);
    }

    #[test]
    fn narrow_layout_keeps_every_tab_in_one_leaf() {
        use egui_dock::NodeIndex;
        let mut dock = DockState::new(vec!["a", "b"]);
        dock.main_surface_mut().split_right(NodeIndex::root(), 0.5, vec!["c", "d"]);
        let narrow = narrow_layout(&dock);
        let tabs: Vec<&str> = narrow.iter_all_tabs().map(|(_, tab)| *tab).collect();
        assert_eq!(tabs, vec!["a", "b", "c", "d"]);
        assert_eq!(narrow.iter_all_tabs().count(), 4);
        assert_eq!(narrow.main_surface().iter().count(), 1);
        // The saved layout keeps its splits.
        assert!(dock.main_surface().iter().count() > 1);
    }

    #[test]
    fn narrow_layout_activates_the_focused_tab() {
        use egui_dock::NodeIndex;
        let mut dock = DockState::new(vec!["a", "b", "c"]);
        dock.set_focused_node_and_surface((SurfaceIndex::main(), NodeIndex::root()));
        dock.set_active_tab((SurfaceIndex::main(), NodeIndex::root(), TabIndex(2)));
        let mut narrow = narrow_layout(&dock);
        assert_eq!(narrow.find_active_focused().map(|(_, tab)| *tab), Some("c"));
    }
}
