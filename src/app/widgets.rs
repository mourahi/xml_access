//! Widgets et utilitaires d'affichage partagés entre les onglets.
use super::App;
use super::{VQ_PREFETCH_ROWS, VQ_RESULT_ROW_HEIGHT};
use crate::db::QResult;
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use rusqlite::{types::Value as SqlValue, Connection};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

const CSV_EXPORT_PAGE_SIZE: usize = 2_000;

fn result_column_width(res: &QResult, index: usize) -> f32 {
    let header_width = res
        .cols
        .get(index)
        .map(|value| value.chars().count())
        .unwrap_or_default();
    let content_width = res
        .rows
        .iter()
        .take(100)
        .filter_map(|row| row.get(index))
        .map(|value| value.chars().count())
        .max()
        .unwrap_or_default();
    ((header_width.max(content_width).min(42) as f32 * 8.0) + 24.0).clamp(90.0, 360.0)
}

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
        for index in 0..res.cols.len() {
            builder = builder.column(
                Column::initial(result_column_width(res, index))
                    .at_least(80.0)
                    .at_most(360.0)
                    .resizable(true),
            );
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
        for index in 0..res.cols.len() {
            builder = builder.column(
                Column::initial(result_column_width(res, index))
                    .at_least(80.0)
                    .at_most(360.0)
                    .resizable(true),
            );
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

pub(crate) fn show_result_grid(ui: &mut egui::Ui, res: &QResult) -> bool {
    if res.cols.is_empty() {
        return false;
    }

    let mut load_more = false;
    let table_ui = |ui: &mut egui::Ui| {
        let mut builder = TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .vscroll(true);
        for index in 0..res.cols.len() {
            builder = builder.column(
                Column::initial(result_column_width(res, index))
                    .at_least(80.0)
                    .at_most(360.0)
                    .resizable(true),
            );
        }
        builder
            .header(VQ_RESULT_ROW_HEIGHT, |mut header| {
                for column in &res.cols {
                    header.col(|ui| {
                        ui.strong(column);
                    });
                }
            })
            .body(|body| {
                body.rows(VQ_RESULT_ROW_HEIGHT, res.rows.len(), |mut row| {
                    let row_index = row.index();
                    load_more |= row_index.saturating_add(VQ_PREFETCH_ROWS) >= res.rows.len();
                    for column_index in 0..res.cols.len() {
                        let value = res.rows[row_index]
                            .get(column_index)
                            .map(String::as_str)
                            .unwrap_or_default();
                        row.col(|ui| {
                            let shown = crate::arabic::shaped(value);
                            ui.add(
                                egui::Label::new(egui::RichText::new(shown).monospace()).truncate(),
                            )
                            .on_hover_text(value);
                        });
                    }
                });
            });
    };
    egui::ScrollArea::horizontal()
        .id_salt("vq_result_grid")
        .show(ui, table_ui);
    load_more
}

pub(crate) fn show_error(ui: &mut egui::Ui, e: &str) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(70, 25, 25))
        .inner_margin(8.0)
        .corner_radius(6.0)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(format!("[ERREUR] {e}"))
                    .color(egui::Color32::from_rgb(255, 170, 170)),
            );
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
    let Ok(data) = std::fs::read(path) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("arabic".into(), egui::FontData::from_owned(data).into());
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(fam).or_default().push("arabic".into());
    }
    ctx.set_fonts(fonts);
}

pub(crate) fn export_csv(
    database_path: PathBuf,
    sql: String,
    saved_query_id: Option<i64>,
) -> Receiver<Result<Option<PathBuf>, String>> {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Exporter en CSV")
        .set_file_name("resultat.csv")
        .add_filter("CSV", &["csv"])
        .save_file();

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = futures_lite::future::block_on(dialog)
            .map(|file| file.path().to_path_buf())
            .map_or(Ok(None), |path| {
                write_csv_file(&path, &database_path, &sql, saved_query_id)
                    .map(|()| Some(path))
                    .map_err(|error| format!("Écriture CSV impossible : {error}"))
            });
        let _ = tx.send(result);
    });
    rx
}

fn write_csv_file(
    path: &Path,
    database_path: &Path,
    sql: &str,
    saved_query_id: Option<i64>,
) -> Result<(), String> {
    let conn = Connection::open(database_path).map_err(|error| error.to_string())?;
    let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    let mut writer = BufWriter::new(file);
    write_query_csv(&conn, sql, saved_query_id, &mut writer)?;
    writer.flush().map_err(|error| error.to_string())
}

