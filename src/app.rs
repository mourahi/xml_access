use crate::db::{ms, quote_ident, Db, QResult};
use crate::xml::import_xml;
use chrono::Local;
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Import,
    Donnees,
    Visuel,
    Sql,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Import, "📥  Importer"),
    (Tab::Donnees, "🗂  Données"),
    (Tab::Visuel, "🔍  Requête visuelle"),
    (Tab::Sql, "✏️  SQL"),
];

#[derive(Clone)]
struct TableInfo {
    name: String,
    rows: i64,
    cols: usize,
}

#[derive(Clone)]
struct Filter {
    col: String,
    op: String,
    val: String,
}

const OPS: [&str; 11] = [
    "=", "≠", ">", "<", "≥", "≤", "contient", "commence par", "se termine par", "est vide",
    "n'est pas vide",
];

type ImportMsg = Result<(String, Vec<String>, usize), String>;

struct ImportJob {
    rx: Receiver<ImportMsg>,
    total: usize,
    done: usize,
}

pub struct App {
    db: Option<Db>,
    tab: Tab,
    status: String,

    // Import
    manual_path: String,
    import_log: Vec<String>,
    job: Option<ImportJob>,

    // Données
    tables: Vec<TableInfo>,
    sel_table: Option<String>,
    table_res: Option<Result<QResult, String>>,
    table_loaded_for: Option<String>,
    table_dirty: bool,

    // Requête visuelle
    vq_table: String,
    vq_cols: Vec<(String, bool)>,
    vq_filters: Vec<Filter>,
    vq_order: Option<String>,
    vq_asc: bool,
    vq_limit: usize,
    vq_sql: String,
    vq_res: Option<Result<(QResult, String), String>>,

    // SQL
    sql_text: String,
    sql_res: Option<Result<(QResult, String), String>>,
    sql_running_at: Option<Instant>,
    sql_ms: f64,
}

