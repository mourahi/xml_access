//! État global de l'application, navigation et panneaux communs.
//! Répartition : onglets dans `tabs/`, logique de requête dans `query.rs`,
//! import en arrière-plan dans `import.rs`, widgets partagés dans
//! `widgets.rs`, persistance (base + dernière base ouverte) dans `db.rs`.
mod import;
mod query;
pub(crate) mod tabs;
mod widgets;

pub(crate) use query::{
    format_criteria, split_qualified, CvJoin, CvTable, JoinKind, JoinPayload, TablePayload,
};
pub(crate) const VQ_DEFAULT_PAGE_SIZE: usize = 30;
pub(crate) const VQ_PREFETCH_ROWS: usize = 3;
pub(crate) const VQ_RESULT_ROW_HEIGHT: f32 = 28.0;
pub(crate) use widgets::{
    export_csv, load_arabic_font, show_error, show_result, show_result_grid, show_result_scroll,
    IfSelected,
};

use crate::db::{last_db_path, save_last_db, Db, QResult, SavedQuery};
use chrono::Local;
use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Instant;

/// Onglets principaux
#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Import,
    Visuel,
    Sql,
}

/// Vues de la requête visuelle : canevas, résultats ou SQL généré.
#[derive(Clone, Copy, PartialEq)]
enum VqView {
    Visuel,
    Resultats,
    Sql,
}

#[derive(Clone, Copy, PartialEq)]
enum VqSidebarTab {
    Tables,
    Requetes,
}

#[derive(Clone)]
enum PendingQueryAction {
    OpenSavedQuery(SavedQuery),
    ClearCanvas,
    OpenDatabase(PathBuf, Tab),
    CloseApplication,
}

pub(crate) enum ImportMsg {
    Imported {
        name: String,
        tables: Vec<String>,
        rows: usize,
    },
    Skipped(String),
    Failed(String),
}

#[derive(Clone)]
pub(crate) struct Filter {
    pub(crate) col: String,
    pub(crate) op: String,
    pub(crate) val: String,
}

#[derive(Clone)]
pub(crate) struct VqResult {
    pub(crate) data: QResult,
    pub(crate) has_more: bool,
    pub(crate) total_rows: i64,
}

#[derive(Clone)]
pub(crate) struct TableInfo {
    pub name: String,
    pub rows: i64,
    pub source_id: Option<i64>,
}

pub(crate) struct ImportJob {
    rx: ImportMsgReceiver,
    total: usize,
    done: usize,
    changed: bool,
}

type ImportMsgReceiver = Receiver<ImportMsg>;