fn write_query_csv<W: Write>(
    conn: &Connection,
    sql: &str,
    saved_query_id: Option<i64>,
    writer: &mut W,
) -> Result<(), String> {
    writer
        .write_all(b"\xef\xbb\xbf")
        .map_err(|error| error.to_string())?;
    if let Some(query_id) = saved_query_id {
        let mut offset = 0;
        let mut wrote_header = false;
        loop {
            let (page, _, has_more) = crate::db::run_saved_query_page(
                conn,
                query_id,
                sql,
                offset,
                CSV_EXPORT_PAGE_SIZE,
                false,
            )?;
            if !wrote_header {
                write_csv_row(writer, &page.cols)?;
                wrote_header = true;
            }
            for row in &page.rows {
                write_csv_row(writer, row)?;
            }
            offset += page.rows.len();
            if !has_more {
                break;
            }
        }
        return Ok(());
    }

    let mut statement = conn.prepare(sql).map_err(|error| error.to_string())?;
    let column_count = statement.column_count();
    if column_count == 0 {
        return Err("La requête ne retourne aucune colonne.".into());
    }
    let columns = (0..column_count)
        .map(|index| statement.column_name(index).unwrap_or("?").to_string())
        .collect::<Vec<_>>();
    write_csv_row(writer, &columns)?;

    let mut rows = statement.query([]).map_err(|error| error.to_string())?;
    while let Some(row) = rows.next().map_err(|error| error.to_string())? {
        let mut values = Vec::with_capacity(column_count);
        for index in 0..column_count {
            let value: SqlValue = row.get(index).map_err(|error| error.to_string())?;
            values.push(crate::db::value_to_string(&value));
        }
        write_csv_row(writer, &values)?;
    }
    Ok(())
}

fn write_csv_row<W: Write>(writer: &mut W, fields: &[String]) -> Result<(), String> {
    writer
        .write_all(csv_line(fields).as_bytes())
        .map_err(|error| error.to_string())
}

impl App {
    pub(crate) fn track_csv_export(&mut self, rx: Receiver<Result<Option<PathBuf>, String>>) {
        if self.csv_export_rx.is_some() {
            return;
        }
        self.csv_export_rx = Some(rx);
        self.status = "Export CSV en cours…".into();
    }

    pub(crate) fn poll_csv_export(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.csv_export_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(Some(path))) => {
                self.csv_export_rx = None;
                self.status = format!("Export CSV terminé : {}", path.display());
            }
            Ok(Ok(None)) => {
                self.csv_export_rx = None;
                self.status = "Export CSV annulé.".into();
            }
            Ok(Err(error)) => {
                self.csv_export_rx = None;
                self.status = format!("Export CSV impossible : {error}");
            }
            Err(TryRecvError::Disconnected) => {
                self.csv_export_rx = None;
                self.status = "L’export CSV s’est interrompu sans résultat.".into();
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
        }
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

#[cfg(test)]
mod tests {
    use super::write_query_csv;
    use rusqlite::Connection;

    #[test]
    fn csv_export_preserves_encoding_and_escaped_values() {
        let conn = Connection::open_in_memory().unwrap();
        let mut bytes = Vec::new();
        write_query_csv(
            &conn,
            "SELECT 1 AS code, 'A;B' AS nom UNION ALL SELECT 2, '\"C\"'",
            None,
            &mut bytes,
        )
        .unwrap();

        assert_eq!(&bytes[..3], b"\xef\xbb\xbf");
        assert_eq!(
            &bytes[3..],
            "code;nom\n1;\"A;B\"\n2;\"\"\"C\"\"\"\n".as_bytes()
        );
    }

    #[test]
    fn csv_export_includes_all_rows_from_a_live_query() {
        let conn = Connection::open_in_memory().unwrap();
        let mut bytes = Vec::new();
        write_query_csv(
            &conn,
            "WITH RECURSIVE numbers(value) AS (
                 SELECT 1 UNION ALL SELECT value + 1 FROM numbers WHERE value < 2505
             )
             SELECT value FROM numbers",
            None,
            &mut bytes,
        )
        .unwrap();
        let csv = String::from_utf8(bytes).unwrap();

        assert_eq!(csv.lines().count(), 2506);
        assert!(csv.ends_with("2505\n"));
    }

    #[test]
    fn csv_export_includes_all_rows_from_a_saved_query_cache() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE source (value INTEGER);
             WITH RECURSIVE numbers(value) AS (
                 SELECT 1 UNION ALL SELECT value + 1 FROM numbers WHERE value < 4505
             )
             INSERT INTO source SELECT value FROM numbers;",
        )
        .unwrap();
        let sql = "SELECT value FROM source ORDER BY value";
        crate::db::run_saved_query_page(&conn, 9, sql, 0, 1, false).unwrap();

        let mut bytes = Vec::new();
        write_query_csv(&conn, sql, Some(9), &mut bytes).unwrap();
        let csv = String::from_utf8(bytes).unwrap();

        assert_eq!(csv.lines().count(), 4506);
        assert!(csv.ends_with("4505\n"));
    }
}