impl App {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self {
            db: None,
            tab: Tab::Import,
            status: "Aucune base ouverte — créez-en une ou importez un XML.".into(),
            manual_path: String::new(),
            import_log: Vec::new(),
            job: None,
            tables: Vec::new(),
            sel_table: None,
            table_res: None,
            table_loaded_for: None,
            table_dirty: false,
            vq_table: String::new(),
            vq_cols: Vec::new(),
            vq_filters: vec![],
            vq_order: None,
            vq_asc: true,
            vq_limit: 1000,
            vq_sql: String::new(),
            vq_res: None,
            sql_text: String::new(),
            sql_res: None,
            sql_running_at: None,
            sql_ms: 0.0,
        };
        // Rouvrir automatiquement la dernière base
        if let Some(p) = last_db_path() {
            if p.exists() {
                match Db::open(p.clone()) {
                    Ok(db) => {
                        app.status = format!("Base « {} » ouverte automatiquement.", db.name());
                        app.set_db(db);
                    }
                    Err(e) => app.status = format!("Impossible de rouvrir la base : {e}"),
                }
            }
        }
        app
    }

    fn set_db(&mut self, db: Db) {
        self.sel_table = None;
        self.table_res = None;
        self.table_loaded_for = None;
        self.table_dirty = true;
        self.vq_table.clear();
        self.vq_cols.clear();
        self.vq_filters.clear();
        self.vq_order = None;
        self.vq_res = None;
        self.refresh_tables();
        save_last_db(&db.path);
        self.db = Some(db);
    }

    fn refresh_tables(&mut self) {
        if let Some(db) = &self.db {
            match db.tables() {
                Ok(list) => {
                    self.tables = list
                        .into_iter()
                        .map(|(name, rows, cols)| TableInfo { name, rows, cols })
                        .collect();
                    if !self.tables.is_empty()
                        && !self.tables.iter().any(|t| Some(&t.name) == self.sel_table.as_ref())
                    {
                        self.sel_table = Some(self.tables[0].name.clone());
                        self.table_dirty = true;
                    }
                    if self.tables.is_empty() {
                        self.sel_table = None;
                    }
                }
                Err(e) => self.status = format!("Erreur : {e}"),
            }
        } else {
            self.tables.clear();
        }
    }

    fn log(&mut self, line: String) {
        let ts = Local::now().format("%H:%M:%S");
        self.import_log.push(format!("[{ts}] {line}"));
        if self.import_log.len() > 500 {
            self.import_log.remove(0);
        }
    }

    // ------------------------------------------------------------------ boutons

    fn new_db(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Nouvelle base de données")
            .set_file_name("ma_base.db")
            .add_filter("Base SQLite", &["db", "sqlite"])
            .save_file()
        {
            match Db::open(p) {
                Ok(db) => {
                    self.log(format!("Nouvelle base : {}", db.path.display()));
                    self.set_db(db);
                    self.tab = Tab::Import;
                }
                Err(e) => self.status = format!("Erreur : {e}"),
            }
        }
    }

    fn open_db(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Ouvrir une base de données")
            .add_filter("Base SQLite", &["db", "sqlite", "sqlite3"])
            .pick_file()
        {
            match Db::open(p) {
                Ok(db) => {
                    self.log(format!("Base ouverte : {}", db.path.display()));
                    self.set_db(db);
                    self.tab = Tab::Donnees;
                }
                Err(e) => self.status = format!("Erreur : {e}"),
            }
        }
    }

    fn pick_and_import(&mut self) {
        let Some(db) = &self.db else { return };
        let Some(paths) = rfd::FileDialog::new()
            .set_title("Importer des fichiers XML")
            .add_filter("Fichiers XML", &["xml"])
            .pick_files()
        else {
            return;
        };
        self.start_import(db.path.clone(), paths);
    }

    fn start_import(&mut self, db_path: PathBuf, paths: Vec<PathBuf>) {
        let (tx, rx) = mpsc::channel();
        let total = paths.len();
        self.job = Some(ImportJob { rx, total, done: 0 });
        self.status = format!("Import de {total} fichier(s) en cours…");
        std::thread::spawn(move || {
            for p in &paths {
                let r = import_one(&db_path, p);
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.display().to_string());
                let _ = tx.send(r.map(|(tables, n)| (name, tables, n)));
            }
        });
    }

    fn poll_import(&mut self) {
        let mut msgs = Vec::new();
        let mut finished = false;
        if let Some(job) = &mut self.job {
            while let Ok(m) = job.rx.try_recv() {
                job.done += 1;
                msgs.push(m);
            }
            finished = job.done >= job.total;
        }
        for m in msgs {
            match m {
                Ok((name, tables, n)) => {
                    self.log(format!(
                        "✓ {name} → {} table(s), {n} ligne(s) : {}",
                        tables.len(),
                        tables.join(", ")
                    ));
                }
                Err(e) => self.log(format!("✗ {e}")),
            }
        }
        if finished {
            self.job = None;
            self.status = "Import terminé.".into();
            self.table_dirty = true;
            self.refresh_tables();
        }
    }

    fn import_manual(&mut self) {
        let Some(db) = &self.db else { return };
        let p = PathBuf::from(self.manual_path.trim());
        if p.as_os_str().is_empty() {
            self.status = "Indiquez un chemin de fichier XML.".into();
            return;
        }
        if !p.exists() {
            self.log(format!("✗ Fichier introuvable : {}", p.display()));
            return;
        }
        self.start_import(db.path.clone(), vec![p]);
        self.manual_path.clear();
    }

    // ------------------------------------------------------------------ requêtes

    fn load_table_preview(&mut self) {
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

    fn build_visual_sql(&self) -> String {
        let cols: Vec<String> = self
            .vq_cols
            .iter()
            .filter(|(_, s)| *s)
            .map(|(c, _)| quote_ident(c))
            .collect();
        let select = if cols.is_empty() {
            "*".to_string()
        } else {
            cols.join(", ")
        };
        let mut sql = format!(
            "SELECT {select}\nFROM {}",
            quote_ident(&self.vq_table)
        );
        let mut conds = Vec::new();
        for f in &self.vq_filters {
            if f.col.is_empty() {
                continue;
            }
            let c = quote_ident(&f.col);
            let num = f.val.trim().parse::<f64>().is_ok() && !f.val.trim().is_empty();
            let lit = if num {
                f.val.trim().to_string()
            } else {
                format!("'{}'", f.val.trim().replace('\'', "''"))
            };
            match f.op.as_str() {
                "=" => conds.push(format!("{c} = {lit}")),
                "≠" => conds.push(format!("{c} != {lit}")),
                ">" => conds.push(format!("{c} > {lit}")),
                "<" => conds.push(format!("{c} < {lit}")),
                "≥" => conds.push(format!("{c} >= {lit}")),
                "≤" => conds.push(format!("{c} <= {lit}")),
                "contient" => conds.push(format!(
                    "{c} LIKE '%{}%' ESCAPE '\\'",
                    escape_like(f.val.trim())
                )),
                "commence par" => conds.push(format!(
                    "{c} LIKE '{}%' ESCAPE '\\'",
                    escape_like(f.val.trim())
                )),
                "se termine par" => conds.push(format!(
                    "{c} LIKE '%{}' ESCAPE '\\'",
                    escape_like(f.val.trim())
                )),
                "est vide" => conds.push(format!("({c} IS NULL OR {c} = '')")),
                "n'est pas vide" => conds.push(format!("({c} IS NOT NULL AND {c} != '')")),
                _ => {}
            }
        }
        if !conds.is_empty() {
            sql.push_str(&format!("\nWHERE {}", conds.join("\n  AND ")));
        }
        if let Some(col) = &self.vq_order {
            sql.push_str(&format!(
                "\nORDER BY {} {}",
                quote_ident(col),
                if self.vq_asc { "ASC" } else { "DESC" }
            ));
        }
        sql.push_str(&format!("\nLIMIT {}", self.vq_limit.max(1)));
        sql
    }

    fn run_visual(&mut self) {
        if self.vq_table.is_empty() {
            return;
        }
        self.vq_sql = self.build_visual_sql();
        if let Some(db) = &self.db {
            let r = db.run_sql(&self.vq_sql, self.vq_limit.max(1));
            self.vq_res = Some(r);
        }
    }

    fn run_sql(&mut self) {
        if let Some(db) = &self.db {
            self.sql_running_at = Some(Instant::now());
            let r = db.run_sql(&self.sql_text.clone(), 100_000);
            let ok = r.is_ok();
            self.sql_ms = self.sql_running_at.take().map(ms).unwrap_or(0.0);
            self.sql_res = Some(r);
            if ok {
                self.refresh_tables();
                self.table_dirty = true;
            }
        }
    }

    fn load_visual_table(&mut self) {
        let Some(db) = &self.db else { return };
        let selected = self.sel_table.clone().unwrap_or_default();
        if self.vq_table.is_empty() && !self.tables.is_empty() {
            // première table par défaut
            self.vq_table = selected.clone();
        }
        if self.vq_table.is_empty() {
            return;
        }
        let want = self.vq_table.clone();
        let cols = db.columns(&want);
        let known: Vec<String> = self.vq_cols.iter().map(|(c, _)| c.clone()).collect();
        if known != cols {
            self.vq_cols = cols.into_iter().map(|c| (c, true)).collect();
            self.vq_filters.clear();
            self.vq_order = None;
            self.vq_res = None;
        }
    }
}

