//! Onglet « Données » : liste des tables et aperçu.
use super::super::{export_csv, show_error, show_result, App, Tab};
use crate::db::quote_ident;
use eframe::egui;

impl App {
    pub(crate) fn ui_data(&mut self, ctx: &egui::Context) {
        self.load_table_preview();

        egui::SidePanel::left("tables_side")
            .resizable(true)
            .min_width(180.0)
            .show(ctx, |ui| {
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
                    let tables = self.tables_by_xml_source();
                    for t in tables {
                        let selected = self.sel_table.as_deref() == Some(t.name.as_str());
                        let resp = self.table_list_row(ui, &t, selected);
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

        let mut export_requested = false;
        egui::CentralPanel::default().show(ctx, |ui| match self.sel_table.clone() {
            Some(name) => {
                ui.horizontal(|ui| {
                    ui.heading(&name);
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
                            self.add_table_to_canvas(&name);
                            self.tab = Tab::Visuel;
                        }
                        if ui.button("SQL").clicked() {
                            let columns = self
                                .db
                                .as_ref()
                                .map(|db| db.visible_columns(&name))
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
                                format!("SELECT {selection} FROM {} LIMIT 100", quote_ident(&name));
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
                    Some(Err(e)) => show_error(ui, e),
                    None => {}
                }
            }
            None => {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.weak("Aucune table. Importez un fichier XML (onglet Importer).");
                });
            }
        });
        if export_requested {
            let export = self.sel_table.as_ref().and_then(|name| {
                let db = self.db.as_ref()?;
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
