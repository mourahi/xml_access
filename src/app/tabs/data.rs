//! Onglet « Données » : liste des tables et aperçu.
use eframe::egui;
use crate::db::quote_ident;
use super::super::{App, Tab, export_csv, show_result, show_error};

impl App {
    pub(crate) fn ui_data(&mut self, ctx: &egui::Context) {
        self.load_table_preview();

        egui::SidePanel::left("tables_side").resizable(true).min_width(180.0).show(ctx, |ui| {
            ui.add_space(6.0);
            ui.heading("  Tables");
            ui.add_space(4.0);
            if ui.button("Actualiser").clicked() {
                self.refresh_tables();
                self.table_dirty = true;
            }
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                let mut click = None;
                for t in &self.tables {
                    let selected = self.sel_table.as_deref() == Some(t.name.as_str());
                    let resp = self.table_list_row(ui, t, selected);
                    if resp.clicked() {
                        click = Some(t.name.clone());
                    }
                }
                if let Some(name) = click {
                    if self.sel_table.as_deref() != Some(name.as_str()) {
                        self.sel_table = Some(name);
                        self.table_dirty = true;
                    }
                }
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            match self.sel_table.clone() {
                Some(name) => {
                    ui.horizontal(|ui| {
                        ui.heading(&name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(Ok(res)) = self.table_res.clone() {
                                if ui.button("Exporter CSV").clicked() {
                                    export_csv(&res.cols, &res.rows);
                                }
                            }
                            if ui.button("Requête sur cette table").clicked() {
                                self.add_table_to_canvas(&name);
                                self.tab = Tab::Visuel;
                            }
                            if ui.button("SQL").clicked() {
                                self.sql_text =
                                    format!("SELECT * FROM {} LIMIT 100", quote_ident(&name));
                                self.tab = Tab::Sql;
                            }
                        });
                    });
                    ui.weak("Aperçu : 500 premières lignes");
                    ui.separator();
                    match self.table_res.clone() {
                        Some(Ok(res)) => show_result(ui, &res, None),
                        Some(Err(e)) => show_error(ui, &e),
                        None => {}
                    }
                }
                None => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.weak("Aucune table. Importez un fichier XML (onglet Importer).");
                    });
                }
            }
        });
    }

    pub(crate) fn load_table_preview(&mut self) {
        let Some(sel) = self.sel_table.clone() else { return };
        if self.table_loaded_for.as_deref() == Some(sel.as_str()) && !self.table_dirty {
            return;
        }
        if let Some(db) = &self.db {
            let sql = format!("SELECT * FROM {} LIMIT 500", quote_ident(&sel));
            self.table_res = Some(db.run_sql(&sql, 500).map(|(r, _)| r));
            self.table_loaded_for = Some(sel);
            self.table_dirty = false;
        }
    }
}