// ---------------------------------------------------------------------------
// eframe
// ---------------------------------------------------------------------------

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_import();

        // Titre de la fenêtre
        if let Some(db) = &self.db {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                "massar_xml — {}",
                db.name()
            )));
        }

        self.top_panel(ctx);
        self.bottom_panel(ctx);

        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Import => self.ui_import(ui),
            Tab::Donnees => self.ui_data(ctx, ui),
            Tab::Visuel => self.ui_visual(ui),
            Tab::Sql => self.ui_sql(ctx, ui),
        });
    }
}

impl App {
    fn top_panel(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("tabs").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    for (tab, label) in TABS {
                        let enabled = tab == Tab::Import || self.db.is_some();
                        let sel = self.tab == tab;
                        let btn = egui::Button::new(egui::RichText::new(label).size(15.0))
                            .if_selected(sel);
                        let resp = ui.add_enabled(enabled, btn);
                        if resp.clicked() {
                            self.tab = tab;
                        }
                    }
                });
            });
            ui.add_space(4.0);
        });
    }

    fn bottom_panel(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                let txt = match &self.db {
                    Some(db) => format!(
                        "🗄 {}  ·  {} table(s)  ·  {}",
                        db.name(),
                        self.tables.len(),
                        db.path.display()
                    ),
                    None => "Aucune base ouverte".to_string(),
                };
                ui.add(egui::Label::new(egui::RichText::new(txt).weak()).truncate());
                if !self.status.is_empty() {
                    ui.separator();
                    ui.add(egui::Label::new(egui::RichText::new(&self.status).weak()).truncate());
                }
            });
            ui.add_space(2.0);
        });
    }

    // ------------------------------------------------------------------ onglet Import

    fn ui_import(&mut self, ui: &mut egui::Ui) {
        if self.db.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space(60.0);
                ui.heading("massar_xml");
                ui.add_space(4.0);
                ui.label("Importez vos fichiers XML dans une base locale, puis interrogez-les en SQL.");
                ui.add_space(24.0);
                if ui
                    .add(egui::Button::new(egui::RichText::new("🗄  Créer une base de données").size(17.0)).min_size(egui::vec2(280.0, 42.0)))
                    .clicked()
                {
                    self.new_db();
                }
                ui.add_space(8.0);
                if ui
                    .add(egui::Button::new(egui::RichText::new("📂  Ouvrir une base existante").size(17.0)).min_size(egui::vec2(280.0, 42.0)))
                    .clicked()
                {
                    self.open_db();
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
                            self.open_db();
                        }
                        if ui.add_enabled(db_open, egui::Button::new("🆕 Nouvelle…")).clicked() {
                            self.new_db();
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
                ui.heading("📥  Importer des fichiers XML");
                ui.label(
                    "Chaque élément répété devient une table. Attributs et éléments simples → colonnes ; \
                    sous-éléments complexes → tables liées par _parent_id.",
                );
                ui.add_space(6.0);
                ui.add_enabled_ui(self.db.is_some() && self.job.is_none(), |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(egui::RichText::new("📁  Choisir des fichiers XML…").size(15.0))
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
                ui.heading("📜  Journal");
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

    // ------------------------------------------------------------------ onglet Données

    fn ui_data(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        self.load_table_preview();

        egui::SidePanel::left("tables_side").resizable(true).min_width(180.0).show(ctx, |ui| {
            ui.add_space(6.0);
            ui.heading("🗂  Tables");
            ui.add_space(4.0);
            if ui.button("🔄 Actualiser").clicked() {
                self.refresh_tables();
                self.table_dirty = true;
            }
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                let mut click = None;
                for t in &self.tables {
                    let label = format!("{}  ({})  ▸{}col", t.name, fmt_i(t.rows), t.cols);
                    if ui
                        .add(
                            egui::Button::selectable(self.sel_table.as_deref() == Some(&t.name), label)
                                .truncate(),
                        )
                        .clicked()
                    {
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

        egui::CentralPanel::default().show_inside(ui, |ui| {
            match self.sel_table.clone() {
                Some(name) => {
                    ui.horizontal(|ui| {
                        ui.heading(&name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(Ok(res)) = self.table_res.clone() {
                                if ui.button("💾 Exporter CSV").clicked() {
                                    export_csv(&res.cols, &res.rows);
                                }
                            }
                            if ui.button("🔍 Requête sur cette table").clicked() {
                                self.vq_table = name.clone();
                                self.tab = Tab::Visuel;
                            }
                            if ui.button("✏️ SQL").clicked() {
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

    // ------------------------------------------------------------------ onglet Visuel

    fn ui_visual(&mut self, ui: &mut egui::Ui) {
        if self.db.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.weak("Ouvrez d'abord une base de données.");
            });
            return;
        }
        self.load_visual_table();

        egui::ScrollArea::vertical().show(ui, |ui| {
            // Choix de la table
            ui.group(|ui| {
                ui.heading("1️⃣  Table");
                ui.horizontal(|ui| {
                    ui.label("Table :");
                    egui::ComboBox::from_id_salt("vq_table")
                        .selected_text(&self.vq_table)
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for t in &self.tables {
                                ui.selectable_value(&mut self.vq_table, t.name.clone(), &t.name);
                            }
                        });
                });
            });

            // Colonnes
            ui.group(|ui| {
                ui.heading("2️⃣  Colonnes à afficher");
                if self.vq_cols.is_empty() {
                    ui.weak("Aucune colonne.");
                }
                let mut i = 0;
                let per_row = 4;
                while i < self.vq_cols.len() {
                    ui.horizontal(|ui| {
                        for _ in 0..per_row {
                            if let Some((c, on)) = self.vq_cols.get_mut(i) {
                                ui.checkbox(on, c.clone());
                            }
                            i += 1;
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui.button("Tout cocher").clicked() {
                        for (_, on) in self.vq_cols.iter_mut() {
                            *on = true;
                        }
                    }
                    if ui.button("Tout décocher").clicked() {
                        for (_, on) in self.vq_cols.iter_mut() {
                            *on = false;
                        }
                    }
                });
            });

            // Filtres
            ui.group(|ui| {
                ui.heading("3️⃣  Filtres (conditions ET)");
                let mut remove = None;
                for (i, f) in self.vq_filters.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt(format!("vf_col_{i}"))
                            .selected_text(&f.col)
                            .width(170.0)
                            .show_ui(ui, |ui| {
                                for (c, _) in &self.vq_cols {
                                    ui.selectable_value(&mut f.col, c.clone(), c);
                                }
                            });
                        egui::ComboBox::from_id_salt(format!("vf_op_{i}"))
                            .selected_text(&f.op)
                            .width(130.0)
                            .show_ui(ui, |ui| {
                                for op in OPS {
                                    ui.selectable_value(&mut f.op, op.to_string(), op);
                                }
                            });
                        let is_null_op = f.op == "est vide" || f.op == "n'est pas vide";
                        ui.add_enabled_ui(!is_null_op, |ui| {
                            let w = (ui.available_width() - 30.0).max(60.0);
                            ui.add_sized(
                                [w, 24.0],
                                egui::TextEdit::singleline(&mut f.val)
                                    .hint_text("valeur…"),
                            );
                        });
                        if ui.button("✕").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.vq_filters.remove(i);
                }
                if ui.button("➕ Ajouter un filtre").clicked() {
                    let col = self.vq_cols.first().map(|(c, _)| c.clone()).unwrap_or_default();
                    self.vq_filters.push(Filter {
                        col,
                        op: "=".into(),
                        val: String::new(),
                    });
                }
            });

            // Tri et limite
            ui.group(|ui| {
                ui.heading("4️⃣  Tri et limite");
                ui.horizontal(|ui| {
                    ui.label("Trier par :");
                    let cur = self.vq_order.clone().unwrap_or_else(|| "—".into());
                    egui::ComboBox::from_id_salt("vq_order")
                        .selected_text(cur.clone())
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.vq_order, None, "—");
                            for (c, _) in &self.vq_cols {
                                ui.selectable_value(
                                    &mut self.vq_order,
                                    Some(c.clone()),
                                    c,
                                );
                            }
                        });
                    let tri_label = if self.vq_asc { "▲ croissant" } else { "▼ décroissant" };
                    ui.toggle_value(&mut self.vq_asc, tri_label);
                    ui.separator();
                    ui.label("Limiter à");
                    ui.add(egui::DragValue::new(&mut self.vq_limit).range(1..=100000).suffix(" lignes"));
                });
            });

            // Exécuter
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let run = ui.add(
                    egui::Button::new(egui::RichText::new("▶  Exécuter").size(16.0))
                        .fill(egui::Color32::from_rgb(30, 110, 70))
                        .min_size(egui::vec2(140.0, 32.0)),
                );
                if run.clicked() {
                    self.run_visual();
                }
                if ui.button("💾 Exporter CSV").clicked() {
                    if let Some(Ok((res, _))) = &self.vq_res {
                        export_csv(&res.cols, &res.rows);
                    }
                }
            });

            if !self.vq_sql.is_empty() {
                ui.add_space(6.0);
                ui.collapsing("SQL généré", |ui| {
                    ui.monospace(&self.vq_sql);
                });
            }

            if let Some(res) = self.vq_res.clone() {
                ui.separator();
                match res {
                    Ok((r, msg)) => show_result(ui, &r, Some(&msg)),
                    Err(e) => show_error(ui, &e),
                }
            }
        });
    }

    // ------------------------------------------------------------------ onglet SQL

    fn ui_sql(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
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
                ui.heading("✏️  Éditeur SQL");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new("▶  Exécuter  (Ctrl+Entrée)").size(15.0))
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
                                let q = format!("SELECT * FROM {} LIMIT 100", quote_ident(&t.name));
                                if ui.selectable_label(true, format!("Tout afficher : {}", t.name)).clicked() {
                                    self.sql_text = q;
                                }
                                let q2 = format!(
                                    "SELECT COUNT(*) FROM {}",
                                    quote_ident(&t.name)
                                );
                                if ui.selectable_label(true, format!("Nombre de lignes : {}", t.name)).clicked() {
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
                        .hint_text("-- Écrivez votre requête SQL ici, puis Ctrl+Entrée\nSELECT * FROM ..."),
                );
            });

            if let Some(res) = self.sql_res.clone() {
                ui.separator();
                match res {
                    Ok((r, msg)) => {
                        let mut msg = msg;
                        show_result_scroll(ui, &r, Some(&mut msg));
                    }
                    Err(e) => show_error(ui, &e),
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Affichage des résultats
// ---------------------------------------------------------------------------

fn show_result(ui: &mut egui::Ui, res: &QResult, msg: Option<&str>) {
    if let Some(m) = msg {
        ui.label(egui::RichText::new(m).color(egui::Color32::from_rgb(120, 200, 140)));
    }
    if res.cols.is_empty() {
        return;
    }
    ui.add_space(4.0);
    let builder = TableBuilder::new(ui)
        .striped(true)
        .resizable(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .auto_shrink(false);
    let mut builder = builder;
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
                            ui.add(
                                egui::Label::new(egui::RichText::new(v.clone()).monospace())
                                    .truncate(),
                            );
                        });
                    }
                });
            }
        });
}

