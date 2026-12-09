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
    (Tab::Import, "Importer"),
    (Tab::Donnees, "Données"),
    (Tab::Visuel, "Requête visuelle"),
    (Tab::Sql, "SQL"),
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


/// Table posée sur le canevas de la requête visuelle
#[derive(Clone)]
struct CvTable {
    name: String,
    pos: egui::Vec2,
    cols: Vec<String>,
    checked: Vec<bool>,
}

/// Liaison (jointure) entre deux colonnes de deux tables
#[derive(Clone, PartialEq)]
struct CvJoin {
    a: (String, String),
    b: (String, String),
}

#[derive(Clone)]
struct TablePayload(String);

#[derive(Clone)]
struct JoinPayload {
    table: String,
    col: String,
}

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

    // Requête visuelle (canevas style Access)
    canvas: Vec<CvTable>,
    joins: Vec<CvJoin>,
    vq_filters: Vec<Filter>,
    vq_order: Option<String>,
    vq_asc: bool,
    vq_limit: usize,
    vq_sql: String,
    vq_res: Option<Result<(QResult, String), String>>,
    selected_join: Option<usize>,
    vq_crit: std::collections::BTreeMap<String, String>,

    // SQL
    sql_text: String,
    sql_res: Option<Result<(QResult, String), String>>,
    sql_running_at: Option<Instant>,
    sql_ms: f64,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Police de repli pour l'arabe (formes de présentation)
        load_arabic_font(&cc.egui_ctx);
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
            canvas: Vec::new(),
            joins: Vec::new(),
            vq_filters: vec![],
            vq_order: None,
            vq_asc: true,
            vq_limit: 1000,
            vq_sql: String::new(),
            vq_res: None,
            selected_join: None,
            vq_crit: Default::default(),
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
        self.canvas.clear();
        self.joins.clear();
        self.vq_filters.clear();
        self.vq_order = None;
        self.vq_res = None;
        self.refresh_tables();
        save_last_db(&db.path);
        self.db = Some(db);
    }

    /// Ligne de la liste des tables — utilisée telle quelle dans l'onglet
    /// Données et dans l'onglet Requête visuelle (même libellé, même widget,
    /// même infobulle des colonnes au survol).
    fn table_list_row(&self, ui: &mut egui::Ui, t: &TableInfo, selected: bool) -> egui::Response {
        let label = format!("{}  ({})  ·{}col", t.name, fmt_i(t.rows), t.cols);
        let mut resp = ui.add(
            egui::Button::selectable(selected, label)
                .sense(egui::Sense::click_and_drag())
                .truncate()
                .min_size(egui::vec2(ui.available_width(), 26.0)),
        );
        // Au survol : la liste des colonnes de la table
        if resp.hovered() {
            if let Some(db) = &self.db {
                let cols = db.columns(&t.name);
                let tip = if cols.is_empty() {
                    "(aucune colonne)".to_string()
                } else {
                    format!("{} :\n{}", t.name, cols.join("\n"))
                };
                resp = resp.on_hover_text(tip);
            }
        }
        resp.on_hover_cursor(egui::CursorIcon::Grab)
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
                        "[OK] {name} → {} table(s), {n} ligne(s) : {}",
                        tables.len(),
                        tables.join(", ")
                    ));
                }
                Err(e) => self.log(format!("[ERREUR] {e}")),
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
            self.log(format!("[ERREUR] Fichier introuvable : {}", p.display()));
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
        if self.canvas.is_empty() {
            return String::new();
        }
        let q = quote_ident;

        // SELECT : colonnes cochées sur chaque boîte
        let mut sels = Vec::new();
        for t in &self.canvas {
            for (c, on) in t.cols.iter().zip(&t.checked) {
                if *on {
                    sels.push(format!(
                        "{}.{} AS \"{}.{}\"",
                        q(&t.name),
                        q(c),
                        t.name,
                        c
                    ));
                }
            }
        }
        let select = if sels.is_empty() {
            format!("{}.*", q(&self.canvas[0].name))
        } else {
            sels.join(", ")
        };
        let mut sql = format!("SELECT {select}\nFROM {}", q(&self.canvas[0].name));

        // JOINs : on part de la 1re table et on attache les tables reliées
        let mut included: Vec<String> = vec![self.canvas[0].name.clone()];
        let mut rest: Vec<usize> = (1..self.canvas.len()).collect();
        while !rest.is_empty() {
            let mut pick: Option<(usize, String)> = None;
            for (ri, &ti) in rest.iter().enumerate() {
                let t = &self.canvas[ti];
                for j in &self.joins {
                    let cond = if j.a.0 == t.name && included.contains(&j.b.0) {
                        Some(format!(
                            "{}.{} = {}.{}",
                            q(&t.name),
                            q(&j.a.1),
                            q(&j.b.0),
                            q(&j.b.1)
                        ))
                    } else if j.b.0 == t.name && included.contains(&j.a.0) {
                        Some(format!(
                            "{}.{} = {}.{}",
                            q(&t.name),
                            q(&j.b.1),
                            q(&j.a.0),
                            q(&j.a.1)
                        ))
                    } else {
                        None
                    };
                    if let Some(cd) = cond {
                        pick = Some((ri, cd));
                        break;
                    }
                }
                if pick.is_some() {
                    break;
                }
            }
            match pick {
                Some((ri, cond)) => {
                    let t = &self.canvas[rest.remove(ri)];
                    included.push(t.name.clone());
                    sql.push_str(&format!("\nLEFT JOIN {} ON {}", q(&t.name), cond));
                }
                None => break,
            }
        }
        // Tables non reliées : produit cartésien
        for ti in rest {
            sql.push_str(&format!("\nCROSS JOIN {}", q(&self.canvas[ti].name)));
        }

        // WHERE
        let mut conds = Vec::new();
        for f in &self.vq_filters {
            if !f.col.contains('.') {
                continue;
            }
            let (tn, cn) = split_qualified(&f.col);
            let c = format!("{}.{}", q(&tn), q(&cn));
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

        // ORDER BY
        if let Some(col) = &self.vq_order {
            if col.contains('.') {
                let (tn, cn) = split_qualified(col);
                sql.push_str(&format!(
                    "\nORDER BY {}.{} {}",
                    q(&tn),
                    q(&cn),
                    if self.vq_asc { "ASC" } else { "DESC" }
                ));
            }
        }
        sql.push_str(&format!("\nLIMIT {}", self.vq_limit.max(1)));
        sql
    }

    // ---------------- Grille QBE : critères texte -> filtres ----------------
    fn sync_criteria(&mut self) {
        let keys: Vec<String> = self.vq_crit.keys().cloned().collect();
        for key in keys {
            let txt = self.vq_crit.get(&key).cloned().unwrap_or_default();
            match parse_criteria(&txt) {
                Some((op, val)) => {
                    if let Some(f) = self.vq_filters.iter_mut().find(|f| f.col == key) {
                        f.op = op;
                        f.val = val;
                    } else {
                        self.vq_filters.push(Filter { col: key, op, val });
                    }
                }
                None => {
                    self.vq_filters.retain(|f| f.col != key);
                }
            }
        }
    }

    fn run_visual(&mut self) {
        if self.canvas.is_empty() {
            self.status = "Glissez au moins une table dans le canevas.".into();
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

    /// Pose une table sur le canevas (+ liaison auto _parent_id → _id)
    fn add_table_to_canvas_at(&mut self, name: &str, pos: Option<egui::Vec2>) {
        if self.canvas.iter().any(|t| t.name == name) {
            return;
        }
        let Some(db) = &self.db else { return };
        let cols = db.columns(name);
        if cols.is_empty() {
            self.status = format!("Table « {name} » introuvable ou vide.");
            return;
        }
        let has_parent = cols.iter().any(|c| c == "_parent_id");
        let idx = self.canvas.len();
        let pos = pos
            .unwrap_or(egui::vec2(16.0 + (idx % 4) as f32 * 215.0, 34.0 + (idx / 4) as f32 * 210.0));
        self.canvas.push(CvTable {
            name: name.to_string(),
            pos: pos.max(egui::Vec2::ZERO).min(egui::vec2(10_000.0, 10_000.0)),
            checked: vec![false; cols.len()],
            cols,
        });
        if has_parent {
            let parents: Vec<String> = self
                .canvas
                .iter()
                .filter(|o| o.name != name && o.cols.iter().any(|c| c == "_id"))
                .map(|o| o.name.clone())
                .collect();
            if parents.len() == 1 {
                self.joins.push(CvJoin {
                    a: (name.to_string(), "_parent_id".into()),
                    b: (parents[0].clone(), "_id".into()),
                });
                self.status = format!(
                    "Table « {name} » posée sur le canevas, liaison automatique vers {}.",
                    parents[0]
                );
                return;
            }
        }
        self.status = format!("Table « {name} » posée sur le canevas.");
    }

    fn add_table_to_canvas(&mut self, name: &str) {
        self.add_table_to_canvas_at(name, None);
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

        // Barre de titre sombre des boîtes de tables du canevas (onglet Visuel)
        ctx.style_mut(|s| {
            s.visuals.window_fill = if self.tab == Tab::Visuel {
                egui::Color32::from_rgb(45, 58, 82)
            } else {
                egui::Color32::from_rgb(27, 32, 38)
            };
        });

        match self.tab {
            Tab::Import => {
                egui::CentralPanel::default().show(ctx, |ui| self.ui_import(ui));
            }
            Tab::Donnees => self.ui_data(ctx),
            Tab::Visuel => self.ui_visual(ctx),
            Tab::Sql => {
                egui::CentralPanel::default().show(ctx, |ui| self.ui_sql(ctx, ui));
            }
        }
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
                    .add(egui::Button::new(egui::RichText::new("Créer une base de données").size(17.0)).min_size(egui::vec2(280.0, 42.0)))
                    .clicked()
                {
                    self.new_db();
                }
                ui.add_space(8.0);
                if ui
                    .add(egui::Button::new(egui::RichText::new("Ouvrir une base existante").size(17.0)).min_size(egui::vec2(280.0, 42.0)))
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

    // ------------------------------------------------------------------ onglet Données

    fn ui_data(&mut self, ctx: &egui::Context) {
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

    // ------------------------------------------------------------------ onglet Visuel

    fn ui_visual(&mut self, ctx: &egui::Context) {
        if self.db.is_none() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.weak("Ouvrez d'abord une base de données.");
                });
            });
            return;
        }

        // ---------------- Liste des tables (droite) ----------------
        // Liste des tables à gauche, identique à celle de l'onglet Données
        egui::SidePanel::left("vq_tables")
            .resizable(true)
            .min_width(170.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.heading("  Tables");
                if ui.button("Actualiser").clicked() {
                    self.refresh_tables();
                    self.table_dirty = true;
                }
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for t in self.tables.clone() {
                        let selected = self.canvas.iter().any(|c| c.name == t.name);
                        let resp = self.table_list_row(ui, &t, selected);
                        if resp.drag_started() {
                            egui::DragAndDrop::set_payload(ctx, TablePayload(t.name.clone()));
                        }
                        if resp.clicked() {
                            self.add_table_to_canvas(&t.name);
                        }
                    }
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            // Barre d'outils
            ui.horizontal(|ui| {
                ui.heading("Requête visuelle");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Vider le canevas").clicked() {
                        self.canvas.clear();
                        self.joins.clear();
                        self.selected_join = None;
                        self.vq_filters.clear();
                        self.vq_order = None;
                        self.vq_res = None;
                    }
                    ui.label(format!(
                        "{} table(s) · {} liaison(s)",
                        self.canvas.len(),
                        self.joins.len()
                    ));
                });
            });
            ui.separator();

            // ---------------- Canevas ----------------
            let (crect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 300.0), egui::Sense::hover());
            ui.painter_at(crect).rect_filled(crect, 6.0, egui::Color32::from_rgb(22, 24, 28));

            let pointer = ctx.input(|i| i.pointer.interact_pos());
            let released = ctx.input(|i| i.pointer.any_released());

            // Peintre au-dessus des fenêtres : traits de liaison + fantôme
            let ov = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("cv_overlay"),
            ));

            let mut col_rects: Vec<((String, String), egui::Rect)> = Vec::new();
            let mut removed_table: Option<String> = None;
            let mut remove_join: Option<usize> = None;

            // Boîtes de tables = vraies fenêtres egui, déplaçables par leur barre de titre
            for t in &mut self.canvas {
                let win_id = egui::Id::new(("cv_win", t.name.clone()));
                let mut open = true;
                egui::Window::new(t.name.clone())
                    .id(win_id)
                    .open(&mut open)
                    .default_pos(crect.min + t.pos)
                    .default_width(230.0)
                    .min_width(170.0)
                    .collapsible(false)
                    .resizable(false)
                    .frame(
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(40, 44, 52))
                            .corner_radius(6.0)
                            .inner_margin(8.0)
                            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(70, 78, 90))),
                    )
                    .show(ctx, |ui| {
                        // Colonnes dans une zone défilante : les grandes tables
                        // ne débordent plus du canevas. Style Access : corps blanc,
                        // colonnes en texte sombre, cliquer sur une colonne la
                        // sélectionne, la faire glisser crée une liaison.
                        egui::ScrollArea::vertical()
                            .id_salt(win_id.with("cols"))
                            .max_height(200.0)
                            .show(ui, |ui| {
                                // Ligne "*" : toutes les colonnes
                                let all_on = t.checked.iter().all(|&b| b);
                                let star = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new("*")
                                            .monospace()
                                            .strong()
                                            .color(if all_on {
                                                egui::Color32::from_rgb(20, 20, 25)
                                            } else {
                                                egui::Color32::from_rgb(110, 115, 125)
                                            })
                                            .size(12.0),
                                    )
                                    .sense(egui::Sense::click())
                                    .wrap_mode(egui::TextWrapMode::Truncate),
                                );
                                if star.clicked() {
                                    let v = !all_on;
                                    t.checked.iter_mut().for_each(|b| *b = v);
                                }
                                let sr = star.rect;
                                ui.painter().hline(
                                    sr.left()..=sr.right(),
                                    sr.bottom(),
                                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(225, 227, 232)),
                                );
                                for (i, c) in t.cols.clone().into_iter().enumerate() {
                                    // Case à cocher + nom de colonne, aligné à gauche
                                    let mut row = ui.horizontal(|ui| {
                                        let mut on = t.checked[i];
                                        if ui.checkbox(&mut on, "").changed() {
                                            t.checked[i] = on;
                                        }
                                        let lab = ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(c.clone())
                                                    .monospace()
                                                    .strong()
                                                    .color(if t.checked[i] {
                                                        egui::Color32::from_rgb(20, 20, 25)
                                                    } else {
                                                        egui::Color32::from_rgb(110, 115, 125)
                                                    })
                                                    .size(12.0),
                                            )
                                            .sense(egui::Sense::click_and_drag())
                                            .wrap_mode(egui::TextWrapMode::Truncate),
                                        );
                                        if lab.drag_started() {
                                            egui::DragAndDrop::set_payload(
                                                ctx,
                                                JoinPayload { table: t.name.clone(), col: c.clone() },
                                            );
                                        }
                                        if lab.clicked() {
                                            t.checked[i] = !t.checked[i];
                                        }
                                        lab.on_hover_cursor(egui::CursorIcon::Crosshair);
                                    });
                                    // occuper toute la largeur pour les liaisons
                                    let avail = ui.available_width();
                                    if row.response.rect.width() < avail {
                                        row.response.rect.max.x = row.response.rect.max.x + avail
                                            - row.response.rect.width();
                                    }
                                    // fin de ligne fine, comme dans Access
                                    let lr = row.response.rect;
                                    ui.painter().hline(
                                        lr.left()..=lr.right(),
                                        lr.bottom(),
                                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(225, 227, 232)),
                                    );
                                    // rect complet de la ligne pour les liaisons et le dépôt
                                    col_rects.push(((t.name.clone(), c.clone()), lr));
                                }
                            });
                    });
                if !open {
                    removed_table = Some(t.name.clone());
                }
            }

            // Synchroniser les positions des boîtes depuis les fenêtres
            for t in &mut self.canvas {
                let win_id = egui::Id::new(("cv_win", t.name.clone()));
                if let Some(rect) = ctx.memory(|m| m.area_rect(win_id)) {
                    t.pos = rect.min - crect.min;
                }
            }

            // Liaisons existantes (cliquer sur un trait pour le sélectionner)
            if let Some(p) = pointer {
                if p.y < crect.top() {
                    self.selected_join = None;
                }
            }
            for (ji, j) in self.joins.iter().enumerate() {
                let ra = col_rects.iter().find(|(k, _)| *k == j.a).map(|(_, r)| *r);
                let rb = col_rects.iter().find(|(k, _)| *k == j.b).map(|(_, r)| *r);
                if let (Some(ra), Some(rb)) = (ra, rb) {
                    let ca = ra.center();
                    let cb = rb.center();
                    let sel = self.selected_join == Some(ji);
                    let (col, w) = if sel {
                        (egui::Color32::from_rgb(250, 190, 90), 3.0_f32)
                    } else {
                        (egui::Color32::from_rgb(120, 180, 240), 2.0_f32)
                    };
                    ov.line_segment([ca, cb], egui::Stroke::new(w, col));
                    for c in [ca, cb] {
                        ov.circle_filled(c, if sel { 5.0 } else { 3.5 }, col);
                    }
                    let mid = (ca.to_vec2() + cb.to_vec2()).to_pos2() / 2.0;
                    ov.text(
                        mid,
                        egui::Align2::CENTER_CENTER,
                        "×",
                        egui::FontId::proportional(10.0),
                        egui::Color32::from_rgb(255, 160, 160),
                    );
                    // Zone cliquable autour du trait entier + sur le ×
                    let (x0, x1) = if ca.x <= cb.x { (ca.x, cb.x) } else { (cb.x, ca.x) };
                    let (y0, y1) = if ca.y <= cb.y { (ca.y, cb.y) } else { (cb.y, ca.y) };
                    let hit = egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
                        .expand(6.0);
                    let jres = ui.interact(hit, egui::Id::new(("cv_join", ji)), egui::Sense::click());
                    if jres.clicked() {
                        self.selected_join = if sel { None } else { Some(ji) };
                    }
                    let mres = ui.interact(
                        egui::Rect::from_center_size(mid, egui::vec2(14.0, 14.0)),
                        egui::Id::new(("cv_jx", ji)),
                        egui::Sense::click(),
                    );
                    if mres.clicked() {
                        remove_join = Some(ji);
                    }
                }
            }
            if let Some(ji) = remove_join {
                if ji < self.joins.len() {
                    self.joins.remove(ji);
                }
                self.selected_join = None;
            }

            if let Some(name) = removed_table {
                self.canvas.retain(|t| t.name != name);
                self.joins.retain(|j| j.a.0 != name && j.b.0 != name);
                self.selected_join = None;
            }

            // Dépôts (relâchement du pointeur). Important : vérifier le type AVANT
            // take_payload, qui efface le payload même si le downcast échoue.
            if released {
                if egui::DragAndDrop::has_payload_of_type::<JoinPayload>(ctx) {
                    let pay = egui::DragAndDrop::take_payload::<JoinPayload>(ctx).unwrap();
                    if let Some(pos) = pointer {
                        if let Some(((t, c), _)) = col_rects.iter().find(|(_, r)| r.contains(pos)) {
                            if t != &pay.table && !self.joins.iter().any(|j| {
                                (j.a.0 == pay.table && j.a.1 == pay.col && j.b.0 == *t && j.b.1 == *c)
                                    || (j.b.0 == pay.table && j.b.1 == pay.col && j.a.0 == *t && j.a.1 == *c)
                            }) {
                                self.joins.push(CvJoin {
                                    a: (pay.table.clone(), pay.col.clone()),
                                    b: (t.clone(), c.clone()),
                                });
                                self.status = format!("Liaison {} → {} créée.", pay.col, c);
                            }
                        }
                    }
                } else if egui::DragAndDrop::has_payload_of_type::<TablePayload>(ctx) {
                    let pay = egui::DragAndDrop::take_payload::<TablePayload>(ctx).unwrap();
                    if let Some(pos) = pointer {
                        if crect.contains(pos) {
                            self.add_table_to_canvas_at(
                                &pay.0,
                                Some(pos - crect.min - egui::vec2(95.0, 14.0)),
                            );
                        }
                    }
                }
            }

            // Liaison en cours de tracé
            if let Some(src) = egui::DragAndDrop::payload::<JoinPayload>(ctx) {
                if let Some(pos) = pointer {
                    if let Some((_, r)) = col_rects
                        .iter()
                        .find(|((t, c), _)| *t == src.table && *c == src.col)
                    {
                        ov.line_segment(
                            [r.center(), pos],
                            egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(120, 180, 240)),
                        );
                    }
                    if let Some((_, r)) = col_rects.iter().find(|(_, r)| r.contains(pos)) {
                        ov.rect_stroke(
                            *r,
                            3.0,
                            egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(150, 220, 150)),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
            }

            // Fantôme de la table suivie pendant le glissement
            if let Some(pg) = egui::DragAndDrop::payload::<TablePayload>(ctx) {
                let over_canvas = pointer.map(|pp| crect.contains(pp)).unwrap_or(false);
                if over_canvas {
                    ov.rect_stroke(
                        crect,
                        6.0,
                        egui::Stroke::new(2.5_f32, egui::Color32::from_rgb(120, 180, 240)),
                        egui::StrokeKind::Inside,
                    );
                }
                if let Some(pp) = pointer {
                    let fill = if over_canvas {
                        egui::Color32::from_rgba_unmultiplied(45, 130, 90, 160)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(45, 95, 140, 130)
                    };
                    let ghost = egui::Rect::from_center_size(pp, egui::vec2(160.0, 30.0));
                    ov.rect_filled(ghost, 5.0, fill);
                    ov.text(
                        ghost.center(),
                        egui::Align2::CENTER_CENTER,
                        pg.0.clone(),
                        egui::FontId::proportional(13.0),
                        egui::Color32::WHITE,
                    );
                    ov.text(
                        ghost.center() + egui::vec2(0.0, -12.0),
                        egui::Align2::CENTER_CENTER,
                        if over_canvas { "Relâchez pour déposer la table" } else { "Déposez sur le canevas" },
                        egui::FontId::proportional(11.0),
                        egui::Color32::from_rgb(200, 220, 255),
                    );
                }
            }

            if self.canvas.is_empty() {
                ui.painter_at(crect).text(
                    crect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Glissez une table depuis la liste de droite",
                    egui::FontId::proportional(17.0),
                    egui::Color32::from_rgb(120, 125, 135),
                );
            }

            // ---------------- Éditeur de la liaison sélectionnée ----------------
            if let Some(ji) = self.selected_join {
                if ji < self.joins.len() {
                    let opts: Vec<(String, String)> = self
                        .canvas
                        .iter()
                        .flat_map(|t| t.cols.iter().map(move |c| (t.name.clone(), c.clone())))
                        .map(|(tn, c)| (format!("{tn}.{c}"), format!("{tn}.{c}")))
                        .collect();
                    let mut a = format!("{}.{}", self.joins[ji].a.0, self.joins[ji].a.1);
                    let mut b = format!("{}.{}", self.joins[ji].b.0, self.joins[ji].b.1);
                    let mut del = false;
                    ui.add_space(6.0);
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong(format!("Liaison {} :", ji + 1));
                            egui::ComboBox::from_id_salt(format!("cv_edit_a_{ji}"))
                                .selected_text(a.clone())
                                .width(190.0)
                                .show_ui(ui, |ui| {
                                    for (v, label) in &opts {
                                        ui.selectable_value(&mut a, v.clone(), label);
                                    }
                                });
                            ui.label("\u{2194}");
                            egui::ComboBox::from_id_salt(format!("cv_edit_b_{ji}"))
                                .selected_text(b.clone())
                                .width(190.0)
                                .show_ui(ui, |ui| {
                                    for (v, label) in &opts {
                                        ui.selectable_value(&mut b, v.clone(), label);
                                    }
                                });
                            if ui.button("Supprimer cette liaison").clicked() {
                                del = true;
                            }
                        });
                    });
                    let (at, ac) = split_qualified(&a);
                    let (bt, bc) = split_qualified(&b);
                    if let Some(j) = self.joins.get_mut(ji) {
                        j.a = (at, ac);
                        j.b = (bt, bc);
                    }
                    if del {
                        self.joins.remove(ji);
                        self.selected_join = None;
                    }
                }
            }

            // ---------------- Grille de requête (style Access) ----------------
            ui.add_space(8.0);
            ui.group(|ui| {
                ui.heading("Grille de requête");
                // Champs affichés : une colonne de grille par champ
                let mut fields: Vec<(String, String)> = Vec::new();
                for t in &self.canvas {
                    for (c, on) in t.cols.iter().zip(&t.checked) {
                        if *on {
                            fields.push((t.name.clone(), c.clone()));
                        }
                    }
                }
                if fields.is_empty() {
                    ui.weak("Cochez des colonnes sur les tables du canevas pour les afficher ici.");
                } else {
                    let mut crit_changed = false;
                    egui::ScrollArea::both()
                        .id_salt("qbe_grid")
                        .show(ui, |ui| {
                            egui::Grid::new("qbe")
                                .spacing([14.0, 4.0])
                                .show(ui, |ui| {
                                    // Champ
                                    ui.strong("Champ :");
                                    for (_, c) in &fields {
                                        ui.label(c.clone());
                                    }
                                    ui.end_row();
                                    // Table
                                    ui.strong("Table :");
                                    for (tn, _) in &fields {
                                        ui.label(tn.clone());
                                    }
                                    ui.end_row();
                                    // Tri
                                    ui.strong("Tri :");
                                    for (tn, c) in &fields {
                                        let key = format!("{tn}.{c}");
                                        let is_order =
                                            self.vq_order.as_deref() == Some(key.as_str());
                                        let cur = if is_order {
                                            if self.vq_asc { "Croissant" } else { "Décroissant" }
                                        } else {
                                            "—"
                                        };
                                        let mut choice = cur.to_string();
                                        egui::ComboBox::from_id_salt(format!("qbe_tri_{key}"))
                                            .selected_text(cur)
                                            .width(100.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut choice,
                                                    "—".to_string(),
                                                    "—",
                                                );
                                                ui.selectable_value(
                                                    &mut choice,
                                                    "Croissant".to_string(),
                                                    "Croissant",
                                                );
                                                ui.selectable_value(
                                                    &mut choice,
                                                    "Décroissant".to_string(),
                                                    "Décroissant",
                                                );
                                            });
                                        if choice != cur {
                                            match choice.as_str() {
                                                "— " | "—" => {
                                                    if is_order {
                                                        self.vq_order = None;
                                                    }
                                                }
                                                "Croissant" => {
                                                    self.vq_order = Some(key.clone());
                                                    self.vq_asc = true;
                                                }
                                                "Décroissant" => {
                                                    self.vq_order = Some(key.clone());
                                                    self.vq_asc = false;
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                    ui.end_row();
                                    // Afficher
                                    ui.strong("Afficher :");
                                    for (tn, c) in &fields {
                                        let mut on = self
                                            .canvas
                                            .iter()
                                            .find(|t| t.name == *tn)
                                            .and_then(|t| {
                                                t.cols
                                                    .iter()
                                                    .position(|cc| cc == c)
                                                    .map(|i| t.checked[i])
                                            })
                                            .unwrap_or(false);
                                        if ui.checkbox(&mut on, "").changed() {
                                            if let Some(t) =
                                                self.canvas.iter_mut().find(|t| t.name == *tn)
                                            {
                                                if let Some(i) =
                                                    t.cols.iter().position(|cc| cc == c)
                                                {
                                                    t.checked[i] = on;
                                                }
                                            }
                                        }
                                    }
                                    ui.end_row();
                                    // Critères
                                    ui.strong("Critères :");
                                    for (tn, c) in &fields {
                                        let key = format!("{tn}.{c}");
                                        if !self.vq_crit.contains_key(&key) {
                                            if let Some(f) =
                                                self.vq_filters.iter().find(|f| f.col == key)
                                            {
                                                self.vq_crit.insert(
                                                    key.clone(),
                                                    format_criteria(&f.op, &f.val),
                                                );
                                            } else {
                                                self.vq_crit.insert(key.clone(), String::new());
                                            }
                                        }
                                        let txt = self.vq_crit.get_mut(&key).unwrap();
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut *txt)
                                                    .desired_width(150.0)
                                                    .hint_text("ex : > 1000"),
                                            )
                                            .changed()
                                        {
                                            crit_changed = true;
                                        }
                                    }
                                    ui.end_row();
                                });
                        });
                    if crit_changed {
                        self.sync_criteria();
                    }
                }
                ui.horizontal(|ui| {
                    ui.label("Limiter à");
                    ui.add(
                        egui::DragValue::new(&mut self.vq_limit)
                            .range(1..=100000)
                            .suffix(" lignes"),
                    );
                });
            });

            // Exécuter
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let run = ui.add(
                    egui::Button::new(egui::RichText::new("Exécuter").size(16.0))
                        .fill(egui::Color32::from_rgb(30, 110, 70))
                        .min_size(egui::vec2(140.0, 32.0)),
                );
                if run.clicked() {
                    self.run_visual();
                }
                if ui.button("Exporter CSV").clicked() {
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
                    Ok((r, msg)) => show_result_scroll(ui, &r, Some(&msg)),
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
                ui.heading("Éditeur SQL");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(egui::RichText::new("Exécuter  (Ctrl+Entrée)").size(15.0))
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
                    Ok((r, msg)) => show_result_scroll(ui, &r, Some(msg.as_str())),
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

fn show_result_scroll(ui: &mut egui::Ui, res: &QResult, msg: Option<&str>) {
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

fn show_error(ui: &mut egui::Ui, e: &str) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(70, 25, 25))
        .inner_margin(8.0)
        .corner_radius(6.0)
        .show(ui, |ui| {
            ui.label(egui::RichText::new(format!("[ERREUR] {e}")).color(egui::Color32::from_rgb(255, 170, 170)));
        });
}

