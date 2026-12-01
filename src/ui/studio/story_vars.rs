//! The «Сюжет» workspace's «Переменные» tab: the package's story variables as a table (name, kind and
//! start value, usages). A name is renamed in place: `vars::rename_plan` gives the file edits and
//! `Workspace::set_texts` applies them. «+ Новая» declares a variable in the first file with `[vars]`
//! (or the first triggers file) through `vars::declare_edit`. A trigger usage is a link that selects
//! that trigger on the Story tab; dialog usages select the dialog on the Диалоги tab.

use std::collections::BTreeSet;

use egui::Ui;
use egui_macroquad::egui;
use razdor::i18n::tr;
use razdor::pack::load::Package;
use razdor::pack::triggers::{VarKind, VarValue};
use razdor::studio::story as st;
use razdor::studio::story_graph;
use razdor::studio::vars::{self, Holder, Role};

use super::forms;
use super::inspector_kit as kit;

impl super::Viewer<'_> {
    /// The variables tab: the header with «+ Новая», then the table.
    pub(super) fn story_variables(&mut self, ui: &mut Ui) {
        let Some(pkg) = self.pkg.clone() else {
            kit::note(ui, tr("Open a map to see its variables."));
            return;
        };
        ui.horizontal(|ui| {
            ui.strong(format!("{} {}", tr("Variables"), pkg.vars.len()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(format!("+ {}", tr("New variable"))).clicked() {
                    self.declare_variable(&pkg);
                }
            });
        });
        ui.separator();
        egui::ScrollArea::vertical().id_salt("story_vars_scroll").auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("story_vars_table").striped(true).num_columns(3).spacing([14.0, 6.0]).show(ui, |ui| {
                ui.weak(tr("Variable name"));
                ui.weak(tr("Type and start"));
                ui.weak(tr("Used"));
                ui.end_row();
                for located in &pkg.vars {
                    let name = located.value.name.clone();
                    if let Some(to) = forms::text_field(ui, &format!("var_name_{name}"), &name, 160.0) {
                        self.rename_variable(&pkg, &name, &to);
                    }
                    ui.label(kind_and_start(&located.value.kind, &located.value.default));
                    self.usage_cell(ui, &pkg, &name);
                    ui.end_row();
                }
            });
        });
    }

    /// The usages of `name`: a link per trigger and per dialog (it selects it).
    fn usage_cell(&mut self, ui: &mut Ui, pkg: &Package, name: &str) {
        let mut triggers: BTreeSet<String> = BTreeSet::new();
        let mut dialogs: BTreeSet<String> = BTreeSet::new();
        for u in vars::variable_uses(pkg, name).iter().filter(|u| u.role != Role::Declared) {
            match &u.holder {
                Holder::Trigger(id) => {
                    triggers.insert(id.clone());
                }
                Holder::Choice(dialog, _) => {
                    dialogs.insert(dialog.clone());
                }
                Holder::Declared => {}
            }
        }
        if triggers.is_empty() && dialogs.is_empty() {
            ui.weak(tr("Not used"));
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if !triggers.is_empty() {
                ui.label(format!("{}:", tr("Triggers")));
            }
            for id in &triggers {
                if ui.link(format!("{id} {}", egui_phosphor::regular::ARROW_SQUARE_OUT)).on_hover_text(tr("Show the trigger")).clicked() {
                    *self.selected_trigger = Some(story_graph::trigger_id(id));
                }
            }
            if !dialogs.is_empty() {
                ui.label(format!("{}:", tr("Dialogs")));
            }
            for d in &dialogs {
                if ui.link(format!("{d} {}", egui_phosphor::regular::ARROW_SQUARE_OUT)).on_hover_text(tr("Show the dialog")).clicked() {
                    *self.selected_dialog = Some(d.clone());
                }
            }
        });
    }

    /// Renames `from` to `to` in every story file that names it.
    fn rename_variable(&mut self, pkg: &Package, from: &str, to: &str) {
        let plan = vars::rename_plan(pkg, from, to, &|f| self.ws.text_of(f).ok());
        match plan {
            Ok(files) => {
                if let Err(e) = self.ws.set_texts(&format!("rename {from} to {to}"), files) {
                    self.log.push(e);
                }
            }
            Err(e) => self.log.push(e),
        }
    }

    /// Declares a new variable with a free name starting at 0.
    fn declare_variable(&mut self, pkg: &Package) {
        let taken: Vec<String> = pkg.vars.iter().map(|l| l.value.name.clone()).collect();
        let name = st::free_name(&taken, "new_var");
        let file = pkg.vars.first().map(|l| l.file.clone()).or_else(|| pkg.triggers.first().map(|l| l.file.clone()));
        match file {
            Some(file) => {
                if let Err(e) = self.ws.apply_doc(&file, "new variable", &[vars::declare_edit(&name)]) {
                    self.log.push(e);
                }
            }
            None => self.log.push(tr("No triggers file in the package").to_string()),
        }
    }
}

/// The kind and the start value: `number: 0` or `flag: no`.
fn kind_and_start(kind: &VarKind, start: &VarValue) -> String {
    match (kind, start) {
        (VarKind::Bool, VarValue::Bool(b)) => format!("{}: {}", tr("flag"), if *b { tr("yes") } else { tr("no") }),
        (_, VarValue::Int(n)) => format!("{}: {n}", tr("number")),
        (_, VarValue::Bool(b)) => format!("{}: {}", tr("flag"), if *b { tr("yes") } else { tr("no") }),
    }
}