fn show_result_scroll(ui: &mut egui::Ui, res: &QResult, msg: Option<&mut String>) {
    if let Some(m) = msg {
        ui.label(egui::RichText::new(m.as_str()).color(egui::Color32::from_rgb(120, 200, 140)));
    }
    if res.cols.is_empty() {
        return;
    }
    ui.add_space(4.0);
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
                            ui.add(
                                egui::Label::new(egui::RichText::new(v.clone()).monospace())
                                    .truncate(),
                            );
                        });
                    }
                });
            }
        });
}

fn show_error(ui: &mut egui::Ui, e: &str) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(70, 25, 25))
        .inner_margin(8.0)
        .corner_radius(6.0)
        .show(ui, |ui| {
            ui.label(egui::RichText::new(format!("✗ {e}")).color(egui::Color32::from_rgb(255, 170, 170)));
        });
}

// ---------------------------------------------------------------------------
// Divers
// ---------------------------------------------------------------------------

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn fmt_i(n: i64) -> String {
    if n >= 10_000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

fn export_csv(cols: &[String], rows: &[Vec<String>]) {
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

fn csv_line(fields: &[String]) -> String {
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

fn config_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("massar_xml"))
}

fn last_db_path() -> Option<PathBuf> {
    let p = config_dir()?.join("last_db.txt");
    std::fs::read_to_string(p).ok().map(PathBuf::from)
}

fn save_last_db(path: &Path) {
    if let Some(dir) = config_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("last_db.txt"), path.to_string_lossy().as_bytes());
    }
}

fn import_one(db_path: &Path, xml_path: &Path) -> Result<(Vec<String>, usize), String> {
    let content = std::fs::read(xml_path).map_err(|e| format!("Lecture {} : {e}", xml_path.display()))?;
    let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    import_xml(&conn, &content)
}

// Extension utilitaire pour les boutons d'onglet
trait IfSelected {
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