const TABS: [(Tab, &str); 3] = [
    (Tab::Import, "Importer"),
    (Tab::Visuel, "Requête visuelle"),
    (Tab::Sql, "SQL"),
];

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
    open_table_tabs: Vec<String>,
    active_table_tab: Option<String>,

    // Requête visuelle (canevas style Access)
    canvas: Vec<CvTable>,
    joins: Vec<CvJoin>,
    show_internal_columns: bool,
    vq_filters: Vec<Filter>,
    vq_order: Option<String>,
    vq_asc: bool,
    vq_limit: Option<usize>,
    vq_page_size: usize,
    vq_has_more: bool,
    vq_append_page: bool,
    vq_sql: String,
    vq_sql_dirty: bool,
    vq_saved_sql: Option<String>,
    vq_res: Option<Result<VqResult, String>>,
    saved_queries: Vec<SavedQuery>,
    active_saved_query: Option<i64>,
    save_query_dialog: bool,
    save_query_name: String,
    refresh_query_cache: bool,
    selected_join: Option<usize>,
    /// Menu contextuel (clic droit) sur une liaison : (index, position)
    join_menu: Option<(usize, egui::Pos2)>,
    vq_crit: std::collections::BTreeMap<String, String>,
    /// Ligne « Regroupement » de la grille : "table.col" -> op (Regroupement/Compte/Somme/…)
    vq_group: std::collections::BTreeMap<String, String>,
    /// Exécution de la requête visuelle en arrière-plan
    vq_running: bool,
    vq_rx: Option<std::sync::mpsc::Receiver<Result<VqResult, String>>>,
    vq_view: VqView,
    vq_sidebar_tab: VqSidebarTab,
    csv_export_rx: Option<Receiver<Result<Option<PathBuf>, String>>>,
    pending_query_action: Option<PendingQueryAction>,
    allow_close_without_saving: bool,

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
            open_table_tabs: Vec::new(),
            active_table_tab: None,
            canvas: Vec::new(),
            joins: Vec::new(),
            show_internal_columns: false,
            vq_filters: vec![],
            vq_order: None,
            vq_asc: true,
            vq_limit: None,
            vq_page_size: VQ_DEFAULT_PAGE_SIZE,
            vq_has_more: false,
            vq_append_page: false,
            vq_sql: String::new(),
            vq_sql_dirty: false,
            vq_saved_sql: None,
            vq_res: None,
            saved_queries: Vec::new(),
            active_saved_query: None,
            save_query_dialog: false,
            save_query_name: String::new(),
            refresh_query_cache: false,
            selected_join: None,
            join_menu: None,
            vq_crit: Default::default(),
            vq_group: Default::default(),
            vq_running: false,
            vq_rx: None,
            vq_view: VqView::Visuel,
            vq_sidebar_tab: VqSidebarTab::Tables,
            csv_export_rx: None,
            pending_query_action: None,
            allow_close_without_saving: false,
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
        self.open_table_tabs.clear();
        self.active_table_tab = None;
        self.canvas.clear();
        self.joins.clear();
        self.selected_join = None;
        self.vq_filters.clear();
        self.vq_crit.clear();
        self.vq_group.clear();
        self.vq_order = None;
        self.vq_asc = true;
        self.vq_limit = None;
        self.vq_view = VqView::Visuel;
        self.vq_page_size = VQ_DEFAULT_PAGE_SIZE;
        self.vq_has_more = false;
        self.vq_append_page = false;
        self.vq_sql.clear();
        self.vq_sql_dirty = false;
        self.vq_saved_sql = None;
        self.vq_res = None;
        self.active_saved_query = None;
        self.refresh_query_cache = false;
        self.save_query_dialog = false;
        save_last_db(&db.path);
        self.db = Some(db);
        self.refresh_saved_queries();
        self.refresh_tables();
    }

    fn refresh_saved_queries(&mut self) {
        if let Some(db) = &self.db {
            match db.saved_queries() {
                Ok(queries) => self.saved_queries = queries,
                Err(error) => {
                    self.status = format!("Erreur de lecture des requêtes enregistrées : {error}")
                }
            }
        } else {
            self.saved_queries.clear();
        }
    }

    pub(crate) fn has_unsaved_query_changes(&self) -> bool {
        let current_sql = if self.vq_sql_dirty {
            self.vq_sql.trim().to_string()
        } else {
            self.build_visual_sql()
        };
        match self.vq_saved_sql.as_deref() {
            Some(saved_sql) => current_sql != saved_sql,
            None => !current_sql.trim().is_empty(),
        }
    }

    pub(crate) fn request_save_visual_query(&mut self) {
        if !self.has_unsaved_query_changes() {
            return;
        }
        if let Some(name) = self
            .active_saved_query
            .and_then(|id| self.saved_queries.iter().find(|query| query.id == id))
            .map(|query| query.name.clone())
        {
            self.save_query_name = name;
            self.save_visual_query();
        } else {
            self.save_query_name.clear();
            self.save_query_dialog = true;
        }
    }

    fn save_visual_query(&mut self) -> bool {
        if self.vq_sql_dirty {
            let sql = self.vq_sql.clone();
            if let Err(error) = self.apply_visual_sql(&sql) {
                self.status = format!("SQL non enregistré : {error}");
                return false;
            }
        }
        let sql = self.build_visual_sql();
        if sql.trim().is_empty() {
            self.status = "Ajoutez une requête au canevas avant de l'enregistrer.".into();
            return false;
        }
        let Some(db) = &self.db else {
            self.status = "Aucune base de données ouverte.".into();
            return false;
        };
        match db.save_query(&self.save_query_name, &sql) {
            Ok(id) => {
                self.active_saved_query = Some(id);
                self.vq_sql = sql;
                self.vq_sql_dirty = false;
                self.vq_saved_sql = Some(self.vq_sql.clone());
                self.vq_page_size = VQ_DEFAULT_PAGE_SIZE;
                self.vq_append_page = false;
                self.refresh_query_cache = true;
                self.refresh_saved_queries();
                self.save_query_dialog = false;
                self.status = format!("Requête « {} » enregistrée.", self.save_query_name.trim());
                if self.pending_query_action.is_none() {
                    self.run_visual();
                }
                true
            }
            Err(error) => {
                self.status = format!("Enregistrement impossible : {error}");
                false
            }
        }
    }

    fn open_saved_query(&mut self, query: &SavedQuery) {
        if let Err(error) = self.apply_visual_sql(&query.sql) {
            self.status = format!("Requête enregistrée non représentable : {error}");
            return;
        }
        self.active_saved_query = Some(query.id);
        self.vq_saved_sql = Some(self.build_visual_sql());
        self.refresh_query_cache = false;
        self.vq_page_size = VQ_DEFAULT_PAGE_SIZE;
        self.vq_append_page = false;
        self.run_visual();
    }

    pub(crate) fn request_open_saved_query(&mut self, query: SavedQuery, ctx: &egui::Context) {
        self.request_query_action(PendingQueryAction::OpenSavedQuery(query), ctx);
    }

    pub(crate) fn request_clear_visual_query(&mut self, ctx: &egui::Context) {
        self.request_query_action(PendingQueryAction::ClearCanvas, ctx);
    }

    fn request_database_switch(&mut self, path: PathBuf, tab: Tab, ctx: &egui::Context) {
        self.request_query_action(PendingQueryAction::OpenDatabase(path, tab), ctx);
    }

    fn request_query_action(&mut self, action: PendingQueryAction, ctx: &egui::Context) {
        if self.has_unsaved_query_changes() {
            self.pending_query_action = Some(action);
        } else {
            self.apply_query_action(action, ctx);
        }
    }

    fn apply_query_action(&mut self, action: PendingQueryAction, ctx: &egui::Context) {
        match action {
            PendingQueryAction::OpenSavedQuery(query) => self.open_saved_query(&query),
            PendingQueryAction::ClearCanvas => self.clear_visual_query(),
            PendingQueryAction::OpenDatabase(path, tab) => match Db::open(path) {
                Ok(db) => {
                    let description = if tab == Tab::Import {
                        "Nouvelle base"
                    } else {
                        "Base ouverte"
                    };
                    self.log(format!("{description} : {}", db.path.display()));
                    self.set_db(db);
                    self.tab = tab;
                }
                Err(error) => self.status = format!("Erreur : {error}"),
            },
            PendingQueryAction::CloseApplication => {
                self.allow_close_without_saving = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn clear_visual_query(&mut self) {
        self.canvas.clear();
        self.joins.clear();
        self.selected_join = None;
        self.vq_filters.clear();
        self.vq_crit.clear();
        self.vq_group.clear();
        self.vq_order = None;
        self.vq_asc = true;
        self.vq_limit = None;
        self.vq_sql.clear();
        self.vq_sql_dirty = false;
        self.vq_saved_sql = None;
        self.vq_page_size = VQ_DEFAULT_PAGE_SIZE;
        self.vq_has_more = false;
        self.vq_append_page = false;
        self.vq_res = None;
        self.active_saved_query = None;
        self.refresh_query_cache = false;
        self.vq_view = VqView::Visuel;
        self.save_query_dialog = false;
        self.status = "Requête vidée.".into();
    }

    pub(crate) fn invalidate_saved_query_caches(&mut self) {
        if let Some(db) = &self.db {
            if let Err(error) = db.invalidate_query_caches() {
                self.status = format!("Invalidation du cache des requêtes : {error}");
            }
        }
    }

    fn table_list_row(&self, ui: &mut egui::Ui, t: &TableInfo, selected: bool) -> egui::Response {
        let label = format!("{} ({})", t.name, t.rows);
        let mut resp = ui
            .horizontal(|ui| {
                if let Some(source_id) = t.source_id {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(12.0, 18.0), egui::Sense::hover());
                    ui.painter().circle_filled(
                        rect.center(),
                        4.0,
                        tabs::visual::xml_source_color(source_id),
                    );
                }
                ui.add(
                    egui::Button::selectable(selected, label)
                        .sense(egui::Sense::click_and_drag())
                        .truncate()
                        .min_size(egui::vec2(ui.available_width(), 26.0)),
                )
            })
            .inner;
        // Au survol : la liste des colonnes de la table
        if resp.hovered() {
            if let Some(db) = &self.db {
                let cols = db.visible_columns(&t.name);
                let columns = if cols.is_empty() {
                    "(aucune colonne)".to_string()
                } else {
                    cols.join("\n")
                };
                resp = resp.on_hover_text(columns);
            }
        }
        resp.on_hover_cursor(egui::CursorIcon::Grab)
    }

    pub(crate) fn tables_by_xml_source(&self) -> Vec<TableInfo> {
        let mut tables = self.tables.clone();
        tables.sort_by(|a, b| {
            a.source_id
                .cmp(&b.source_id)
                .then_with(|| a.name.cmp(&b.name))
        });
        tables
    }

    fn refresh_tables(&mut self) {
        if let Some(db) = &self.db {
            match db.tables() {
                Ok(list) => {
                    let sources = match db.table_xml_sources() {
                        Ok(sources) => sources,
                        Err(e) => {
                            self.status = format!("Erreur de lecture des sources XML : {e}");
                            return;
                        }
                    };
                    self.tables = list
                        .into_iter()
                        .map(|(name, rows, _cols)| {
                            let source_id = sources.get(&name).map(|(source_id, _)| *source_id);
                            TableInfo {
                                name,
                                rows,
                                source_id,
                            }
                        })
                        .collect();
                    self.open_table_tabs
                        .retain(|name| self.tables.iter().any(|table| table.name == *name));
                    if self
                        .active_table_tab
                        .as_ref()
                        .is_some_and(|name| !self.open_table_tabs.contains(name))
                    {
                        self.active_table_tab = None;
                    }
                    if !self.tables.is_empty()
                        && !self
                            .tables
                            .iter()
                            .any(|t| Some(&t.name) == self.sel_table.as_ref())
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
}

// ---------------------------------------------------------------------------
// eframe
// ---------------------------------------------------------------------------

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|input| input.viewport().close_requested())
            && !self.allow_close_without_saving
            && self.has_unsaved_query_changes()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending_query_action
                .get_or_insert(PendingQueryAction::CloseApplication);
        }

        self.poll_import();
        self.poll_vq(ctx);
        self.poll_csv_export(ctx);

        // Titre de la fenêtre
        if let Some(db) = &self.db {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                "massar_xml — {}",
                db.name()
            )));
        }

        if self.job.is_none() {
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
                Tab::Visuel => self.ui_visual(ctx),
                Tab::Sql => {
                    egui::CentralPanel::default().show(ctx, |ui| self.ui_sql(ctx, ui));
                }
            }
        }

        if let Some(job) = &self.job {
            let progress = job.done as f32 / job.total.max(1) as f32;
            egui::Modal::new(egui::Id::new("xml_import_lock"))
                .backdrop_color(egui::Color32::from_black_alpha(150))
                .show(ctx, |ui| {
                    ui.set_min_width(320.0);
                    ui.heading("Import XML en cours");
                    ui.add_space(8.0);
                    ui.add(
                        egui::ProgressBar::new(progress)
                            .text(format!("{} / {} fichier(s)", job.done, job.total)),
                    );
                    ui.add_space(4.0);
                    ui.label("L'application est verrouillée jusqu'à la fin de l'import.");
                });
        }

        self.show_query_dialogs(ctx);
    }
}

