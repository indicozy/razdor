//! The Inspector tab: the fields of the selected army, building, point or object (the hero too),
//! read from the map file's text (`razdor::studio::inspect`), drawn with the kit (`inspector_kit`).
//! A change goes through the workspace's apply path, so it is one undo step like a canvas edit.

use egui::{Id, RichText, TextEdit, Ui};
use egui_macroquad::egui;
use egui_phosphor::regular as ic;
use razdor::i18n::tr;
use razdor::studio::inspect::{fields_of, reset, set, Field, FieldTy};
use razdor::studio::map::{locator_now, Selection};

use super::inspector_kit as kit;
use super::Viewer;

/// One edit asked for by a row this frame, applied after the rows are drawn.
enum Ask {
    Set(String),
    Reset,
}

impl Viewer<'_> {
    /// The Inspector tab: the header of the selection, then its fields by the kit's sections.
    pub(super) fn inspector(&mut self, ui: &mut Ui) {
        let Some(sel) = self.selection.clone() else {
            kit::note(ui, tr("Nothing selected"));
            return;
        };
        let Some(map) = self.maps.map.clone() else {
            kit::note(ui, tr("Nothing selected"));
            return;
        };
        let file = format!("maps/{map}/map.toml");
        let pkg = self.ws.package();
        // A value that is a text key shows its text in the UI language (as `story_dialogs` does).
        let lang = super::lang();
        let resolve = |key: &str| pkg.as_deref().and_then(|p| p.texts.get(lang)).and_then(|m| m.get(key)).cloned();
        let Some(spec) = pkg.as_deref().and_then(|p| p.maps.get(&map)).and_then(|m| m.spec.as_ref()) else {
            kit::note(ui, tr("The map has no build yet: wait for it"));
            return;
        };
        let Some(loc) = locator_now(self.ws, &file, spec, &sel) else {
            kit::note(ui, tr("The map changed since its last build: wait for the build"));
            return;
        };
        let Ok(text) = self.ws.text_of(&file) else {
            kit::note(ui, tr("Nothing selected"));
            return;
        };
        let fields = fields_of(&text, &loc);

        let (icon, name, id) = match &sel {
            Selection::Hero => (ic::USER, tr("Hero"), "hero".to_string()),
            Selection::Building(id) => (ic::CASTLE_TURRET, tr("Building"), id.clone()),
            Selection::Army(id) => (ic::SWORD, tr("Army"), id.clone()),
            Selection::Point(i) => (ic::MAP_PIN, tr("Point"), format!("point-{i}")),
            Selection::Object(i) => (ic::CUBE, tr("Object"), format!("object-{i}")),
        };
        kit::header(ui, icon, name, &id);
        ui.add_space(4.0);

        let query = kit::search(ui);
        let mut asks: Vec<(&'static str, Ask)> = Vec::new();
        kit::section(ui, "inspector-fields", &id, tr("Fields"), true, &query, |ui| {
            for field in &fields {
                draw_field(ui, &query, field, &resolve, &mut asks);
            }
        });

        for (key, ask) in asks {
            let edit = match ask {
                Ask::Set(value) => set(&loc, key, &value),
                Ask::Reset => reset(&loc, key),
            };
            match edit.and_then(|e| self.ws.apply(e)) {
                Ok(()) => self.edited = true,
                Err(e) => self.log.push(e),
            }
        }
    }
}

/// One field's row: its editor by type. A text or number is typed into a buffer that is written
/// when the field loses focus; a flag is written when it changes; an array is shown, not edited
/// here (the Script tab edits it).
/// The label of a field's row: the key's name in the UI language, the key itself when unknown.
fn field_label(key: &str) -> String {
    match key {
        "id" => tr("Id"),
        "type" => tr("Type"),
        "name" => tr("Name"),
        "description" => tr("Description"),
        "cell" => tr("Cell"),
        "size" => tr("Size"),
        "faction" => tr("Faction"),
        "income" => tr("Income"),
        "gold_max" => tr("Max gold"),
        "garrison" => tr("Garrison"),
        "recruit" => tr("Recruit"),
        "classes" => tr("Classes"),
        "mana" => tr("Mana"),
        "troops" => tr("Troops"),
        "model" => tr("Model"),
        "ship" => tr("Ship"),
        "gold" => tr("Gold"),
        "leader" => tr("Leader"),
        "battle" => tr("Battle"),
        "radius" => tr("Radius"),
        "active" => tr("Active"),
        "kind" => tr("Kind"),
        "sprite" => tr("Sprite"),
        other => other,
    }
    .to_string()
}

fn draw_field(ui: &mut Ui, query: &str, field: &Field, resolve: &dyn Fn(&str) -> Option<String>, asks: &mut Vec<(&'static str, Ask)>) {
    let key = field.key;
    let label = field_label(key);
    let shown = field.value.clone().unwrap_or_default();
    let changed = Some(field.value.is_some());
    let out = match field.ty {
        FieldTy::Text | FieldTy::Integer | FieldTy::Cell => {
            let id = Id::new(("inspect-field", key, shown.as_str()));
            kit::row(ui, query, &label, key, changed, |ui| {
                let mut buf: String = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| shown.clone());
                let r = ui.add(TextEdit::singleline(&mut buf).id(id).desired_width(f32::INFINITY));
                // A text key shows its text beside the editor; the key stays the value and the hover.
                if let Some(text) = resolve(&shown) {
                    ui.label(RichText::new(text).weak()).on_hover_text(shown.as_str());
                }
                let commit = (r.lost_focus() && buf != shown).then(|| buf.clone());
                ui.data_mut(|d| d.insert_temp(id, buf));
                commit.map(Ask::Set)
            })
        }
        FieldTy::Bool => kit::row(ui, query, &label, key, changed, |ui| {
            let mut on = shown == "true";
            let r = ui.checkbox(&mut on, "");
            r.changed().then(|| Ask::Set(on.to_string()))
        }),
        FieldTy::Array => kit::row(ui, query, &label, key, changed, |ui| {
            ui.label(RichText::new(if shown.is_empty() { "—" } else { shown.as_str() }).monospace());
            kit::note(ui, tr("Edit in the Script tab"));
            None::<Ask>
        }),
    };
    if let Some(Some(ask)) = out.value {
        asks.push((key, ask));
    }
    if out.reset {
        asks.push((key, Ask::Reset));
    }
}