// ---------------------------------------------------------------------------
// Divers
// ---------------------------------------------------------------------------

fn split_qualified(s: &str) -> (String, String) {
    match s.rsplit_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (String::new(), s.to_string()),
    }
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// Interprète le texte de la cellule « Critères » de la grille (style Access) :
/// "> 1000", "<= 5", "Sene", "contient ali", "est vide"…
fn parse_criteria(txt: &str) -> Option<(String, String)> {
    let t = txt.trim();
    if t.is_empty() {
        return None;
    }
    // Un opérateur seul sans valeur n'est pas un critère exploitable
    if [">", "<", ">=", "<=", "<>", "!=", "=", "≥", "≤", "≠"]
        .contains(&t)
    {
        return None;
    }
    const PREFIXES: [(&str, &str, bool); 15] = [
        ("n'est pas vide", "n'est pas vide", false),
        ("est vide", "est vide", false),
        ("contient ", "contient", true),
        ("commence par ", "commence par", true),
        ("se termine par ", "se termine par", true),
        (">=", "≥", true),
        ("<=", "≤", true),
        ("<>", "≠", true),
        ("!=", "≠", true),
        ("≥", "≥", true),
        ("≤", "≤", true),
        ("≠", "≠", true),
        (">", ">", true),
        ("<", "<", true),
        ("=", "=", true),
    ];
    for (pfx, op, needs_val) in PREFIXES {
        if let Some(rest) = t.strip_prefix(pfx) {
            let v = rest.trim();
            if needs_val && v.is_empty() {
                continue;
            }
            return Some((op.to_string(), v.to_string()));
        }
    }
    Some(("=".to_string(), t.to_string()))
}

