//! The Story workspace's tabs (S5.1 shell): the shown map's triggers and dialogs and variables, read from
//! the package through `razdor::studio::story_graph`, and the DT events of the map (read only). The
//! trigger form, the dialogs and the variables only show what is there; editing comes in S5.2 and later.

use egui_macroquad::egui;
use egui::Ui;
use egui_phosphor::regular as ic;
use razdor::i18n::tr;
use razdor::studio::story_graph::{self, Kind, Story};

use super::inspector_kit as kit;

impl super::Viewer<'_> {
    /// The shown map's story, if a package and a map are shown.
    fn story(&self) -> Option<Story> {
        let pkg = self.pkg.as_deref()?;
        let map = self.maps.map.as_deref()?;
        Some(story_graph::build(pkg, map))
    }

    /// The trigger list: the map's triggers (a click selects one), the disabled creating buttons, and the
    /// map's DT events below, read only.
    pub(super) fn story_triggers(&mut self, ui: &mut Ui) {
        let Some(story) = self.story() else {
            kit::note(ui, tr("Open a map to see its triggers."));
            return;
        };
        let _ = kit::header(ui, ic::FLAG, tr("Triggers"), &story.map);
        ui.horizontal(|ui| {
            let _ = ui.add_enabled(false, egui::Button::new(format!("+ {}", tr("New trigger")))).on_disabled_hover_text(tr("Coming soon"));
            let _ = ui.add_enabled(false, egui::Button::new(tr("From template"))).on_disabled_hover_text(tr("Coming soon"));
        });
        let query = kit::search_with(ui, "studio-story-trigger-search", tr("Search")).to_lowercase();
        for node in story.nodes.iter().filter(|n| n.kind == Kind::Trigger && n.name.to_lowercase().contains(&query)) {
            let selected = self.selected_trigger.as_deref() == Some(node.id.as_str());
            ui.horizontal(|ui| {
                if ui.selectable_label(selected, &node.name).clicked() {
                    *self.selected_trigger = Some(node.id.clone());
                }
                ui.label(egui::RichText::new(&node.detail).small());
            });
        }
        ui.separator();
        ui.label(egui::RichText::new(tr("From the DT map · read only")).small());
        if let Some(events) = self.pkg.as_deref().and_then(|p| self.maps.map.as_deref().and_then(|m| p.maps.get(m))).and_then(|e| e.events.as_ref()) {
            for (i, _) in events.event.iter().enumerate() {
                ui.label(format!("#{} {}", i + 1, tr("DT event")));
            }
        }
    }

    /// The selected trigger's form (its when, if and then come in S5.2).
    pub(super) fn story_trigger_form(&mut self, ui: &mut Ui) {
        self.story_selection(ui, tr("Trigger"));
    }

    /// The map's dialogs, read only.
    pub(super) fn story_dialogs(&mut self, ui: &mut Ui) {
        let Some(story) = self.story() else {
            kit::note(ui, tr("Open a map to see its dialogs."));
            return;
        };
        for node in story.nodes.iter().filter(|n| n.kind == Kind::Dialog) {
            ui.label(&node.name);
        }
    }

    /// The map's variables, read only.
    pub(super) fn story_variables(&mut self, ui: &mut Ui) {
        let Some(story) = self.story() else {
            kit::note(ui, tr("Open a map to see its variables."));
            return;
        };
        for node in story.nodes.iter().filter(|n| n.kind == Kind::Var) {
            ui.label(format!("{}   {}", node.name, node.detail));
        }
    }

    /// The header of the selected node, or a hint to select one.
    fn story_selection(&self, ui: &mut Ui, title: &str) {
        let Some(story) = self.story() else {
            kit::note(ui, tr("Open a map to see its triggers."));
            return;
        };
        let Some(node) = self.selected_trigger.as_deref().and_then(|id| story.nodes.iter().find(|n| n.id == id)) else {
            kit::note(ui, tr("Select a trigger in the list."));
            return;
        };
        let _ = kit::header(ui, ic::FLAG, &node.name, title);
        kit::note(ui, &node.detail);
        kit::note(ui, tr("Editing comes in the next steps."));
    }
}
