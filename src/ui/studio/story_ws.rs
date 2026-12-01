//! The Story workspace's tabs: the shown map's triggers, the selected trigger's form (when, if, then,
//! through `story_forms`), the dialogs and variables (read only), and the DT events of the map (read
//! only). The trigger form's edits go through `Workspace::apply_doc`, one undo step each.

use egui_macroquad::egui;
use egui::Ui;
use egui_phosphor::regular as ic;
use razdor::i18n::tr;
use razdor::studio::story as st;
use razdor::studio::story_graph::{self, Kind, Story};

use super::inspector_kit as kit;
use super::story_forms;
use super::vocab_labels;

/// The menu title of a trigger template: the catalog text of its English name.
fn template_title(name: &str) -> String {
    match name {
        "Hero enters an area: dialog" => tr("Hero enters an area: dialog").to_string(),
        "Every week: message" => tr("Every week: message").to_string(),
        "Army defeated: victory" => tr("Army defeated: victory").to_string(),
        "Dialog choice: set a variable" => tr("Dialog choice: set a variable").to_string(),
        other => other.to_string(),
    }
}

impl super::Viewer<'_> {
    /// Creates a trigger from its steps (a new triggers file first, when the map has none), as one
    /// undo step per step, then selects it. A failure goes to the log.
    fn create_trigger(&mut self, label: &str, made: Result<(String, Vec<st::Step>), String>) {
        let result = made.and_then(|(id, steps)| {
            for step in steps {
                match step {
                    st::Step::Create(file, text) => self.ws.create_text_file(&file, &text, label)?,
                    st::Step::Edit(file, edits) => self.ws.apply_doc(&file, label, &edits)?,
                }
            }
            Ok(id)
        });
        match result {
            Ok(id) => *self.selected_trigger = Some(story_graph::trigger_id(&id)),
            Err(e) => self.log.push(e),
        }
    }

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
        let target = self.pkg.clone().zip(self.maps.map.clone());
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(target.is_some(), egui::Button::new(format!("+ {}", tr("New trigger")))).clicked() {
                if let Some((pkg, map)) = &target {
                    let made = st::new_trigger_steps(pkg, map);
                    self.create_trigger(tr("New trigger"), Ok(made));
                }
            }
            egui::ComboBox::from_id_salt("studio-story-template").selected_text(tr("From template")).show_ui(ui, |ui| {
                for t in &razdor::studio::templates::TEMPLATES {
                    if ui.selectable_label(false, template_title(t.name)).clicked() {
                        if let Some((pkg, map)) = &target {
                            let made = st::template_steps(pkg, map, t.body);
                            self.create_trigger(tr("From template"), made);
                        }
                    }
                }
            });
        });
        let query = kit::search_with(ui, "studio-story-trigger-search", tr("Search")).to_lowercase();
        for node in story.nodes.iter().filter(|n| n.kind == Kind::Trigger && n.name.to_lowercase().contains(&query)) {
            let selected = self.selected_trigger.as_deref() == Some(node.id.as_str());
            ui.horizontal(|ui| {
                // The name is cut with an ellipsis when the row is narrow; the full name is in the hover text.
                let name = ui.add(egui::Button::new(node.name.as_str()).selected(selected).truncate()).on_hover_text(&node.name);
                if name.clicked() {
                    *self.selected_trigger = Some(node.id.clone());
                }
                // The detail is the event's id and its argument ("hero_enters <place>"): the id's label
                // leads, the argument follows, and the id stays in the hover text.
                let (kind, arg) = node.detail.split_once(' ').unwrap_or((node.detail.as_str(), ""));
                let label = vocab_labels::kind_label(st::Section::Event, kind);
                let text = if arg.is_empty() { label } else { format!("{label} {arg}") };
                ui.label(egui::RichText::new(text).small()).on_hover_text(kind);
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

    /// Fills the argument a map pick was armed for, as one undo step: the trigger's `when`, or its
    /// `index`th `if` or `then` row. `corners` are the same cell for a click, or an area's two corners.
    pub(super) fn apply_pick(&mut self, req: story_forms::PickRequest, corners: ((i64, i64), (i64, i64))) {
        let text = match self.ws.text_of(&req.file) {
            Ok(text) => text,
            Err(e) => return self.log.push(e),
        };
        let Some(draft) = st::trigger_draft(&text, &req.trigger) else {
            return self.log.push(tr("The trigger's text is not readable.").to_string());
        };
        let value = match req.ask.kind {
            story_forms::PickKind::Cell => st::cell_value(&[corners.0 .0, corners.0 .1]),
            story_forms::PickKind::Area => st::area_value(corners.0, corners.1),
        };
        let edits = match req.ask.section {
            st::Section::Event => {
                let mut row = draft.when;
                row.insert(req.ask.key.as_str(), value);
                vec![st::set_when(&req.trigger, &row)]
            }
            section => {
                let (mut rows, key) = match section {
                    st::Section::Cond => (draft.cond, "if"),
                    _ => (draft.then, "then"),
                };
                let Some(row) = req.ask.index.and_then(|i| rows.get_mut(i)) else {
                    return self.log.push(tr("The pick lost its row.").to_string());
                };
                row.insert(req.ask.key.as_str(), value);
                let present = !rows.is_empty();
                st::set_trigger_list(&req.trigger, key, &rows, present)
            }
        };
        if let Err(e) = self.ws.apply_doc(&req.file, "map pick", &edits) {
            self.log.push(e);
        }
    }

    /// The selected trigger's form: its when, its if (conditions) and its then (actions). Each edit
    /// goes to the trigger's file as one undo step (`Workspace::apply_doc`).
    pub(super) fn story_trigger_form(&mut self, ui: &mut Ui) {
        let Some(story) = self.story() else {
            kit::note(ui, tr("Open a map to see its triggers."));
            return;
        };
        let Some(node) = self.selected_trigger.as_deref().and_then(|id| story.nodes.iter().find(|n| n.id == id)) else {
            kit::note(ui, tr("Select a trigger in the list."));
            return;
        };
        let _ = kit::header(ui, ic::FLAG, &node.name, tr("Trigger"));
        let (name, file) = (node.name.clone(), node.file.clone());
        let Some(pkg) = self.pkg.clone() else {
            return;
        };
        let text = match self.ws.text_of(&file) {
            Ok(text) => text,
            Err(e) => {
                kit::note(ui, e.as_str());
                return;
            }
        };
        let Some(draft) = st::trigger_draft(&text, &name) else {
            kit::note(ui, tr("The trigger's text is not readable."));
            return;
        };
        let opts = st::Options::of(&pkg, &story.map);
        let texts = pkg.texts.get(razdor::pack::open::lang()).cloned().unwrap_or_default();
        let pick = std::cell::RefCell::new(None);
        let cx = story_forms::Cx { opts: &opts, texts: &texts, pick: &pick };
        let mut edits = Vec::new();
        kit::section(ui, "story-trigger", "when", tr("When"), true, "", |ui| {
            match story_forms::row_editor(ui, "trigger-when", st::Section::Event, &draft.when, &cx, false, false) {
                Ok(story_forms::RowAct::Changed(row)) => edits.push(st::set_when(&name, &row)),
                Ok(_) => {}
                Err(e) => self.log.push(e),
            }
        });
        kit::section(ui, "story-trigger", "if", tr("If"), true, "", |ui| match story_forms::list_editor(ui, "trigger-if", st::Section::Cond, &draft.cond, &cx) {
            Ok(Some(rows)) => {
                let present = !rows.is_empty();
                edits.extend(st::set_trigger_list(&name, "if", &rows, present));
            }
            Ok(None) => {}
            Err(e) => self.log.push(e),
        });
        kit::section(ui, "story-trigger", "then", tr("Then"), true, "", |ui| match story_forms::list_editor(ui, "trigger-then", st::Section::Action, &draft.then, &cx) {
            Ok(Some(rows)) => {
                let present = !rows.is_empty();
                edits.extend(st::set_trigger_list(&name, "then", &rows, present));
            }
            Ok(None) => {}
            Err(e) => self.log.push(e),
        });
        if let Some(ask) = pick.into_inner() {
            *self.pick = Some(story_forms::PickRequest { trigger: name.clone(), file: file.clone(), ask });
        }
        if !edits.is_empty() {
            if let Err(e) = self.ws.apply_doc(&file, "trigger form", &edits) {
                self.log.push(e);
            }
        }
    }

    /// The dialogs tab: the editor and preview live in story_dialogs.rs.
    pub(super) fn story_dialogs(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().id_salt("studio-story-dialogs").auto_shrink([false, false]).show(ui, |ui| self.story_dialog_panel(ui));
    }
}
