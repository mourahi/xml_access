//! Logique de la requête visuelle (canevas style Access) : structures du
//! modèle, génération du SQL, critères de la grille et liaisons automatiques.
use eframe::egui;
use crate::db::quote_ident;
use crate::app::App;
use super::{Filter, VqView};



/// Table posée sur le canevas de la requête visuelle
#[derive(Clone)]
pub(crate) struct CvTable {
    pub(crate) name: String,
    pub(crate) pos: egui::Vec2,
    pub(crate) cols: Vec<String>,
    pub(crate) checked: Vec<bool>,
}


/// Type de liaison, comme dans MS Access (propriétés de la liaison)
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JoinKind {
    /// 1 — Uniquement les lignes où les champs joints sont égaux (par défaut)
    Interne,
    /// 2 — Tous les enregistrements de gauche + les correspondances de droite
    Gauche,
    /// 3 — Tous les enregistrements de droite + les correspondances de gauche
    Droite,
}


impl JoinKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            JoinKind::Interne => "Correspondances uniquement",
            JoinKind::Gauche => "Tous de gauche + correspondances",
            JoinKind::Droite => "Tous de droite + correspondances",
        }
    }
    pub(crate) fn sql(self) -> &'static str {
        match self {
            JoinKind::Interne => "INNER JOIN",
            JoinKind::Gauche => "LEFT JOIN",
            JoinKind::Droite => "RIGHT JOIN",
        }
    }
    pub(crate) const ALL: [JoinKind; 3] = [JoinKind::Interne, JoinKind::Gauche, JoinKind::Droite];
}


/// Liaison (jointure) entre deux colonnes de deux tables
#[derive(Clone, PartialEq)]
pub(crate) struct CvJoin {
    pub(crate) a: (String, String),
    pub(crate) b: (String, String),
    pub(crate) kind: JoinKind,
}

#[derive(Clone)]
pub(crate) struct TablePayload(pub String);

#[derive(Clone)]
pub(crate) struct JoinPayload {
    pub table: String,
    pub col: String,
}

