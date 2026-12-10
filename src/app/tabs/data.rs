//! Onglets de tables : affichage des données et chargement de l'aperçu.
use super::super::{export_csv, show_error, show_result, App, Tab, VqView};
use crate::db::quote_ident;
use eframe::egui;

impl App {
    pub(crate) fn open_table_tab(&mut self, name: &str) {
        if !self.open_table_tabs.iter().any(|table| table == name) {
            self.open_table_tabs.push(name.to_string());
        }
        self.active_table_tab = Some(name.to_string());
        self.sel_table = Some(name.to_string());
        if self.table_loaded_for.as_deref() != Some(name) {
            self.table_dirty = true;
        }
        self.load_table_preview();
    }

    pub(crate) fn close_table_tab(&mut self, name: &str) {
        let was_active = self.active_table_tab.as_deref() == Some(name);
        self.open_table_tabs.retain(|table| table != name);
        if was_active {
            self.active_table_tab = None;
            if let Some(next_table) = self.open_table_tabs.last().cloned() {
                self.open_table_tab(&next_table);
            }
        }
    }

    pub(crate) fn ui_table_tab(&mut self, ui: &mut egui::Ui, name: &str) {
        self.load_table_preview();
        let mut export_requested = false;
        ui.horizontal(|ui| {
            ui.heading(name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(Ok(_)) = self.table_res.as_ref() {
                    if ui
                        .add_enabled(
                            self.csv_export_rx.is_none(),
                            egui::Button::new("Exporter CSV"),
                        )
                        .on_hover_text("Exporter toutes les lignes de cette table")
                        .clicked()
                    {
                        export_requested = true;
                    }
                }
                if ui.button("Requête sur cette table").clicked() {
                    self.add_table_to_canvas(name);
                    self.active_table_tab = None;
                    self.vq_view = VqView::Visuel;
                }
                if ui.button("SQL").clicked() {
                    let columns = self
                        .db
                        .as_ref()
                        .map(|db| db.visible_columns(name))
                        .unwrap_or_default();
                    let selection = if columns.is_empty() {
                        "1 AS \"Ligne\"".to_string()
                    } else {
                        columns
                            .iter()
                            .map(|column| quote_ident(column))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    self.sql_text =
                        format!("SELECT {selection} FROM {} LIMIT 100", quote_ident(name));
                    self.active_table_tab = None;
                    self.tab = Tab::Sql;
                }
            });
        });
        ui.weak("Aperçu : 500 premières lignes");
        ui.separator();
        match self.table_res.as_ref() {
            Some(Ok(res)) if res.cols.is_empty() => {
                ui.weak("Aucune colonne de données à afficher.");
            }
            Some(Ok(res)) => show_result(ui, res, None),
            Some(Err(error)) => show_error(ui, error),
            None => {}
        }
        if export_requested {
            let export = self.db.as_ref().and_then(|db| {
                let columns = db.visible_columns(name);
                if columns.is_empty() {
                    return None;
                }
                let selection = columns
                    .iter()
                    .map(|column| quote_ident(column))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!("SELECT {selection} FROM {}", quote_ident(name));
                Some(export_csv(db.path.clone(), sql, None))
            });
            if let Some(rx) = export {
                self.track_csv_export(rx);
            }
        }
    }

    pub(crate) fn load_table_preview(&mut self) {
        let Some(sel) = self.sel_table.clone() else {
            return;
        };
        if self.table_loaded_for.as_deref() == Some(sel.as_str()) && !self.table_dirty {
            return;
        }
        if let Some(db) = &self.db {
            let cols = db.visible_columns(&sel);
            if cols.is_empty() {
                self.table_res = Some(Ok(Default::default()));
            } else {
                let columns = cols
                    .iter()
                    .map(|column| quote_ident(column))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!("SELECT {columns} FROM {} LIMIT 500", quote_ident(&sel));
                self.table_res = Some(db.run_sql(&sql, 500).map(|(r, _)| r));
            }
            self.table_loaded_for = Some(sel);
            self.table_dirty = false;
        }
    }
}
