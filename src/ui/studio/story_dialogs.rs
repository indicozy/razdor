//! The «Диалоги» tab of the «Сюжет» workspace: the map's dialogs, the selected dialog's editor (speaker,
//! title, text, choices with their targets and condition badges) and a preview of its window. Edits go
//! through `Workspace::apply_docs`, one undo step each. The preview judges conditions at the variables'
//! starting values only, and a choice that fails there is shown greyed out.

use std::collections::BTreeMap;

use egui::{Color32, RichText, Ui};
use egui_macroquad::egui;
use razdor::i18n::tr;
use razdor::pack::load::Package;
use razdor::pack::triggers::{VarValue, MAX_CHOICES};
use razdor::studio::doc::DocEdit;
use razdor::studio::story::{self as st, Row, Step};
use razdor::studio::story_graph::{self, Kind};
use razdor::studio::texts;
use toml_edit::Value;

use super::inspector_kit as kit;

/// The starting values of the package's variables, by name.
fn start_values(pkg: &Package) -> BTreeMap<String, VarValue> {
    pkg.vars.iter().map(|v| (v.value.name.clone(), v.value.default.clone())).collect()
}

/// A text key's value in `lang`, or the key itself when the catalog has none.
fn text_or_key(pkg: &Package, lang: &str, key: &str) -> String {
    pkg.texts.get(lang).and_then(|m| m.get(key)).cloned().unwrap_or_else(|| key.to_string())
}

/// A condition row as the form shows it, `var op value`; a row that is not a variable test is shown as written.
fn cond_text(row: &Row) -> String {
    match row.get("var").and_then(|v| v.as_str()) {
        Some(var) => {
            let op = row.get("op").and_then(|v| v.as_str()).unwrap_or("=");
            let value = row.get("value").map(|v| v.to_string().trim().trim_matches('"').to_string()).unwrap_or_default();
            format!("{var} {op} {value}")
        }
        None => row.to_string().trim().to_string(),
    }
}

/// Whether a condition row holds at the starting values: `Some(false)` only when it is judged and fails;
/// `None` when it cannot be judged (not a variable test, an unknown variable, an operator it does not know).
fn holds(row: &Row, vars: &BTreeMap<String, VarValue>) -> Option<bool> {
    let name = row.get("var")?.as_str()?;
    let op = row.get("op").and_then(|v| v.as_str()).unwrap_or("=");
    let want = row.get("value")?;
    match vars.get(name)? {
        VarValue::Int(have) => {
            let w = want.as_integer()?;
            let h = *have;
            match op {
                "=" | "==" => Some(h == w),
                "!=" => Some(h != w),
                "<" => Some(h < w),
                "<=" => Some(h <= w),
                ">" => Some(h > w),
                ">=" => Some(h >= w),
                _ => None,
            }
        }
        VarValue::Bool(have) => {
            let w = want.as_bool()?;
            match op {
                "=" | "==" => Some(*have == w),
                "!=" => Some(*have != w),
                _ => None,
            }
        }
    }
}

/// Where a choice leads, from its `then` rows: a dialog, an ending or the end of the window.
fn target_text(then: &[Row]) -> String {
    for row in then {
        if let Some(d) = row.get("dialog").and_then(|v| v.as_str()) {
            return format!("{} {d}", egui_phosphor::regular::ARROW_RIGHT);
        }
        if let Some(e) = row.get("ending").and_then(|v| v.as_str()) {
            return format!("{} {e}", egui_phosphor::regular::ARROW_RIGHT);
        }
    }
    format!("{} {}", egui_phosphor::regular::ARROW_RIGHT, tr("end"))
}