impl App {
    pub(crate) fn build_visual_sql(&self) -> String {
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
        // Avec un regroupement sans agrégat, on peut dédupliquer chaque table
        // (clés de liaison + colonnes cochées) : le résultat est identique et la
        // jointure n'explose plus en millions de lignes.
        let grouped_pur = self.vq_group.values().any(|op| !op.is_empty())
            && !self
                .vq_group
                .values()
                .any(|op| !op.is_empty() && op != "Regroupement")
            && !sels.is_empty();
        let mut refs: std::collections::BTreeMap<String, String> = Default::default();
        for t in &self.canvas {
            if !grouped_pur {
                refs.insert(t.name.clone(), q(&t.name));
                continue;
            }
            let mut cols: Vec<String> = Vec::new();
            for j in &self.joins {
                if j.a.0 == t.name && !cols.contains(&j.a.1) {
                    cols.push(j.a.1.clone());
                }
                if j.b.0 == t.name && !cols.contains(&j.b.1) {
                    cols.push(j.b.1.clone());
                }
            }
            for (c, on) in t.cols.iter().zip(&t.checked) {
                if *on && !cols.contains(c) {
                    cols.push(c.clone());
                }
            }
            if cols.is_empty() {
                refs.insert(t.name.clone(), q(&t.name));
            } else {
                let cl = cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
                refs.insert(
                    t.name.clone(),
                    format!("(SELECT DISTINCT {} FROM {}) AS {}", cl, q(&t.name), q(&t.name)),
                );
            }
        }
        let mut sql = format!("SELECT {select}\nFROM {}", refs[&self.canvas[0].name]);

        // JOINs : on part de la 1re table et on attache les tables reliées
        let mut included: Vec<String> = vec![self.canvas[0].name.clone()];
        let mut rest: Vec<usize> = (1..self.canvas.len()).collect();
        while !rest.is_empty() {
            let mut pick: Option<(usize, String, JoinKind)> = None;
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
                        pick = Some((ri, cd, j.kind));
                        break;
                    }
                }
                if pick.is_some() {
                    break;
                }
            }
            match pick {
                Some((ri, cond, kind)) => {
                    let t = &self.canvas[rest.remove(ri)];
                    included.push(t.name.clone());
                    sql.push_str(&format!(
                        "\n{} {} ON {}",
                        kind.sql(),
                        refs[&t.name],
                        cond
                    ));
                }
                None => break,
            }
        }
        // Tables non reliées : produit cartésien
        for ti in rest {
            sql.push_str(&format!("\nCROSS JOIN {}", refs[&self.canvas[ti].name]));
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

        // GROUP BY / agrégats (ligne « Regroupement » de la grille)
        // Regroupement dès qu'au moins une opération est choisie dans la ligne « Regroupement »
        let grouped = self.vq_group.values().any(|op| !op.is_empty());
        if grouped && !sels.is_empty() {
            // Refaire le SELECT avec les expressions d'agrégat
            let mut sels2 = Vec::new();
            let mut groups = Vec::new();
            for t in &self.canvas {
                for (c, on) in t.cols.iter().zip(&t.checked) {
                    if *on {
                        let key = format!("{}.{}", t.name, c);
                        let col = format!("{}.{}", q(&t.name), q(c));
                        let op = self.vq_group.get(&key).cloned().unwrap_or_default();
                        match op.as_str() {
                            "Compte" => sels2.push(format!("COUNT({col}) AS \"{key}\"")),
                            "Somme" => sels2.push(format!("SUM({col}) AS \"{key}\"")),
                            "Minimum" | "Premier" => {
                                sels2.push(format!("MIN({col}) AS \"{key}\""))
                            }
                            "Maximum" | "Dernier" => {
                                sels2.push(format!("MAX({col}) AS \"{key}\""))
                            }
                            _ => {
                                // Regroupement ou vide → colonne de regroupement
                                sels2.push(format!("{col} AS \"{key}\""));
                                groups.push(col);
                            }
                        }
                    }
                }
            }
            let sel2 = if sels2.is_empty() {
                select
            } else {
                sels2.join(", ")
            };
            // Remplacer le SELECT du début
            let after_from = sql.find("\nFROM").unwrap_or(0);
            sql = format!("SELECT {sel2}{}", &sql[after_from..]);
            if !groups.is_empty() {
                sql.push_str(&format!("\nGROUP BY {}", groups.join(", ")));
            }
            // HAVING : critères posés sur des colonnes agrégées
            let mut haves = Vec::new();
            for f in &self.vq_filters {
                if !f.col.contains('.') {
                    continue;
                }
                let op = self
                    .vq_group
                    .get(&f.col)
                    .cloned()
                    .unwrap_or_default();
                if op.is_empty() || op == "Regroupement" {
                    continue;
                }
                let (tn, cn) = split_qualified(&f.col);
                let col = format!("{}.{}", q(&tn), q(&cn));
                let num = f.val.trim().parse::<f64>().is_ok() && !f.val.trim().is_empty();
                let lit = if num {
                    f.val.trim().to_string()
                } else {
                    format!("'{}'", f.val.trim().replace('\'', "''"))
                };
                let expr = match op.as_str() {
                    "Compte" => format!("COUNT({col})"),
                    "Somme" => format!("SUM({col})"),
                    "Minimum" | "Premier" => format!("MIN({col})"),
                    _ => format!("MAX({col})"),
                };
                match f.op.as_str() {
                    "=" => haves.push(format!("{expr} = {lit}")),
                    "≠" => haves.push(format!("{expr} != {lit}")),
                    ">" => haves.push(format!("{expr} > {lit}")),
                    "<" => haves.push(format!("{expr} < {lit}")),
                    "≥" => haves.push(format!("{expr} >= {lit}")),
                    "≤" => haves.push(format!("{expr} <= {lit}")),
                    _ => {}
                }
            }
            if !haves.is_empty() {
                sql.push_str(&format!("\nHAVING {}", haves.join("\n  AND ")));
            }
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

    pub(crate) fn sync_criteria(&mut self) {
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

    /// Lance l'exécution en arrière-plan (l'interface reste réactive)
    pub(crate) fn run_visual(&mut self) {
        if self.canvas.is_empty() {
            self.status = "Glissez au moins une table dans le canevas.".into();
            return;
        }
        if self.vq_running {
            return; // une exécution est déjà en cours
        }
        self.vq_sql = self.build_visual_sql();
        let Some(db) = &self.db else { return };
        let path = db.path.clone();
        let sql = self.vq_sql.clone();
        let limit = self.vq_limit.max(1);
        let (tx, rx) = std::sync::mpsc::channel();
        self.vq_rx = Some(rx);
        self.vq_running = true;
        self.status = "Exécution de la requête…".into();
        // Colonnes de liaison : on créera les index manquants avant d'exécuter
        let names: Vec<String> = db.tables().map(|ts| ts.into_iter().map(|t| t.0).collect()).unwrap_or_default();
        let mut jc: Vec<(String, String)> = Vec::new();
        for j in &self.joins {
            for k in [j.a.clone(), j.b.clone()] {
                if names.iter().any(|n| n == &k.0) && !jc.contains(&k) {
                    jc.push(k);
                }
            }
        }
        std::thread::spawn(move || {
            let res = (|| {
                let conn = rusqlite::Connection::open(&path).map_err(|e| e.to_string())?;
                let _ = conn.pragma_update(None, "temp_store", "MEMORY");
                let _ = conn.pragma_update(None, "cache_size", -200_000);
                let _ = conn.pragma_update(None, "mmap_size", 1_073_741_824);
                // Index sur les colonnes de liaison (une seule fois par colonne)
                let mut idx_ok = 0usize;
                for (t, c) in &jc {
                    let safe: String = t.chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' }).collect();
                    let safe_c: String = c.chars().map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' }).collect();
                    let stmt = format!(
                        "CREATE INDEX IF NOT EXISTS \"idx_{}_{}\" ON {}({})",
                        safe,
                        safe_c,
                        crate::db::quote_ident(t),
                        crate::db::quote_ident(c)
                    );
                    if conn.execute_batch(&stmt).is_ok() {
                        idx_ok += 1;
                    }
                }
                let (res, msg) = crate::db::run_sql_conn(&conn, &sql, limit)?;
                Ok((res, format!("{} · index de liaison vérifiés : {}", msg, idx_ok)))
            })();
            let _ = tx.send(res);
        });
    }

    /// Relève le résultat de l'exécution d'arrière-plan (appelé à chaque trame)
    pub(crate) fn poll_vq(&mut self, ctx: &egui::Context) {
        if !self.vq_running {
            return;
        }
        let mut done = None;
        if let Some(rx) = &self.vq_rx {
            if let Ok(res) = rx.try_recv() {
                done = Some(res);
            }
        }
        if let Some(res) = done {
            self.vq_running = false;
            self.vq_rx = None;
            self.vq_res = Some(res);
            self.vq_view = VqView::Donnees;
        }
        if self.vq_running {
            ctx.request_repaint();
        }
    }

    pub(crate) fn add_table_to_canvas_at(&mut self, name: &str, pos: Option<egui::Vec2>) {
        if self.canvas.iter().any(|t| t.name == name) {
            return;
        }
        let Some(db) = &self.db else { return };
        let cols = db.columns(name);
        if cols.is_empty() {
            self.status = format!("Table « {name} » introuvable ou vide.");
            return;
        }
        let idx = self.canvas.len();
        let pos = pos
            .unwrap_or(egui::vec2(16.0 + (idx % 4) as f32 * 215.0, 34.0 + (idx / 4) as f32 * 210.0));
        self.canvas.push(CvTable {
            name: name.to_string(),
            pos: pos.max(egui::Vec2::ZERO).min(egui::vec2(10_000.0, 10_000.0)),
            checked: vec![false; cols.len()],
            cols,
        });
        // Les liaisons se créent à la main : glisser d'une colonne à une autre.
                self.status = format!("Table « {name} » posée sur le canevas.");
    }

    /// Coche/décoche une colonne ; une colonne affichée est regroupée par défaut
    pub(crate) fn set_col_checked(&mut self, table: &str, col: &str, on: bool) {
        if let Some(t) = self.canvas.iter_mut().find(|t| t.name == table) {
            if let Some(i) = t.cols.iter().position(|c| c == col) {
                t.checked[i] = on;
            }
        }
        self.sync_col_group(table, col, on);
    }

    /// Synchronise la ligne Regroupement avec l'état coché d'une colonne
    pub(crate) fn sync_col_group(&mut self, table: &str, col: &str, on: bool) {
        let key = format!("{}.{}", table, col);
        if on {
            self.vq_group.entry(key).or_insert_with(|| "Regroupement".into());
        } else {
            self.vq_group.remove(&key);
        }
    }

    pub(crate) fn add_table_to_canvas(&mut self, name: &str) {
        self.add_table_to_canvas_at(name, None);
    }
}


// ---------------------------------------------------------------------------
// Divers
// ---------------------------------------------------------------------------

pub(crate) fn split_qualified(s: &str) -> (String, String) {
    match s.rsplit_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (String::new(), s.to_string()),
    }
}


pub(crate) fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}


pub(crate) fn parse_criteria(txt: &str) -> Option<(String, String)> {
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


pub(crate) fn format_criteria(op: &str, val: &str) -> String {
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
