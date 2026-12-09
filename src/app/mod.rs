//! État global de l'application, navigation et panneaux communs.
//! Répartition : onglets dans `tabs/`, logique de requête dans `query.rs`,
//! import en arrière-plan dans `import.rs`, widgets partagés dans
//! `widgets.rs`, persistance (base + dernière base ouverte) dans `db.rs`.
mod import;
mod query;
pub(crate) mod tabs;
mod widgets;

pub(crate) use query::{CvJoin, CvTable, JoinKind, JoinPayload, TablePayload, format_criteria, split_qualified};
pub(crate) use widgets::{export_csv, fmt_i, load_arabic_font, show_error, show_result, show_result_scroll, IfSelected};

use crate::db::{last_db_path, Db, QResult, save_last_db};
use eframe::egui;
use chrono::Local;
use std::sync::mpsc::Receiver;
use std::time::Instant;

/// Onglets principaux
#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Import,
    Donnees,
    Visuel,
    Sql,
}

/// Sous-onglets de la requête visuelle : résultat ou SQL généré
#[derive(Clone, Copy, PartialEq)]
enum VqView {
    Visuel,
    Donnees,
    Sql,
}

pub(crate) type ImportMsg = Result<(String, Vec<String>, usize), String>;

#[derive(Clone)]
pub(crate) struct Filter {
    pub(crate) col: String,
    pub(crate) op: String,
    pub(crate) val: String,
}

#[derive(Clone)]
pub(crate) struct TableInfo {
    pub name: String,
    pub rows: i64,
    pub cols: usize,
}

pub(crate) struct ImportJob {
    rx: ImportMsgReceiver,
    total: usize,
    done: usize,
}

type ImportMsgReceiver = Receiver<ImportMsg>;

const TABS: [(Tab, &str); 4] = [
    (Tab::Import, "Importer"),
    (Tab::Donnees, "Données"),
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
    /// Menu contextuel (clic droit) sur une liaison : (index, position)
    join_menu: Option<(usize, egui::Pos2)>,
    vq_crit: std::collections::BTreeMap<String, String>,
    /// Ligne « Regroupement » de la grille : "table.col" -> op (Regroupement/Compte/Somme/…)
    vq_group: std::collections::BTreeMap<String, String>,
    /// Exécution de la requête visuelle en arrière-plan
    vq_running: bool,
    vq_rx: Option<std::sync::mpsc::Receiver<Result<(QResult, String), String>>>,
    vq_view: VqView,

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
            join_menu: None,
            vq_crit: Default::default(),
            vq_group: Default::default(),
            vq_running: false,
            vq_rx: None,
            vq_view: VqView::Visuel,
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
}


// ---------------------------------------------------------------------------
// eframe
// ---------------------------------------------------------------------------

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_import();
        self.poll_vq(ctx);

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
        let mut app = App::new(&eframe::CreationContext::_new_kittest(egui::Context::default()));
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
            sql.contains("INNER JOIN \"commande\" ON \"commande\".\"_parent_id\" = \"client\".\"_id\""),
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
    fn test_regroupement_sous_requetes_distinct() {
        let app = base_app();
        let mut app = app;
        app.add_table_to_canvas("client");
        app.vq_group.insert("client.id".into(), "Regroupement".into());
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
        app.vq_group.insert("client.id".into(), "Regroupement".into());
        app.vq_group.insert("client.nom".into(), "Compte".into());
        let sql = app.build_visual_sql();
        assert!(sql.contains("COUNT"), "COUNT attendu dans : {sql}");
        assert!(sql.to_uppercase().contains("LIMIT 1000"));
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
    fn test_visual_sql_trois_types_de_liaison() {
        let mut app = base_app();
        app.joins[0].kind = JoinKind::Interne;
        assert!(app.build_visual_sql().contains("INNER JOIN"), "{:?}", app.build_visual_sql());
        app.joins[0].kind = JoinKind::Gauche;
        assert!(app.build_visual_sql().contains("LEFT JOIN"), "{:?}", app.build_visual_sql());
        app.joins[0].kind = JoinKind::Droite;
        assert!(app.build_visual_sql().contains("RIGHT JOIN"), "{:?}", app.build_visual_sql());
    }

    #[test]
    fn test_visual_sql_croise_sans_liaison() {
        let mut app = base_app();
        app.joins.clear();
        let sql = app.build_visual_sql();
        assert!(sql.contains("CROSS JOIN \"commande\""), "{sql}");
    }
}