impl super::Viewer<'_> {
    /// The «Диалоги» tab: the dialog list, the selected dialog's editor, and its preview.
    pub(super) fn story_dialog_panel(&mut self, ui: &mut Ui) {
        let (Some(pkg), Some(map)) = (self.pkg.clone(), self.maps.map.clone()) else {
            kit::note(ui, tr("Open a map to see its dialogs."));
            return;
        };
        let story = story_graph::build(&pkg, &map);
        let dialogs: Vec<(String, String)> = story
            .nodes
            .iter()
            .filter(|n| n.kind == Kind::Dialog)
            .map(|n| (n.name.clone(), n.file.clone()))
            .collect();
        if dialogs.is_empty() {
            kit::note(ui, tr("This map has no dialogs."));
            return;
        }
        if self.selected_dialog.as_ref().is_none_or(|d| !dialogs.iter().any(|(n, _)| n == d)) {
            *self.selected_dialog = Some(dialogs[0].0.clone());
        }
        let sel = self.selected_dialog.clone().unwrap_or_default();

        // The dialog list: a click selects one.
        let mut pick = None;
        ui.horizontal(|ui| {
            ui.label(tr("Dialog"));
            egui::ComboBox::from_id_salt("studio-story-dialog").selected_text(sel.as_str()).width(ui.available_width()).show_ui(ui, |ui| {
                for (name, _) in &dialogs {
                    if ui.selectable_label(*name == sel, name.as_str()).clicked() {
                        pick = Some(name.clone());
                    }
                }
            });
        });
        ui.separator();
        if let Some(p) = pick {
            *self.selected_dialog = Some(p);
            return;
        }

        let file = dialogs.iter().find(|(n, _)| *n == sel).map(|(_, f)| f.clone()).unwrap_or_default();
        let lang = super::lang();
        let draft = match self.ws.text_of(&file) {
            Ok(text) => st::dialog_draft(&text, &sel),
            Err(_) => None,
        };
        let Some(d) = draft else {
            kit::note(ui, tr("The dialog's text is not readable."));
            return;
        };
        let vars = start_values(&pkg);

        // Speaker: a TOML key of the dialog.
        ui.label(tr("Speaker"));
        let speaker = d.speaker.clone().unwrap_or_default();
        if let Some(v) = self.inline_cell(ui, ("speaker", sel.as_str()), &speaker) {
            let value = (!v.is_empty()).then(|| Value::from(v.as_str()));
            let edit = st::set_dialog_key(&sel, "speaker", value);
            self.apply_one(&file, "Speaker", edit);
        }

        // Title and text: text cells.
        ui.label(tr("Title"));
        let title_now = pkg.texts.get(lang).and_then(|m| m.get(&d.title)).cloned().unwrap_or_default();
        if let Some(v) = self.inline_cell(ui, ("title", sel.as_str()), &title_now) {
            let (f, edit) = texts::set_cell(lang, &d.title, &v);
            self.apply_one(&f, "Title", edit);
        }
        ui.label(tr("Text"));
        let text_now = pkg.texts.get(lang).and_then(|m| m.get(&d.text)).cloned().unwrap_or_default();
        if let Some(v) = self.inline_cell_multi(ui, ("text", sel.as_str()), &text_now) {
            let (f, edit) = texts::set_cell(lang, &d.text, &v);
            self.apply_one(&f, "Text", edit);
        }

        // Choices: text, target, condition badges, and removal.
        ui.separator();
        for c in &d.choices {
            ui.horizontal_wrapped(|ui| {
                let now = pkg.texts.get(lang).and_then(|m| m.get(&c.text)).cloned().unwrap_or_default();
                if let Some(v) = self.inline_cell(ui, ("choice", c.id.as_str()), &now) {
                    let (f, edit) = texts::set_cell(lang, &c.text, &v);
                    self.apply_one(&f, "Choice", edit);
                }
                ui.label(target_text(&c.then));
                for row in &c.cond {
                    ui.label(RichText::new(format!("[{}]", cond_text(row))).small().weak());
                }
            });
        }
        let full = d.choices.len() >= MAX_CHOICES;
        ui.horizontal(|ui| {
            if ui.add_enabled(!full, egui::Button::new(tr("New choice"))).clicked() {
                match st::add_choice_steps(&pkg, &sel) {
                    Ok((_, steps)) => self.apply_steps("New choice", steps),
                    Err(e) => self.log.push(e),
                }
            }
            if full {
                ui.small(tr("A window shows at most five choices."));
            }
        });
        for c in &d.choices {
            ui.horizontal(|ui| {
                ui.label(c.id.as_str());
                if ui.small_button(tr("Remove")).clicked() {
                    let edit = st::drop_choice(&sel, &c.id);
                    self.apply_one(&file, "Remove", edit);
                }
            });
        }

        // Preview: the window as the player sees it at the starting values.
        ui.separator();
        ui.group(|ui| {
            ui.label(RichText::new(tr("Preview")).strong());
            if let Some(sp) = &d.speaker {
                ui.label(RichText::new(text_or_key(&pkg, lang, sp)).strong());
            }
            ui.label(text_or_key(&pkg, lang, &d.text));
            for c in &d.choices {
                let ok = c.cond.iter().all(|r| holds(r, &vars) != Some(false));
                let label = text_or_key(&pkg, lang, &c.text);
                ui.add_enabled(ok, egui::Button::new(label));
                if !ok {
                    let conds: Vec<String> = c.cond.iter().map(cond_text).collect();
                    ui.label(RichText::new(conds.join(", ")).small().color(Color32::GRAY));
                }
            }
            ui.small(tr("conditions use the variables' starting values"));
        });
    }

    /// One single-line text cell. Returns the new text when the user leaves it changed.
    fn inline_cell(&mut self, ui: &mut Ui, salt: (&str, &str), current: &str) -> Option<String> {
        let id = ui.id().with(salt);
        let stored: Option<(String, String)> = ui.data_mut(|d| d.get_temp(id));
        let mut buf = match stored {
            Some((base, buf)) if base == current => buf,
            _ => current.to_string(),
        };
        let resp = ui.add(egui::TextEdit::singleline(&mut buf).desired_width(f32::INFINITY));
        let commit = (resp.lost_focus() && buf != current).then(|| buf.clone());
        ui.data_mut(|d| d.insert_temp(id, (current.to_string(), buf)));
        commit
    }

    /// One multi-line text cell, same contract as `inline_cell`.
    fn inline_cell_multi(&mut self, ui: &mut Ui, salt: (&str, &str), current: &str) -> Option<String> {
        let id = ui.id().with(salt);
        let stored: Option<(String, String)> = ui.data_mut(|d| d.get_temp(id));
        let mut buf = match stored {
            Some((base, buf)) if base == current => buf,
            _ => current.to_string(),
        };
        let resp = ui.add(egui::TextEdit::multiline(&mut buf).desired_width(f32::INFINITY));
        let commit = (resp.lost_focus() && buf != current).then(|| buf.clone());
        ui.data_mut(|d| d.insert_temp(id, (current.to_string(), buf)));
        commit
    }

    /// Applies one edit of one file as one undo step; a refusal goes to the log.
    fn apply_one(&mut self, file: &str, label: &str, edit: DocEdit) {
        if let Err(e) = self.ws.apply_docs(tr(label), vec![(file.to_string(), vec![edit])]) {
            self.log.push(e);
        }
    }

    /// Applies the steps of one operation as one undo step: the edits grouped by file.
    fn apply_steps(&mut self, label: &str, steps: Vec<Step>) {
        let mut files: BTreeMap<String, Vec<DocEdit>> = BTreeMap::new();
        for step in steps {
            match step {
                Step::Edit(f, edits) => files.entry(f).or_default().extend(edits),
                Step::Create(f, _) => {
                    self.log.push(format!("{f}: the file is missing"));
                    return;
                }
            }
        }
        if let Err(e) = self.ws.apply_docs(tr(label), files.into_iter().collect()) {
            self.log.push(e);
        }
    }
}
