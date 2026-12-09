//! Widgets et utilitaires d'affichage partagés entre les onglets.
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use crate::db::QResult;


// ---------------------------------------------------------------------------
// Affichage des résultats
// ---------------------------------------------------------------------------

pub(crate) fn show_result(ui: &mut egui::Ui, res: &QResult, msg: Option<&str>) {
    if let Some(m) = msg {
        ui.label(egui::RichText::new(m).color(egui::Color32::from_rgb(120, 200, 140)));
    }
    if res.cols.is_empty() {
        return;
    }
    ui.add_space(4.0);
    let table_ui = |ui: &mut egui::Ui| {
        let mut builder = TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .auto_shrink(false);
        for _ in &res.cols {
            builder = builder.column(Column::initial(150.0).at_least(40.0).resizable(true));
        }
        builder
            .header(22.0, |mut h| {
                for c in &res.cols {
                    h.col(|ui| {
                        ui.strong(c.clone());
                    });
                }
            })
            .body(|mut body| {
                for row in &res.rows {
                    body.row(20.0, |mut cells| {
                        for v in row {
                            cells.col(|ui| {
                                let shown = crate::arabic::shaped(v);
                                ui.add(
                                    egui::Label::new(egui::RichText::new(shown).monospace())
                                        .truncate(),
                                );
                            });
                        }
                    });
                }
            });
    };
    // Défilement horizontal quand le tableau est plus large que l'écran
    egui::ScrollArea::horizontal()
        .id_salt("result_h")
        .show(ui, table_ui);
}


pub(crate) fn show_result_scroll(ui: &mut egui::Ui, res: &QResult, msg: Option<&str>) {
    if let Some(m) = msg {
        ui.label(egui::RichText::new(m).color(egui::Color32::from_rgb(120, 200, 140)));
    }
    if res.cols.is_empty() {
        return;
    }
    ui.add_space(4.0);
    let table_ui = |ui: &mut egui::Ui| {
        let mut builder = TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .vscroll(true);
        for _ in &res.cols {
            builder = builder.column(Column::initial(150.0).at_least(40.0).resizable(true));
        }
        builder
            .header(22.0, |mut h| {
                for c in &res.cols {
                    h.col(|ui| {
                        ui.strong(c.clone());
                    });
                }
            })
            .body(|mut body| {
                for row in &res.rows {
                    body.row(20.0, |mut cells| {
                        for v in row {
                            cells.col(|ui| {
                                let shown = crate::arabic::shaped(v);
                                ui.add(
                                    egui::Label::new(egui::RichText::new(shown).monospace())
                                        .truncate(),
                                );
                            });
                        }
                    });
                }
            });
    };
    // Défilement horizontal quand le tableau est plus large que l'écran
    egui::ScrollArea::horizontal()
        .id_salt("result_h")
        .show(ui, table_ui);
}


pub(crate) fn show_error(ui: &mut egui::Ui, e: &str) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(70, 25, 25))
        .inner_margin(8.0)
        .corner_radius(6.0)
        .show(ui, |ui| {
            ui.label(egui::RichText::new(format!("[ERREUR] {e}")).color(egui::Color32::from_rgb(255, 170, 170)));
        });
}


/// Charge une police arabe (contenant les formes de présentation U+FE70..)
/// comme police de repli, pour que le texte arabe s'affiche dans toute
/// l'interface. Cherche Amiri puis Noto Kufi Arabic sur le système.
pub(crate) fn load_arabic_font(ctx: &egui::Context) {
    let candidates = [
        "/usr/share/fonts/amiri-fonts/Amiri-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoKufiArabic-Regular.ttf",
        "/usr/share/fonts/google-droid-sans-fonts/DroidKufi-Regular.ttf",
        "/usr/share/fonts/truetype/amiri/Amiri-Regular.ttf",
    ];
    let Some(path) = candidates.iter().find(|p| std::path::Path::new(p).exists()) else {
        return;
    };
    let Ok(data) = std::fs::read(path) else { return };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "arabic".into(),
        egui::FontData::from_owned(data).into(),
    );
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(fam).or_default().push("arabic".into());
    }
    ctx.set_fonts(fonts);
}


pub(crate) fn fmt_i(n: i64) -> String {
    if n >= 10_000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}


pub(crate) fn export_csv(cols: &[String], rows: &[Vec<String>]) {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Exporter en CSV")
        .set_file_name("resultat.csv")
        .add_filter("CSV", &["csv"])
        .save_file()
    else {
        return;
    };
    let mut out = String::from("\u{FEFF}");
    out.push_str(&csv_line(cols));
    for r in rows {
        out.push_str(&csv_line(r));
    }
    if let Err(e) = std::fs::write(&path, out.as_bytes()) {
        eprintln!("Écriture CSV impossible : {e}");
    }
}


pub(crate) fn csv_line(fields: &[String]) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(fields.len());
    for f in fields {
        if f.contains(';') || f.contains('"') || f.contains('\n') {
            parts.push(format!("\"{}\"", f.replace('"', "\"\"")));
        } else {
            parts.push(f.clone());
        }
    }
    format!("{}\n", parts.join(";"))
}


// Extension utilitaire pour les boutons d'onglet
pub(crate) trait IfSelected {
    fn if_selected(self, sel: bool) -> Self;
}

impl IfSelected for egui::Button<'_> {
    fn if_selected(self, sel: bool) -> Self {
        if sel {
            self.fill(egui::Color32::from_rgb(45, 95, 140))
        } else {
            self
        }
    }
}
