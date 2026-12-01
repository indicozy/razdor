//! The studio's shared form widgets: an integer field, a choice, a text field and a text key (a
//! field that offers the keys of the language's texts). Each makes one value when it is committed:
//! a number on the release of its drag (or its typed Enter), a text on Enter or when the field loses
//! focus, a choice at once. The story forms (`story_forms`) build on them.

use std::collections::BTreeMap;

use egui::{ComboBox, Id, Ui};
use egui_macroquad::egui;
use razdor::i18n::tr;

fn field_id(ui: &Ui, salt: &str) -> Id {
    ui.id().with(("studio-form", salt))
}

/// A whole number in `lo..=hi`, typed in a text field and committed on Enter or when the field
/// loses focus (one edit per value). A typed value outside the range is clamped to it. Returns the
/// value when it is committed and differs from `model`.
pub(super) fn int_field(ui: &mut Ui, salt: &str, model: i64, lo: i64, hi: i64) -> Option<i64> {
    let id = field_id(ui, salt);
    let mut buf: String = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| model.to_string());
    let r = ui.add(egui::TextEdit::singleline(&mut buf).desired_width(56.0));
    if r.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, buf.clone()));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    let typed = buf.trim().parse::<i64>().ok()?.clamp(lo, hi);
    (r.lost_focus() && typed != model).then_some(typed)
}

/// A choice among `options`, applied at once. Returns the picked option when it differs.
pub(super) fn choice(ui: &mut Ui, salt: &str, current: &str, options: &[&str]) -> Option<String> {
    choice_w(ui, salt, current, options, None)
}

/// A choice whose entries show a label (`label(id)`); the id stays in the hover text. Returns the
/// picked id, as [`choice`] does.
pub(super) fn choice_labelled(ui: &mut Ui, salt: &str, current: &str, options: &[&str], label: impl Fn(&str) -> String) -> Option<String> {
    let mut picked = None;
    ComboBox::from_id_salt(field_id(ui, salt)).selected_text(label(current)).show_ui(ui, |ui| {
        for o in options {
            if ui.selectable_label(current == *o, label(o)).on_hover_text(*o).clicked() && *o != current {
                picked = Some(o.to_string());
            }
        }
    });
    picked
}

/// A choice of a given width (the list rows fix theirs so the columns line up).
fn choice_w(ui: &mut Ui, salt: &str, current: &str, options: &[&str], width: Option<f32>) -> Option<String> {
    let mut picked = None;
    let mut combo = ComboBox::from_id_salt(field_id(ui, salt)).selected_text(current);
    if let Some(w) = width {
        combo = combo.width(w);
    }
    combo.show_ui(ui, |ui| {
        for o in options {
            if ui.selectable_label(current == *o, *o).clicked() && *o != current {
                picked = Some(o.to_string());
            }
        }
    });
    picked
}

/// A text, committed on Enter or when the field loses focus. It takes the width left in its row (`width` is
/// that width when the caller has it; the Inspector's rows give the field their remaining width, UX6).
pub(super) fn text_field(ui: &mut Ui, salt: &str, current: &str, width: f32) -> Option<String> {
    let id = field_id(ui, salt);
    let mut buf: String = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| current.to_string());
    let r = ui.add(egui::TextEdit::singleline(&mut buf).desired_width(width.max(40.0)));
    if r.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, buf.clone()));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    (r.lost_focus() && buf != current).then_some(buf)
}

/// A text key: a free field, a list of the keys that name the table, and the text it resolves to.
pub(super) fn text_key(ui: &mut Ui, salt: &str, current: &str, suggestions: &[String], texts: &BTreeMap<String, String>) -> Option<String> {
    let mut out = None;
    // A grid cell lays its contents out left to right: the field and the resolved text are stacked
    // in a column, so the text gets its own line under the field.
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            // The picker first: at the inspector's edge the field is what gets cut, not the picker.
            let mut picked = None;
            ComboBox::from_id_salt(field_id(ui, &format!("{salt}-keys"))).selected_text(tr("Text keys")).width(64.0).show_ui(ui, |ui| {
                for key in suggestions {
                    if ui.selectable_label(key == current, key.as_str()).clicked() && key != current {
                        picked = Some(key.clone());
                    }
                }
            });
            if picked.is_some() {
                out = picked;
            }
            // The field takes the row's remaining width (the Inspector's column is the limit, not a fixed 96 px).
            let width = ui.available_width();
            if let Some(v) = text_field(ui, salt, current, width) {
                out = Some(v);
            }
        });
        // The resolved text wraps in the inspector's width, from the field's column to the panel's
        // edge (the column is as wide as its widest row, which is what pushed the text past it).
        let resolved = match texts.get(current) {
            Some(text) => text.clone(),
            None if !current.is_empty() => format!("{} {current}", tr("No text for this key in the language:")),
            None => String::new(),
        };
        if !resolved.is_empty() {
            let width = (ui.clip_rect().right() - ui.cursor().left() - 4.0).max(120.0);
            ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(resolved).weak()).wrap());
            });
        }
    });
    out
}
