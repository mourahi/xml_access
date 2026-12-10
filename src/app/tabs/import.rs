//! Onglet « Importer ».
use super::super::App;
use eframe::egui;

impl App {
    pub(crate) fn ui_import(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.db.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space(60.0);
                ui.heading("massar_xml");
                ui.add_space(4.0);
                ui.label(
                    "Importez vos fichiers XML dans une base locale, puis interrogez-les en SQL.",
                );
                ui.add_space(24.0);
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Créer une base de données").size(17.0),
                        )
                        .min_size(egui::vec2(280.0, 42.0)),
                    )
                    .clicked()
                {
                    self.new_db(&ctx);
                }
                ui.add_space(8.0);
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Ouvrir une base existante").size(17.0),
                        )
                        .min_size(egui::vec2(280.0, 42.0)),
                    )
                    .clicked()
                {
                    self.open_db(&ctx);
                }
            });
            return;
        }

        let db_open = self.db.is_some();
        egui::ScrollArea::vertical().show(ui, |ui| {
            // Section base
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.heading("🗄  Base de données");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(db_open, egui::Button::new("📂 Ouvrir…")).clicked() {
                            self.open_db(&ctx);
                        }
                        if ui.add_enabled(db_open, egui::Button::new("🆕 Nouvelle…")).clicked() {
                            self.new_db(&ctx);
                        }
                    });
                });
                if let Some(db) = &self.db {
                    ui.monospace(db.path.display().to_string());
                    ui.label(format!(
                        "{} table(s) · {}",
                        self.tables.len(),
                        db.conn
                            .query_row("PRAGMA page_count", [], |r| r.get::<_, i64>(0))
                            .unwrap_or(0)
                    ));
                }
            });

            ui.add_space(8.0);

            // Section import
            ui.group(|ui| {
                ui.heading("Importer des fichiers XML");
                ui.label(
                    "Chaque élément répété devient une table. Attributs et éléments simples → colonnes ; \
                    sous-éléments complexes → tables liées par _parent_id.",
                );
                ui.add_space(6.0);
                ui.add_enabled_ui(self.db.is_some() && self.job.is_none(), |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(egui::RichText::new("Choisir des fichiers XML…").size(15.0))
                                    .min_size(egui::vec2(240.0, 32.0)),
                            )
                            .clicked()
                        {
                            self.pick_and_import();
                        }
                        ui.label("ou");
                        let wide = ui.available_width() - 130.0;
                        ui.add_sized(
                            [wide.max(100.0), 26.0],
                            egui::TextEdit::singleline(&mut self.manual_path)
                                .hint_text("Chemin d'un fichier XML…"),
                        );
                        if ui.button("Importer").clicked() {
                            self.import_manual();
                        }
                    });
                    if self.job.is_some() {
                        ui.add(
                            egui::ProgressBar::new(
                                self.job.as_ref().map(|j| j.done as f32 / j.total.max(1) as f32).unwrap_or(0.0),
                            )
                            .text("Import en cours…"),
                        );
                    }
                });
            });

            ui.add_space(8.0);

            // Journal
            ui.group(|ui| {
                ui.heading("Journal");
                egui::ScrollArea::vertical()
                    .max_height(ui.available_height())
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if self.import_log.is_empty() {
                            ui.weak("Aucun import pour le moment.");
                        }
                        for line in &self.import_log {
                            ui.monospace(line);
                        }
                    });
            });
        });
    }
}