/// Texte de la cellule « Critères » à partir d'un filtre existant
fn format_criteria(op: &str, val: &str) -> String {
    match op {
        "est vide" | "n'est pas vide" => op.to_string(),
        "contient" => format!("contient {val}"),
        "commence par" => format!("commence par {val}"),
        "se termine par" => format!("se termine par {val}"),
        "=" => val.to_string(),
        "≠" => format!("≠ {val}"),
        ">" => format!("> {val}"),
        "<" => format!("< {val}"),
        "≥" => format!("≥ {val}"),
        "≤" => format!("≤ {val}"),
        other => format!("{other} {val}"),
    }
}

/// Charge une police arabe (contenant les formes de présentation U+FE70..)
/// comme police de repli, pour que le texte arabe s'affiche dans toute
/// l'interface. Cherche Amiri puis Noto Kufi Arabic sur le système.
fn load_arabic_font(ctx: &egui::Context) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    /// Base de test avec deux XML importés (dossier unique par test : ils
    /// s'exécutent en parallèle)
    fn base_db() -> Db {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "massar_kittest_{}",
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let db = Db::open(dir.join("test.db")).unwrap();
        let xml = br##"<clients>
          <client id="1"><nom>Fall</nom>
            <commande montant="99"><article><qte>3</qte></article></commande>
          </client>
          <client id="2"><nom>Sene</nom></client>
        </clients>"##;
        import_xml(&db.conn, xml).unwrap();
        db
    }

    macro_rules! kittest_harness {
        () => {{
            let mut harness = Harness::builder()
                .with_size(egui::vec2(1280.0, 800.0))
                .build_eframe(|cc| App::new(cc));
            // Isolation : notre propre base, pas celle de l'utilisateur
            let db = base_db();
            let app = harness.state_mut();
            app.db = Some(db);
            app.refresh_tables();
            app.tab = Tab::Visuel;
            harness
        }};
    }

    /// App (sans interface) pour tester le générateur SQL visuel
    fn base_app() -> App {
        let mut app = App::new(&eframe::CreationContext::_new_kittest(egui::Context::default()));
        app.db = Some(base_db());
        app.refresh_tables();
        app.add_table_to_canvas("client");
        app.add_table_to_canvas("commande");
        for t in &mut app.canvas {
            t.checked = vec![true; t.cols.len()];
        }
        app.joins.push(CvJoin {
            a: ("commande".into(), "_parent_id".into()),
            b: ("client".into(), "_id".into()),
        });
        app
    }

    #[test]
    fn test_kittest_drag_table_sur_canevas() {
        let mut harness = kittest_harness!();
        harness.run_steps(12);

        // L'élément de la table "client" dans la liste de droite
        let item = harness.get_by_label_contains("client");
        let start = item.rect().center();
        let target = egui::pos2(480.0, 250.0); // canevas

        harness.drag_at(start);
        harness.step();
        harness.hover_at(start + egui::vec2(-60.0, 0.0));
        harness.step();
        harness.hover_at(target);
        harness.step();
        harness.drop_at(target);
        harness.run_steps(12);

        assert!(
            harness.state().canvas.iter().any(|t| t.name == "client"),
            "la table doit être sur le canevas — status: {:?}",
            harness.state().status
        );
    }

    #[test]
    fn test_kittest_liaison_deux_tables() {
        let mut harness = kittest_harness!();
        harness.run_steps(12);
        let target1 = egui::pos2(380.0, 240.0);
        let target2 = egui::pos2(640.0, 240.0);

        for (label, target) in [("client", target1), ("commande", target2)] {
            let item = harness.get_by_label_contains(label);
            let start = item.rect().center();
            harness.drag_at(start);
            harness.step();
            let mid = (start.to_vec2() + target.to_vec2()).to_pos2() / 2.0;
            harness.hover_at(mid);
            harness.step();
            harness.hover_at(target);
            harness.step();
            harness.drop_at(target);
            harness.run_steps(12);
        }
        assert_eq!(harness.state().canvas.len(), 2);

        // Tracer une liaison : colonne "_parent_id" de commande -> "_id" de client
        let mut parents: Vec<_> = harness.get_all_by_label_contains("_parent_id").collect();
        let mut ids: Vec<_> = harness.get_all_by_label_contains("_id").collect();
        parents.sort_by(|a, b| {
            let (ra, rb) = (a.rect(), b.rect());
            ra.top().total_cmp(&rb.top()).then(ra.left().total_cmp(&rb.left()))
        });
        ids.sort_by(|a, b| {
            let (ra, rb) = (a.rect(), b.rect());
            ra.top().total_cmp(&rb.top()).then(ra.left().total_cmp(&rb.left()))
        });
        // commande est la fenêtre la plus à droite
        let src = parents.last().unwrap().rect().center();
        let dst = ids.first().unwrap().rect().center();
        harness.drag_at(src);
        harness.step();
        harness.hover_at((src.to_vec2() + dst.to_vec2()).to_pos2() / 2.0);
        harness.step();
        harness.hover_at(dst);
        harness.step();
        harness.drop_at(dst);
        harness.run_steps(12);

        let app = harness.state();
        assert!(
            app.joins.iter().any(|j| {
                (j.a.0 == "commande" && j.a.1 == "_parent_id" && j.b.0 == "client" && j.b.1 == "_id")
                    || (j.b.0 == "commande" && j.b.1 == "_parent_id" && j.a.0 == "client" && j.a.1 == "_id")
            }),
            "liaison attendue"
        );
        let sql = app.build_visual_sql();
        assert!(
            sql.contains("LEFT JOIN \"commande\" ON \"commande\".\"_parent_id\" = \"client\".\"_id\""),
            "{sql}"
        );
    }

    #[test]
    fn test_kittest_deplacer_boite_et_cocher_colonne() {
        let mut harness = kittest_harness!();
        harness.run_steps(12);
        // poser les 2 tables par clic simple
        for label in ["client", "commande"] {
            harness.get_by_label_contains(label).click();
            harness.run_steps(12);
        }
        // cocher "nom" de client en cliquant sur son libellé
        let mut noms: Vec<_> = harness
            .get_all_by_label_contains("nom")
            .filter(|n| n.rect().center().x < 800.0)
            .collect();
        noms.sort_by(|a, b| {
            a.rect().top().total_cmp(&b.rect().top()).then(a.rect().left().total_cmp(&b.rect().left()))
        });
        noms.first().unwrap().click();
        harness.run_steps(12);
        {
            let app = harness.state();
            let cli = app.canvas.iter().find(|t| t.name == "client").unwrap();
            let nom = cli.cols.iter().position(|c| c == "nom").unwrap();
            assert!(cli.checked[nom], "colonne nom cochée");
        }
        // déplacer la boîte commande par sa barre de titre (fenêtre egui native)
        let mut titles: Vec<_> = harness
            .get_all_by_label_contains("commande")
            .filter(|n| n.rect().center().x < 800.0)
            .collect();
        titles.sort_by(|a, b| {
            a.rect().top().total_cmp(&b.rect().top()).then(a.rect().left().total_cmp(&b.rect().left()))
        });
        // Barre de titre = bande haute de la fenêtre
        let wr = titles[0].rect();
        let t0 = egui::pos2(wr.center().x, wr.top() + 10.0);
        let dest = egui::pos2(t0.x - 120.0, t0.y + 40.0);
        harness.drag_at(t0);
        harness.step();
        harness.hover_at((t0.to_vec2() + dest.to_vec2()).to_pos2() / 2.0);
        harness.step();
        harness.hover_at(dest);
        harness.step();
        harness.drop_at(dest);
        harness.run_steps(12);
        let app = harness.state();
        let cmd = app.canvas.iter().find(|t| t.name == "commande").unwrap();
        assert!(
            (cmd.pos - egui::vec2(16.0 + 215.0, 34.0)).length() > 60.0,
            "la boîte doit s'être déplacée depuis sa position de départ, pos={:?}",
            cmd.pos
        );
    }

    #[test]
    fn test_visual_sql_avec_liaison() {
        let app = base_app();
        let sql = app.build_visual_sql();
        assert!(sql.starts_with("SELECT"));
        assert!(sql.contains("FROM \"client\""), "{sql}");
        assert!(
            sql.contains("LEFT JOIN \"commande\" ON \"commande\".\"_parent_id\" = \"client\".\"_id\""),
            "{sql}"
        );
        assert!(sql.contains("\"client\".\"nom\" AS \"client.nom\""), "{sql}");
        assert!(sql.ends_with("LIMIT 1000"), "{sql}");
    }

    #[test]
    fn test_visual_sql_filtre_et_tri() {
        let mut app = base_app();
        app.vq_filters.push(Filter {
            col: "commande.montant".into(),
            op: ">".into(),
            val: "1000".into(),
        });
        app.vq_order = Some("client.nom".into());
        app.vq_asc = false;
        let sql = app.build_visual_sql();
        assert!(sql.contains("WHERE \"commande\".\"montant\" > 1000"), "{sql}");
        assert!(sql.contains("ORDER BY \"client\".\"nom\" DESC"), "{sql}");
    }

    #[test]
    fn test_grille_critères_texte() {
        // Le texte de la grille devient un filtre
        let mut app = base_app();
        app.vq_crit.insert("client.nom".into(), "contient Fall".into());
        app.vq_crit.insert("commande.montant".into(), ">= 100".into());
        app.vq_crit.insert("client._id".into(), "est vide".into());
        app.sync_criteria();
        assert!(
            app.vq_filters
                .iter()
                .any(|f| f.col == "client.nom" && f.op == "contient" && f.val == "Fall")
        );
        assert!(
            app.vq_filters
                .iter()
                .any(|f| f.col == "commande.montant" && f.op == "≥" && f.val == "100")
        );
        assert!(
            app.vq_filters
                .iter()
                .any(|f| f.col == "client._id" && f.op == "est vide")
        );
        // Texte vide -> filtre retiré
        app.vq_crit.insert("client.nom".into(), String::new());
        app.sync_criteria();
        assert!(!app.vq_filters.iter().any(|f| f.col == "client.nom"));
    }

    #[test]
    fn test_visual_sql_croise_sans_liaison() {
        let mut app = base_app();
        app.joins.clear();
        let sql = app.build_visual_sql();
        assert!(sql.contains("CROSS JOIN \"commande\""), "{sql}");
    }
}