impl App {
    fn show_query_dialogs(&mut self, ctx: &egui::Context) {
        if self.save_query_dialog {
            let mut save = false;
            let mut cancel = false;
            egui::Modal::new(egui::Id::new("save_visual_query")).show(ctx, |ui| {
                ui.set_min_width(320.0);
                ui.heading("Enregistrer la requête");
                ui.label("Nom de la requête :");
                let name = ui.add(
                    egui::TextEdit::singleline(&mut self.save_query_name)
                        .desired_width(300.0)
                        .hint_text("Ex. Élèves par établissement"),
                );
                name.request_focus();
                ui.horizontal(|ui| {
                    save = ui.button("Enregistrer").clicked()
                        || (name.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                    cancel = ui.button("Annuler").clicked();
                });
            });
            if save && self.save_visual_query() {
                if let Some(action) = self.pending_query_action.take() {
                    self.apply_query_action(action, ctx);
                }
            } else if cancel {
                self.save_query_dialog = false;
            }
        }

        if self.pending_query_action.is_none() || self.save_query_dialog {
            return;
        }

        let mut save = false;
        let mut discard = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("unsaved_visual_query")).show(ctx, |ui| {
            ui.set_min_width(360.0);
            ui.heading("Modifications non enregistrées");
            ui.label("Voulez-vous enregistrer les modifications de cette requête ?");
            ui.horizontal(|ui| {
                save = ui.button("Enregistrer").clicked();
                discard = ui.button("Ignorer").clicked();
                cancel = ui.button("Annuler").clicked();
            });
        });

        if save {
            let query_name = self
                .active_saved_query
                .and_then(|id| self.saved_queries.iter().find(|query| query.id == id))
                .map(|query| query.name.clone());
            if let Some(name) = query_name {
                self.save_query_name = name;
                if self.save_visual_query() {
                    if let Some(action) = self.pending_query_action.take() {
                        self.apply_query_action(action, ctx);
                    }
                }
            } else {
                self.save_query_name.clear();
                self.save_query_dialog = true;
            }
        } else if discard {
            if let Some(action) = self.pending_query_action.take() {
                self.apply_query_action(action, ctx);
            }
        } else if cancel {
            self.pending_query_action = None;
        }
    }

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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::import_xml;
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
        let mut app = App::new(&eframe::CreationContext::_new_kittest(
            egui::Context::default(),
        ));
        app.db = Some(base_db());
        app.refresh_tables();
        app.add_table_to_canvas("client");
        app.add_table_to_canvas("commande");
        for t in &mut app.canvas {
            t.checked = vec![true; t.cols.len()];
        }
        app.joins.clear(); // enlever la liaison automatique
        app.joins.push(CvJoin {
            a: ("commande".into(), "_parent_id".into()),
            b: ("client".into(), "_id".into()),
            kind: JoinKind::Gauche,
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
        harness.state_mut().show_internal_columns = true;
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
            ra.top()
                .total_cmp(&rb.top())
                .then(ra.left().total_cmp(&rb.left()))
        });
        ids.sort_by(|a, b| {
            let (ra, rb) = (a.rect(), b.rect());
            ra.top()
                .total_cmp(&rb.top())
                .then(ra.left().total_cmp(&rb.left()))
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
                (j.a.0 == "commande"
                    && j.a.1 == "_parent_id"
                    && j.b.0 == "client"
                    && j.b.1 == "_id")
                    || (j.b.0 == "commande"
                        && j.b.1 == "_parent_id"
                        && j.a.0 == "client"
                        && j.a.1 == "_id")
            }),
            "liaison attendue"
        );
        let sql = app.build_visual_sql();
        assert!(
            sql.contains(
                "LEFT JOIN \"commande\" ON \"commande\".\"_parent_id\" = \"client\".\"_id\""
            ),
            "{sql}"
        );
    }

    #[test]
    fn test_kittest_double_clic_table_ouvre_un_onglet_sans_canevas() {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1280.0, 800.0))
            .with_step_dt(0.01)
            .build_eframe(|cc| App::new(cc));
        let db = base_db();
        let app = harness.state_mut();
        app.db = Some(db);
        app.refresh_tables();
        app.tab = Tab::Visuel;
        harness.run_steps(12);

        let table = harness.get_by_label_contains("client");
        table.click();
        table.click();
        harness.run_steps(2);

        let app = harness.state();
        assert_eq!(app.active_table_tab.as_deref(), Some("client"));
        assert!(app.open_table_tabs.iter().any(|name| name == "client"));
        assert!(app.canvas.is_empty());
    }

    #[test]
    fn test_kittest_onglets_horizontaux_de_la_liste_laterale() {
        let mut harness = kittest_harness!();
        harness.run_steps(12);

        assert!(harness.state().vq_sidebar_tab == VqSidebarTab::Tables);
        harness.get_by_label_contains("Requêtes").click();
        harness.run_steps(2);

        assert!(harness.state().vq_sidebar_tab == VqSidebarTab::Requetes);
    }

    #[test]
    fn test_kittest_deplacer_boite_et_cocher_colonne() {
        let mut harness = kittest_harness!();
        harness.run_steps(12);
        // Déposer les tables depuis la liste sur le canevas
        for (label, target) in [
            ("client", egui::pos2(380.0, 240.0)),
            ("commande", egui::pos2(640.0, 240.0)),
        ] {
            let item = harness.get_by_label_contains(label);
            let start = item.rect().center();
            harness.drag_at(start);
            harness.step();
            harness.hover_at((start.to_vec2() + target.to_vec2()).to_pos2() / 2.0);
            harness.step();
            harness.hover_at(target);
            harness.step();
            harness.drop_at(target);
            harness.run_steps(12);
        }
        // cocher "nom" de client en cliquant sur son libellé
        let mut noms: Vec<_> = harness
            .get_all_by_label_contains("nom")
            .filter(|n| n.rect().center().x < 800.0)
            .collect();
        noms.sort_by(|a, b| {
            a.rect()
                .top()
                .total_cmp(&b.rect().top())
                .then(a.rect().left().total_cmp(&b.rect().left()))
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
            a.rect()
                .top()
                .total_cmp(&b.rect().top())
                .then(a.rect().left().total_cmp(&b.rect().left()))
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
            sql.contains(
                "LEFT JOIN \"commande\" ON \"commande\".\"_parent_id\" = \"client\".\"_id\""
            ),
            "{sql}"
        );
        assert!(
            sql.contains("\"client\".\"nom\" AS \"client.nom\""),
            "{sql}"
        );
        assert!(!sql.contains("LIMIT"), "{sql}");
    }

    #[test]
    fn unsaved_query_changes_are_compared_with_the_saved_sql() {
        let mut app = base_app();
        let saved_sql = app.build_visual_sql();
        app.vq_saved_sql = Some(saved_sql);

        assert!(!app.has_unsaved_query_changes());
        app.vq_limit = Some(5);
        assert!(app.has_unsaved_query_changes());
        app.vq_limit = None;
        assert!(!app.has_unsaved_query_changes());

        app.vq_sql_dirty = true;
        app.vq_sql.push_str(" -- modification");
        assert!(app.has_unsaved_query_changes());
    }

    #[test]
    fn clearing_a_modified_query_waits_for_a_decision() {
        let mut app = base_app();
        app.vq_saved_sql = Some(app.build_visual_sql());
        app.vq_limit = Some(5);

        app.request_clear_visual_query(&egui::Context::default());

        assert!(app.pending_query_action.is_some());
        assert!(!app.canvas.is_empty());
    }

    #[test]
    fn opening_another_saved_query_waits_for_a_decision() {
        let mut app = base_app();
        app.vq_saved_sql = Some(app.build_visual_sql());
        app.vq_limit = Some(5);
        let target = SavedQuery {
            id: 42,
            name: "Autre requête".into(),
            sql: app.build_visual_sql(),
        };

        app.request_open_saved_query(target, &egui::Context::default());

        assert!(app.pending_query_action.is_some());
        assert_eq!(app.vq_limit, Some(5));
    }

    #[test]
    fn saving_a_new_query_requests_its_name() {
        let mut app = base_app();

        app.request_save_visual_query();

        assert!(app.save_query_dialog);
        assert!(app.save_query_name.is_empty());
    }

    #[test]
    fn saving_a_modified_saved_query_replaces_its_sql() {
        let mut app = base_app();
        let original_sql = app.build_visual_sql();
        let id = app
            .db
            .as_ref()
            .unwrap()
            .save_query("Ma requête", &original_sql)
            .unwrap();
        app.saved_queries = app.db.as_ref().unwrap().saved_queries().unwrap();
        app.active_saved_query = Some(id);
        app.vq_saved_sql = Some(original_sql);
        app.vq_limit = Some(5);
        app.save_query_name = "Ma requête".into();
        app.pending_query_action = Some(PendingQueryAction::ClearCanvas);
        let updated_sql = app.build_visual_sql();

        assert!(app.save_visual_query());

        let queries = app.db.as_ref().unwrap().saved_queries().unwrap();
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].sql, updated_sql);
        assert_eq!(app.vq_saved_sql.as_deref(), Some(updated_sql.as_str()));
    }

    #[test]
    fn test_colonnes_internes_cachees_mais_utilisables_en_jointure() {
        let app = base_app();
        let client_columns = app.db.as_ref().unwrap().columns("client");
        let visible_columns = app.db.as_ref().unwrap().visible_columns("client");
        assert!(client_columns.iter().any(|column| column == "_id"));
        assert!(!visible_columns.iter().any(|column| column == "_id"));
        assert!(!visible_columns.iter().any(|column| column == "_parent_id"));

        let sql = app.build_visual_sql();
        let select = sql.lines().next().unwrap();
        assert!(!select.contains("client._id"));
        assert!(!select.contains("commande._parent_id"));
        assert!(sql.contains("\"commande\".\"_parent_id\" = \"client\".\"_id\""));
    }

    #[test]
    fn test_sql_modifie_est_applique_au_canevas() {
        let mut app = base_app();
        let sql = r#"SELECT "client"."nom" AS "client.nom"
            FROM "client"
            WHERE "client"."nom" = 'Fall'
            ORDER BY "client"."nom" DESC
            LIMIT 17"#;

        app.apply_visual_sql(sql).unwrap();

        assert_eq!(app.canvas.len(), 1);
        assert_eq!(app.canvas[0].name, "client");
        assert_eq!(app.vq_limit, Some(17));
        assert_eq!(app.vq_order.as_deref(), Some("client.nom"));
        assert!(!app.vq_asc);
        assert_eq!(app.vq_filters.len(), 1);
        assert_eq!(app.vq_filters[0].val, "Fall");
        assert!(app.canvas[0]
            .cols
            .iter()
            .zip(&app.canvas[0].checked)
            .any(|(column, checked)| column == "nom" && *checked));
        assert_eq!(app.build_visual_sql(), app.vq_sql);
    }

    #[test]
    fn test_sql_visuel_sans_limit_est_accepte() {
        let mut app = base_app();
        let sql = r#"SELECT "client"."nom" AS "client.nom" FROM "client""#;

        app.apply_visual_sql(sql).unwrap();

        assert_eq!(app.vq_limit, None);
        assert!(!app.build_visual_sql().contains("LIMIT"));
    }

    #[test]
    fn test_resultats_visuels_sont_charges_progressivement_sans_limit_sql() {
        let mut app = base_app();
        {
            let db = app.db.as_mut().unwrap();
            let transaction = db.conn.transaction().unwrap();
            for index in 0..600 {
                transaction
                    .execute(
                        "INSERT INTO client (nom) VALUES (?1)",
                        [format!("Nom {index:04}")],
                    )
                    .unwrap();
            }
            transaction.commit().unwrap();
        }
        app.apply_visual_sql(
            r#"SELECT "client"."nom" AS "client.nom" FROM "client" ORDER BY "client"."nom""#,
        )
        .unwrap();
        let ctx = egui::Context::default();

        let wait_for_page = |app: &mut App| {
            for _ in 0..600 {
                app.poll_vq(&ctx);
                if !app.vq_running {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(!app.vq_running, "le chargement doit se terminer");
        };

        app.run_visual();
        wait_for_page(&mut app);
        let Some(Ok(result)) = &app.vq_res else {
            panic!("la première tranche doit contenir un résultat");
        };
        assert_eq!(result.total_rows, 602);
        assert_eq!(result.data.rows.len(), VQ_DEFAULT_PAGE_SIZE);
        assert!(result.has_more);

        while app.vq_has_more {
            app.load_next_visual_page();
            wait_for_page(&mut app);
        }

        let Some(Ok(result)) = &app.vq_res else {
            panic!("le résultat chargé doit rester disponible");
        };
        assert_eq!(result.total_rows, 602);
        assert_eq!(result.data.rows.len(), 602);
        assert!(!result.has_more);
    }

    #[test]
    fn test_sql_non_representable_ne_modifie_pas_le_canevas() {
        let mut app = base_app();
        let previous_sql = app.build_visual_sql();
        let previous_tables: Vec<_> = app.canvas.iter().map(|table| table.name.clone()).collect();

        assert!(app.apply_visual_sql("DELETE FROM client").is_err());

        assert_eq!(
            app.canvas
                .iter()
                .map(|table| table.name.clone())
                .collect::<Vec<_>>(),
            previous_tables
        );
        assert_eq!(app.build_visual_sql(), previous_sql);
    }

    #[test]
    fn test_sql_genere_avec_sous_requetes_se_synchronise() {
        let mut app = base_app();
        for table in &app.canvas {
            for (column, checked) in table.cols.iter().zip(&table.checked) {
                if *checked && !crate::db::is_internal_column(column) {
                    app.vq_group
                        .insert(format!("{}.{}", table.name, column), "Regroupement".into());
                }
            }
        }
        let sql = app.build_visual_sql();
        assert!(sql.contains("SELECT DISTINCT"));

        app.apply_visual_sql(&sql).unwrap();

        assert!(app.build_visual_sql().contains("SELECT DISTINCT"));
        assert_eq!(app.joins.len(), 1);
    }

    #[test]
    fn test_sql_edite_a_trois_tables_met_a_jour_le_canevas() {
        let mut app = base_app();
        app.db
            .as_ref()
            .unwrap()
            .conn
            .execute_batch(
                "CREATE TABLE Z_MIL (CD_MIL TEXT, LA_MIL TEXT);
                 CREATE TABLE Z_com (CD_MIL TEXT, cd_com TEXT, la_com TEXT);
                 CREATE TABLE Z_etab (CD_COM TEXT, CD_ETAB TEXT, NOM_ETABA TEXT);",
            )
            .unwrap();
        let sql = r#"SELECT "Z_MIL"."LA_MIL" AS "Z_MIL.LA_MIL",
                "Z_com"."la_com" AS "Z_com.la_com",
                "Z_etab"."CD_ETAB" AS "Z_etab.CD_ETAB",
                "Z_etab"."NOM_ETABA" AS "Z_etab.NOM_ETABA"
            FROM (SELECT DISTINCT "CD_MIL", "LA_MIL" FROM "Z_MIL") AS "Z_MIL"
            LEFT JOIN (SELECT DISTINCT "CD_MIL", "cd_com", "la_com" FROM "Z_com") AS "z_com"
                ON "z_com"."CD_MIL" = "Z_MIL"."CD_MIL"
            LEFT JOIN (SELECT DISTINCT "CD_COM", "CD_ETAB", "NOM_ETABA" FROM "Z_etab") AS "z_etab"
                ON "z_etab"."CD_COM" = "z_com"."cd_com"
            GROUP BY "Z_MIL"."LA_MIL", "Z_com"."la_com",
                "Z_etab"."CD_ETAB", "Z_etab"."NOM_ETABA""#;

        app.apply_visual_sql(sql).unwrap();

        assert_eq!(
            app.canvas
                .iter()
                .map(|table| table.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Z_MIL", "Z_com", "Z_etab"]
        );
        assert_eq!(app.joins.len(), 2);
        assert_eq!(app.joins[1].a, ("Z_etab".into(), "CD_COM".into()));
        assert_eq!(app.vq_group.len(), 4);
        assert_eq!(app.vq_limit, None);
        assert!(!app.build_visual_sql().contains("LIMIT"));
    }

    #[test]
    fn test_sql_genere_avec_criteres_se_synchronise() {
        let mut app = base_app();
        app.vq_filters = vec![
            Filter {
                col: "client.nom".into(),
                op: "est vide".into(),
                val: String::new(),
            },
            Filter {
                col: "commande.montant".into(),
                op: ">".into(),
                val: "10".into(),
            },
            Filter {
                col: "client.nom".into(),
                op: "contient".into(),
                val: "Fall".into(),
            },
        ];
        let sql = app.build_visual_sql();

        app.apply_visual_sql(&sql).unwrap();

        assert!(app
            .vq_filters
            .iter()
            .any(|filter| filter.col == "client.nom" && filter.op == "est vide"));
        assert!(app.vq_filters.iter().any(|filter| {
            filter.col == "commande.montant" && filter.op == ">" && filter.val == "10"
        }));
        assert!(app.vq_filters.iter().any(|filter| {
            filter.col == "client.nom" && filter.op == "contient" && filter.val == "Fall"
        }));
    }

    #[test]
    fn test_sql_genere_avec_having_se_synchronise() {
        let mut app = base_app();
        app.vq_group.insert("client.nom".into(), "Compte".into());
        app.vq_filters.push(Filter {
            col: "client.nom".into(),
            op: ">".into(),
            val: "1".into(),
        });
        let sql = app.build_visual_sql();
        assert!(sql.contains("HAVING COUNT"));
        assert!(!sql.contains("WHERE COUNT"));

        app.apply_visual_sql(&sql).unwrap();

        assert_eq!(
            app.vq_group.get("client.nom").map(String::as_str),
            Some("Compte")
        );
        assert!(app
            .vq_filters
            .iter()
            .any(|filter| { filter.col == "client.nom" && filter.op == ">" && filter.val == "1" }));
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
        assert!(
            sql.contains("WHERE \"commande\".\"montant\" > 1000"),
            "{sql}"
        );
        assert!(sql.contains("ORDER BY \"client\".\"nom\" DESC"), "{sql}");
    }

    #[test]
    fn test_regroupement_sous_requetes_distinct() {
        let app = base_app();
        let mut app = app;
        app.add_table_to_canvas("client");
        app.vq_group
            .insert("client.id".into(), "Regroupement".into());
        let sql = app.build_visual_sql();
        assert!(
            sql.contains("SELECT DISTINCT"),
            "sous-requête DISTINCT attendue dans :\n{sql}"
        );
        assert!(sql.contains("GROUP BY"), "GROUP BY attendu dans :\n{sql}");
    }

    #[test]
    fn test_regroupement_sql() {
        let app = base_app();
        let mut app = app;
        app.add_table_to_canvas("client");
        app.vq_group
            .insert("client.id".into(), "Regroupement".into());
        app.vq_group.insert("client.nom".into(), "Compte".into());
        let sql = app.build_visual_sql();
        assert!(sql.contains("COUNT"), "COUNT attendu dans : {sql}");
        assert!(!sql.to_uppercase().contains("LIMIT"));
    }

    #[test]
    fn test_grille_critères_texte() {
        // Le texte de la grille devient un filtre
        let mut app = base_app();
        app.vq_crit
            .insert("client.nom".into(), "contient Fall".into());
        app.vq_crit
            .insert("commande.montant".into(), ">= 100".into());
        app.vq_crit.insert("client._id".into(), "est vide".into());
        app.sync_criteria();
        assert!(app
            .vq_filters
            .iter()
            .any(|f| f.col == "client.nom" && f.op == "contient" && f.val == "Fall"));
        assert!(app
            .vq_filters
            .iter()
            .any(|f| f.col == "commande.montant" && f.op == "≥" && f.val == "100"));
        assert!(app
            .vq_filters
            .iter()
            .any(|f| f.col == "client._id" && f.op == "est vide"));
        // Texte vide -> filtre retiré
        app.vq_crit.insert("client.nom".into(), String::new());
        app.sync_criteria();
        assert!(!app.vq_filters.iter().any(|f| f.col == "client.nom"));
    }

    #[test]
    fn test_criteres_sql_standard_is_not_null_et_chaine_vide() {
        let mut app = base_app();
        app.vq_crit
            .insert("client.nom".into(), "IS NOT NULL AND <> ''".into());
        app.sync_criteria();

        assert!(app
            .vq_filters
            .iter()
            .any(|filter| filter.col == "client.nom" && filter.op == "n'est pas vide"));
        let sql = app.build_visual_sql();
        assert!(sql.contains("IS NOT NULL"));
        assert!(sql.contains("<> ''"));

        app.vq_crit
            .insert("client.nom".into(), "IS NOT NULL".into());
        app.sync_criteria();
        let sql = app.build_visual_sql();
        assert!(sql.contains("\"client\".\"nom\" IS NOT NULL"));
        assert!(!sql.contains("<> ''"));
    }

    #[test]
    fn test_visual_sql_trois_types_de_liaison() {
        let mut app = base_app();
        app.joins[0].kind = JoinKind::Interne;
        assert!(
            app.build_visual_sql().contains("INNER JOIN"),
            "{:?}",
            app.build_visual_sql()
        );
        app.joins[0].kind = JoinKind::Gauche;
        assert!(
            app.build_visual_sql().contains("LEFT JOIN"),
            "{:?}",
            app.build_visual_sql()
        );
        app.joins[0].kind = JoinKind::Droite;
        assert!(
            app.build_visual_sql().contains("RIGHT JOIN"),
            "{:?}",
            app.build_visual_sql()
        );
    }

    #[test]
    fn test_visual_sql_croise_sans_liaison() {
        let mut app = base_app();
        app.joins.clear();
        let sql = app.build_visual_sql();
        assert!(sql.contains("CROSS JOIN \"commande\""), "{sql}");
    }
}
