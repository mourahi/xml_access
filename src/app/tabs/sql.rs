//! Onglet « SQL » : éditeur et exécution de requêtes libres.
use super::super::{show_error, show_result_scroll, App};
use crate::db::{ms, quote_ident};
use eframe::egui;
use std::time::Instant;

impl App {
    pub(crate) fn run_sql(&mut self) {
        if let Some(db) = &self.db {
            self.sql_running_at = Some(Instant::now());
            let sql = self.sql_text.clone();
            let may_modify_data = db
                .conn
                .prepare(&sql)
                .map(|statement| !statement.readonly())
                .unwrap_or(true);
            let r = db.run_sql(&sql, 100_000);
            let ok = r.is_ok();
            self.sql_ms = self.sql_running_at.take().map(ms).unwrap_or(0.0);
            self.sql_res = Some(r);
            if ok {
                if may_modify_data {
                    self.invalidate_saved_query_caches();
                }
                self.refresh_tables();
                self.table_dirty = true;
            }
        }
    }

    pub(crate) fn ui_sql(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if self.db.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.weak("Ouvrez d'abord une base de données.");
            });
            return;
        }

        // Raccourci Ctrl+Entrée
        let ctrl_enter = ctx.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.ctrl);
        if ctrl_enter {
            self.run_sql();
        }

        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.heading("Éditeur SQL");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Exécuter  (Ctrl+Entrée)").size(15.0),
                            )
                            .fill(egui::Color32::from_rgb(30, 110, 70)),
                        )
                        .clicked()
                    {
                        self.run_sql();
                    }
                    // Modèles de requêtes
                    egui::ComboBox::from_id_salt("sql_examples")
                        .selected_text("Exemples…")
                        .show_ui(ui, |ui| {
                            for t in self.tables.clone() {
                                let columns = self
                                    .db
                                    .as_ref()
                                    .map(|db| db.visible_columns(&t.name))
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
                                let q = format!(
                                    "SELECT {selection} FROM {} LIMIT 100",
                                    quote_ident(&t.name)
                                );
                                if ui
                                    .selectable_label(true, format!("Tout afficher : {}", t.name))
                                    .clicked()
                                {
                                    self.sql_text = q;
                                }
                                let q2 = format!("SELECT COUNT(*) FROM {}", quote_ident(&t.name));
                                if ui
                                    .selectable_label(
                                        true,
                                        format!("Nombre de lignes : {}", t.name),
                                    )
                                    .clicked()
                                {
                                    self.sql_text = q2;
                                }
                            }
                        });
                });
            });

            let editor_h = (ui.available_height() * 0.28).clamp(120.0, 260.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_sized(
                    [ui.available_width(), editor_h],
                    egui::TextEdit::multiline(&mut self.sql_text)
                        .code_editor()
                        .hint_text(
                            "-- Écrivez votre requête SQL ici, puis Ctrl+Entrée\nSELECT * FROM ...",
                        ),
                );
            });

            if let Some(res) = self.sql_res.clone() {
                ui.separator();
                match res {
                    Ok((r, msg)) => show_result_scroll(ui, &r, Some(msg.as_str())),
                    Err(e) => show_error(ui, &e),
                }
            }
        });
    }
}
