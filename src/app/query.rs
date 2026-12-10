//! Logique de la requête visuelle (canevas style Access) : structures du
//! modèle, génération du SQL, critères de la grille et liaisons automatiques.
mod execution;

use super::{Filter, VqView};
use crate::app::App;
use crate::db::quote_ident;
use eframe::egui;
use sqlparser::ast::{
    BinaryOperator, Expr, FunctionArg, FunctionArgExpr, FunctionArguments, GroupByExpr,
    JoinConstraint, JoinOperator, SelectItem, Statement, TableFactor, Value,
};
use sqlparser::dialect::SQLiteDialect;
use sqlparser::parser::Parser;
use std::collections::{BTreeMap, HashMap, HashSet};

type QualifiedColumn = (String, String);
type JoinColumns = (QualifiedColumn, QualifiedColumn);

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
    pub(crate) fn apply_visual_sql(&mut self, sql: &str) -> Result<(), String> {
        let db = self
            .db
            .as_ref()
            .ok_or_else(|| "Aucune base de données ouverte.".to_string())?;
        let state = parse_visual_sql(sql, db, &self.canvas, self.show_internal_columns)?;

        self.canvas = state.canvas;
        self.joins = state.joins;
        self.vq_filters = state.filters;
        self.vq_crit = state.criteria;
        self.vq_group = state.groups;
        self.vq_order = state.order;
        self.vq_asc = state.ascending;
        self.vq_limit = state.limit;
        self.show_internal_columns = state.show_internal_columns;
        self.vq_has_more = false;
        self.vq_append_page = false;
        self.vq_res = None;
        self.table_dirty = true;
        self.vq_sql = self.build_visual_sql();
        self.vq_sql_dirty = false;
        self.vq_view = VqView::Visuel;
        self.status = "SQL appliqué au canevas visuel.".into();
        Ok(())
    }

    pub(crate) fn build_visual_sql(&self) -> String {
        if self.canvas.is_empty() {
            return String::new();
        }
        let q = quote_ident;

        let selected: Vec<(&CvTable, &String)> = self
            .canvas
            .iter()
            .flat_map(|table| {
                table
                    .cols
                    .iter()
                    .zip(&table.checked)
                    .filter(|(column, checked)| {
                        **checked
                            && (self.show_internal_columns
                                || !crate::db::is_internal_column(column))
                    })
                    .map(move |(column, _)| (table, column))
            })
            .collect();

        // SELECT : colonnes cochées sur chaque boîte
        let mut sels = Vec::new();
        for (table, column) in &selected {
            sels.push(format!(
                "{}.{} AS \"{}.{}\"",
                q(&table.name),
                q(column),
                table.name,
                column
            ));
        }
        let select = if sels.is_empty() {
            let table = &self.canvas[0];
            let columns: Vec<String> = table
                .cols
                .iter()
                .filter(|column| {
                    self.show_internal_columns || !crate::db::is_internal_column(column)
                })
                .map(|column| format!("{}.{}", q(&table.name), q(column)))
                .collect();
            if columns.is_empty() {
                "1 AS \"Ligne\"".to_string()
            } else {
                columns.join(", ")
            }
        } else {
            sels.join(", ")
        };
        let selected_groups: Vec<String> = selected
            .iter()
            .map(|(table, column)| {
                self.vq_group
                    .get(&format!("{}.{}", table.name, column))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        // Avec un regroupement sans agrégat, on peut dédupliquer chaque table
        // (clés de liaison + colonnes cochées) : le résultat est identique et la
        // jointure n'explose plus en millions de lignes.
        let grouped_pur = selected_groups.iter().any(|op| !op.is_empty())
            && !selected_groups
                .iter()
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
                if *on
                    && (self.show_internal_columns || !crate::db::is_internal_column(c))
                    && !cols.contains(c)
                {
                    cols.push(c.clone());
                }
            }
            if cols.is_empty() {
                refs.insert(t.name.clone(), q(&t.name));
            } else {
                let cl = cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
                refs.insert(
                    t.name.clone(),
                    format!(
                        "(SELECT DISTINCT {} FROM {}) AS {}",
                        cl,
                        q(&t.name),
                        q(&t.name)
                    ),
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
                    sql.push_str(&format!("\n{} {} ON {}", kind.sql(), refs[&t.name], cond));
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
            if self.vq_group.get(&f.col).is_some_and(|op| {
                matches!(
                    op.as_str(),
                    "Compte" | "Somme" | "Minimum" | "Maximum" | "Premier" | "Dernier"
                )
            }) {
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
                "≠" => conds.push(format!("{c} <> {lit}")),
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
                "n'est pas vide" => conds.push(format!("({c} IS NOT NULL AND {c} <> '')")),
                "IS NULL" => conds.push(format!("{c} IS NULL")),
                "IS NOT NULL" => conds.push(format!("{c} IS NOT NULL")),
                _ => {}
            }
        }
        if !conds.is_empty() {
            sql.push_str(&format!("\nWHERE {}", conds.join("\n  AND ")));
        }

        // GROUP BY / agrégats (ligne « Regroupement » de la grille)
        // Regroupement dès qu'au moins une opération est choisie dans la ligne « Regroupement »
        let grouped = selected_groups.iter().any(|op| !op.is_empty());
        if grouped && !sels.is_empty() {
            // Refaire le SELECT avec les expressions d'agrégat
            let mut sels2 = Vec::new();
            let mut groups = Vec::new();
            for t in &self.canvas {
                for (c, on) in t.cols.iter().zip(&t.checked) {
                    if *on && (self.show_internal_columns || !crate::db::is_internal_column(c)) {
                        let key = format!("{}.{}", t.name, c);
                        let col = format!("{}.{}", q(&t.name), q(c));
                        let op = self.vq_group.get(&key).cloned().unwrap_or_default();
                        match op.as_str() {
                            "Compte" => sels2.push(format!("COUNT({col}) AS \"{key}\"")),
                            "Somme" => sels2.push(format!("SUM({col}) AS \"{key}\"")),
                            "Minimum" | "Premier" => sels2.push(format!("MIN({col}) AS \"{key}\"")),
                            "Maximum" | "Dernier" => sels2.push(format!("MAX({col}) AS \"{key}\"")),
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
                let op = self.vq_group.get(&f.col).cloned().unwrap_or_default();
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
                    "≠" => haves.push(format!("{expr} <> {lit}")),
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
        if let Some(limit) = self.vq_limit {
            sql.push_str(&format!("\nLIMIT {limit}"));
        }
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
        let pos = pos.unwrap_or(egui::vec2(
            16.0 + (idx % 4) as f32 * 215.0,
            34.0 + (idx / 4) as f32 * 210.0,
        ));
        self.canvas.push(CvTable {
            name: name.to_string(),
            pos: pos
                .max(egui::Vec2::ZERO)
                .min(egui::vec2(10_000.0, 10_000.0)),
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
            self.vq_group
                .entry(key)
                .or_insert_with(|| "Regroupement".into());
        } else {
            self.vq_group.remove(&key);
        }
    }

    pub(crate) fn add_table_to_canvas(&mut self, name: &str) {
        self.add_table_to_canvas_at(name, None);
    }
}

struct VisualSqlState {
    canvas: Vec<CvTable>,
    joins: Vec<CvJoin>,
    filters: Vec<Filter>,
    criteria: BTreeMap<String, String>,
    groups: BTreeMap<String, String>,
    order: Option<String>,
    ascending: bool,
    limit: Option<usize>,
    show_internal_columns: bool,
}

struct DerivedColumns {
    table: String,
    columns: Vec<String>,
}

fn parse_visual_sql(
    sql: &str,
    db: &crate::db::Db,
    previous_canvas: &[CvTable],
    show_internal_columns: bool,
) -> Result<VisualSqlState, String> {
    let statements =
        Parser::parse_sql(&SQLiteDialect {}, sql).map_err(|e| format!("SQL invalide : {e}"))?;
    if statements.len() != 1 {
        return Err("Saisissez une seule requête SELECT.".into());
    }
    let Statement::Query(query) = &statements[0] else {
        return Err("Seule une requête SELECT peut être synchronisée avec le canevas.".into());
    };
    if query.with.is_some()
        || query.offset.is_some()
        || query.fetch.is_some()
        || !query.limit_by.is_empty()
    {
        return Err("WITH, OFFSET et FETCH ne sont pas représentables dans le canevas.".into());
    }
    let select = query.body.as_select().ok_or_else(|| {
        "Les unions et sous-requêtes principales ne sont pas représentables.".to_string()
    })?;
    if select.from.len() != 1
        || select.prewhere.is_some()
        || select.into.is_some()
        || select.top.is_some()
    {
        return Err("Cette structure SELECT n'est pas représentable dans le canevas.".into());
    }
    if select.projection.len() != 1
        && select.projection.iter().any(|item| {
            matches!(
                item,
                SelectItem::Wildcard(_) | SelectItem::QualifiedWildcard(_, _)
            )
        })
    {
        return Err("SELECT * ne peut pas être combiné à d'autres colonnes.".into());
    }
    let mut canvas = Vec::new();
    let mut aliases = HashMap::new();
    let mut derived = Vec::new();
    register_table_factor(
        &select.from[0].relation,
        db,
        previous_canvas,
        &mut canvas,
        &mut aliases,
        &mut derived,
    )?;

    let mut joins = Vec::new();
    for join in &select.from[0].joins {
        let joined_table = register_table_factor(
            &join.relation,
            db,
            previous_canvas,
            &mut canvas,
            &mut aliases,
            &mut derived,
        )?;
        let (kind, constraint) = match &join.join_operator {
            JoinOperator::Inner(constraint) => (Some(JoinKind::Interne), Some(constraint)),
            JoinOperator::LeftOuter(constraint) => (Some(JoinKind::Gauche), Some(constraint)),
            JoinOperator::RightOuter(constraint) => (Some(JoinKind::Droite), Some(constraint)),
            JoinOperator::CrossJoin => (None, None),
            _ => {
                return Err(
                    "Seules les jointures INNER, LEFT, RIGHT et CROSS sont prises en charge."
                        .into(),
                )
            }
        };
        if let Some(kind) = kind {
            let Some(JoinConstraint::On(condition)) = constraint else {
                return Err(
                    "Chaque jointure doit avoir une condition ON entre deux colonnes.".into(),
                );
            };
            let (left, right) = parse_join_condition(condition, &aliases, &canvas)?;
            if left.0 != joined_table && right.0 != joined_table {
                return Err(
                    "La condition ON doit relier la nouvelle table à une table du canevas.".into(),
                );
            }
            joins.push(CvJoin {
                a: left,
                b: right,
                kind,
            });
        }
    }

    let mut selected = Vec::new();
    let mut aggregate_ops = BTreeMap::new();
    let mut requested_wildcard = false;
    for item in &select.projection {
        let (expr, alias) = match item {
            SelectItem::UnnamedExpr(expr) => (Some(expr), None),
            SelectItem::ExprWithAlias { expr, alias } => (Some(expr), Some(alias.value.as_str())),
            SelectItem::Wildcard(_) => {
                for table in &mut canvas {
                    table.checked.fill(true);
                    selected.extend(
                        table
                            .cols
                            .iter()
                            .map(|column| format!("{}.{}", table.name, column)),
                    );
                }
                requested_wildcard = true;
                continue;
            }
            SelectItem::QualifiedWildcard(name, _) => {
                let alias = object_name_last(name)?;
                let table_name = aliases
                    .get(&alias.to_ascii_lowercase())
                    .ok_or_else(|| format!("Table ou alias « {alias} » inconnu dans SELECT."))?;
                let table = canvas
                    .iter_mut()
                    .find(|table| table.name == *table_name)
                    .ok_or_else(|| format!("Table « {table_name} » absente du canevas."))?;
                table.checked.fill(true);
                selected.extend(
                    table
                        .cols
                        .iter()
                        .map(|column| format!("{}.{}", table.name, column)),
                );
                requested_wildcard = true;
                continue;
            }
        };
        let (expr, alias) = (expr.unwrap(), alias);
        let (table_name, column, aggregate) = parse_projection(expr, &aliases, &canvas)?;
        if let Some(alias) = alias {
            let expected = format!("{table_name}.{column}");
            if !alias.eq_ignore_ascii_case(&expected) {
                return Err(format!(
                    "L'alias « {alias} » n'est pas modélisable ; utilisez « {expected} » ou supprimez l'alias."
                ));
            }
        }
        let key = format!("{table_name}.{column}");
        if selected.iter().any(|existing| existing == &key) {
            return Err(format!(
                "La colonne « {key} » est sélectionnée plusieurs fois."
            ));
        }
        selected.push(key.clone());
        let table = canvas
            .iter_mut()
            .find(|table| table.name == table_name)
            .expect("table resolved from canvas");
        let index = table
            .cols
            .iter()
            .position(|existing| existing == &column)
            .expect("column resolved from table");
        table.checked[index] = true;
        if let Some(operation) = aggregate {
            aggregate_ops.insert(key, operation);
        }
    }

    let mut group_columns = HashSet::new();
    match &select.group_by {
        GroupByExpr::Expressions(expressions, modifiers) if modifiers.is_empty() => {
            for expression in expressions {
                let (table, column) = resolve_column(expression, &aliases, &canvas)?;
                group_columns.insert(format!("{table}.{column}"));
            }
        }
        GroupByExpr::Expressions(expressions, _) if expressions.is_empty() => {}
        _ => return Err("Seul GROUP BY avec une liste de colonnes est pris en charge.".into()),
    }
    if select.distinct.is_some() {
        if !aggregate_ops.is_empty() {
            return Err(
                "DISTINCT avec des agrégats n'est pas représentable dans le canevas.".into(),
            );
        }
        group_columns.extend(selected.iter().cloned());
    }

    let mut groups = BTreeMap::new();
    for key in &selected {
        if let Some(operation) = aggregate_ops.get(key) {
            if group_columns.contains(key) {
                return Err(format!(
                    "« {key} » ne peut pas être agrégé et regroupé à la fois."
                ));
            }
            groups.insert(key.clone(), operation.clone());
        } else if group_columns.contains(key) {
            groups.insert(key.clone(), "Regroupement".into());
        } else if !group_columns.is_empty() || !aggregate_ops.is_empty() {
            return Err(format!(
                "La colonne « {key} » doit figurer dans GROUP BY lorsqu'une requête est agrégée."
            ));
        }
    }
    if group_columns.iter().any(|key| !selected.contains(key)) {
        return Err("Chaque colonne de GROUP BY doit aussi figurer dans SELECT.".into());
    }

    let mut filters = Vec::new();
    if let Some(selection) = &select.selection {
        parse_filters(selection, &aliases, &canvas, &mut filters)?;
    }
    if let Some(having) = &select.having {
        parse_having_filters(having, &aliases, &canvas, &groups, &mut filters)?;
    }
    let mut criteria = BTreeMap::new();
    for filter in &filters {
        criteria.insert(
            filter.col.clone(),
            super::format_criteria(&filter.op, &filter.val),
        );
    }

    let (order, ascending) = match &query.order_by {
        Some(order_by) if order_by.exprs.len() == 1 => {
            let expr = &order_by.exprs[0];
            let (table, column) = resolve_column(&expr.expr, &aliases, &canvas)?;
            if expr.nulls_first.is_some() || expr.with_fill.is_some() {
                return Err("NULLS FIRST/LAST et WITH FILL ne sont pas représentables.".into());
            }
            (Some(format!("{table}.{column}")), expr.asc.unwrap_or(true))
        }
        Some(_) => {
            return Err("Le canevas ne prend en charge qu'une seule colonne ORDER BY.".into())
        }
        None => (None, true),
    };
    let limit = match &query.limit {
        Some(Expr::Value(Value::Number(value, _))) => value
            .parse::<usize>()
            .ok()
            .filter(|value| *value > 0)
            .map(Some)
            .ok_or_else(|| "LIMIT doit être un entier positif.".to_string())?,
        Some(_) => return Err("LIMIT doit être un entier positif.".into()),
        None => None,
    };

    if !derived.is_empty() {
        let pure_grouping = !selected.is_empty()
            && aggregate_ops.is_empty()
            && selected.iter().all(|key| group_columns.contains(key));
        if !pure_grouping {
            return Err("Les sous-requêtes DISTINCT de FROM/JOIN ne sont prises en charge qu'avec un regroupement simple.".into());
        }
        for derived_table in &derived {
            let mut expected = HashSet::new();
            for join in &joins {
                for endpoint in [&join.a, &join.b] {
                    if endpoint.0 == derived_table.table {
                        expected.insert(endpoint.1.to_ascii_lowercase());
                    }
                }
            }
            for key in &selected {
                let (table, column) = split_qualified(key);
                if table == derived_table.table {
                    expected.insert(column.to_ascii_lowercase());
                }
            }
            let actual: HashSet<String> = derived_table
                .columns
                .iter()
                .map(|column| column.to_ascii_lowercase())
                .collect();
            if actual != expected {
                return Err(format!(
                    "Les colonnes DISTINCT de la sous-requête pour « {} » ne correspondent pas aux colonnes nécessaires au canevas.",
                    derived_table.table
                ));
            }
        }
    }

    let show_internal_columns = show_internal_columns
        || requested_wildcard
        || selected.iter().any(|key| {
            let (_, column) = split_qualified(key);
            crate::db::is_internal_column(&column)
        });

    Ok(VisualSqlState {
        canvas,
        joins,
        filters,
        criteria,
        groups,
        order,
        ascending,
        limit,
        show_internal_columns,
    })
}

fn object_name_last(name: &sqlparser::ast::ObjectName) -> Result<String, String> {
    name.0
        .last()
        .map(|identifier| identifier.value.clone())
        .ok_or_else(|| "Nom de table vide.".into())
}

fn register_table_factor(
    factor: &TableFactor,
    db: &crate::db::Db,
    previous_canvas: &[CvTable],
    canvas: &mut Vec<CvTable>,
    aliases: &mut HashMap<String, String>,
    derived: &mut Vec<DerivedColumns>,
) -> Result<String, String> {
    match factor {
        TableFactor::Table {
            name, alias, args, ..
        } => {
            if args.is_some() {
                return Err("Les fonctions de table ne sont pas représentables.".into());
            }
            let requested_name = object_name_last(name)?;
            let canonical: String = db
                .conn
                .query_row(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name = ?1 COLLATE NOCASE",
                    [&requested_name],
                    |row| row.get(0),
                )
                .map_err(|_| format!("Table SQLite « {requested_name} » introuvable."))?;
            if canvas.iter().any(|table| table.name == canonical) {
                return Err("Les jointures réflexives (une table jointe à elle-même) ne sont pas prises en charge.".into());
            }
            if let Some(alias) = alias {
                if !alias.name.value.eq_ignore_ascii_case(&canonical) || !alias.columns.is_empty() {
                    return Err("Les alias de tables personnalisés ne sont pas représentables dans le canevas.".into());
                }
            }
            let columns = db.columns(&canonical);
            if columns.is_empty() {
                return Err(format!(
                    "La table « {canonical} » ne contient aucune colonne."
                ));
            }
            let index = canvas.len();
            let pos = previous_canvas
                .iter()
                .find(|table| table.name == canonical)
                .map(|table| table.pos)
                .unwrap_or_else(|| {
                    egui::vec2(
                        16.0 + (index % 4) as f32 * 215.0,
                        34.0 + (index / 4) as f32 * 210.0,
                    )
                });
            canvas.push(CvTable {
                name: canonical.clone(),
                checked: vec![false; columns.len()],
                cols: columns,
                pos,
            });
            aliases.insert(canonical.to_ascii_lowercase(), canonical.clone());
            Ok(canonical)
        }
        TableFactor::Derived {
            lateral: false,
            subquery,
            alias: Some(alias),
        } => {
            if !alias.columns.is_empty() {
                return Err(
                    "Les alias de colonnes de sous-requête ne sont pas représentables.".into(),
                );
            }
            let select = subquery
                .body
                .as_select()
                .ok_or_else(|| "Sous-requête de jointure non prise en charge.".to_string())?;
            if subquery.with.is_some()
                || subquery.order_by.is_some()
                || subquery.limit.is_some()
                || subquery.offset.is_some()
                || select.from.len() != 1
                || !select.from[0].joins.is_empty()
                || select.selection.is_some()
                || select.distinct.is_none()
            {
                return Err("Seules les sous-requêtes simples SELECT DISTINCT d'une table sont prises en charge.".into());
            }
            let table = register_table_factor(
                &select.from[0].relation,
                db,
                previous_canvas,
                canvas,
                aliases,
                derived,
            )?;
            if !alias.name.value.eq_ignore_ascii_case(&table) {
                return Err("L'alias d'une sous-requête doit être le nom de sa table.".into());
            }
            let mut columns = Vec::new();
            for item in &select.projection {
                match item {
                    SelectItem::UnnamedExpr(Expr::Identifier(column)) => {
                        columns.push(column.value.clone());
                    }
                    SelectItem::UnnamedExpr(Expr::CompoundIdentifier(parts)) => {
                        columns.push(
                            parts
                                .last()
                                .expect("compound identifier is nonempty")
                                .value
                                .clone(),
                        );
                    }
                    _ => {
                        return Err(
                            "La sous-requête DISTINCT doit sélectionner des colonnes simples."
                                .into(),
                        )
                    }
                }
            }
            derived.push(DerivedColumns {
                table: table.clone(),
                columns,
            });
            aliases.insert(alias.name.value.to_ascii_lowercase(), table.clone());
            Ok(table)
        }
        _ => Err("Cette source de données n'est pas représentable dans le canevas.".into()),
    }
}

fn resolve_column(
    expr: &Expr,
    aliases: &HashMap<String, String>,
    canvas: &[CvTable],
) -> Result<(String, String), String> {
    let expr = match expr {
        Expr::Nested(inner) => return resolve_column(inner, aliases, canvas),
        _ => expr,
    };
    let (table_name, column_name) = match expr {
        Expr::CompoundIdentifier(parts) if parts.len() >= 2 => {
            let alias = &parts[parts.len() - 2].value;
            let table = aliases
                .get(&alias.to_ascii_lowercase())
                .ok_or_else(|| format!("Table ou alias « {alias} » inconnu."))?;
            (table.clone(), parts.last().unwrap().value.clone())
        }
        Expr::Identifier(column) => {
            let matches: Vec<_> = canvas
                .iter()
                .filter(|table| {
                    table
                        .cols
                        .iter()
                        .any(|candidate| candidate.eq_ignore_ascii_case(&column.value))
                })
                .collect();
            if matches.len() != 1 {
                return Err(format!(
                    "La colonne « {} » doit être qualifiée par le nom de sa table.",
                    column.value
                ));
            }
            (matches[0].name.clone(), column.value.clone())
        }
        _ => {
            return Err(format!(
                "Expression de colonne non prise en charge : {expr}"
            ))
        }
    };
    let table = canvas
        .iter()
        .find(|table| table.name == table_name)
        .ok_or_else(|| format!("Table « {table_name} » absente du canevas."))?;
    let column = table
        .cols
        .iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(&column_name))
        .cloned()
        .ok_or_else(|| format!("Colonne « {table_name}.{column_name} » introuvable."))?;
    Ok((table_name, column))
}

fn parse_projection(
    expr: &Expr,
    aliases: &HashMap<String, String>,
    canvas: &[CvTable],
) -> Result<(String, String, Option<String>), String> {
    let expr = match expr {
        Expr::Nested(inner) => return parse_projection(inner, aliases, canvas),
        _ => expr,
    };
    if let Expr::Function(function) = expr {
        let name = function
            .name
            .0
            .last()
            .map(|identifier| identifier.value.to_ascii_uppercase())
            .ok_or_else(|| "Nom d'agrégat vide.".to_string())?;
        let operation = match name.as_str() {
            "COUNT" => "Compte",
            "SUM" => "Somme",
            "MIN" => "Minimum",
            "MAX" => "Maximum",
            _ => return Err(format!("Agrégat « {name} » non pris en charge.")),
        };
        let FunctionArguments::List(arguments) = &function.args else {
            return Err(format!("Agrégat « {name} » sans colonne."));
        };
        if arguments.args.len() != 1
            || arguments.duplicate_treatment.is_some()
            || !arguments.clauses.is_empty()
        {
            return Err(format!(
                "L'agrégat « {name} » doit porter sur une seule colonne, sans DISTINCT."
            ));
        }
        let FunctionArg::Unnamed(FunctionArgExpr::Expr(column)) = &arguments.args[0] else {
            return Err("COUNT(*) n'est pas représentable dans la grille visuelle.".into());
        };
        let (table, column) = resolve_column(column, aliases, canvas)?;
        return Ok((table, column, Some(operation.into())));
    }
    let (table, column) = resolve_column(expr, aliases, canvas)?;
    Ok((table, column, None))
}

fn parse_join_condition(
    expr: &Expr,
    aliases: &HashMap<String, String>,
    canvas: &[CvTable],
) -> Result<JoinColumns, String> {
    let expr = match expr {
        Expr::Nested(inner) => inner.as_ref(),
        _ => expr,
    };
    let Expr::BinaryOp { left, op, right } = expr else {
        return Err("La condition ON doit comparer deux colonnes.".into());
    };
    if *op != BinaryOperator::Eq {
        return Err("Les jointures visuelles doivent utiliser l'opérateur =.".into());
    }
    Ok((
        resolve_column(left, aliases, canvas)?,
        resolve_column(right, aliases, canvas)?,
    ))
}

fn parse_filters(
    expr: &Expr,
    aliases: &HashMap<String, String>,
    canvas: &[CvTable],
    filters: &mut Vec<Filter>,
) -> Result<(), String> {
    if let Some((column, operator)) = parse_empty_filter(expr, aliases, canvas)? {
        filters.push(Filter {
            col: format!("{}.{}", column.0, column.1),
            op: operator.into(),
            val: String::new(),
        });
        return Ok(());
    }
    match expr {
        Expr::Nested(inner) => parse_filters(inner, aliases, canvas, filters),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::And,
            right,
        } => {
            parse_filters(left, aliases, canvas, filters)?;
            parse_filters(right, aliases, canvas, filters)
        }
        Expr::BinaryOp {
            left,
            op: BinaryOperator::Or,
            ..
        } => Err(format!(
            "OR n'est pas représentable, sauf le test « est vide » : {left}"
        )),
        Expr::BinaryOp { left, op, right } => {
            let (column, value, operator) = match (resolve_column(left, aliases, canvas), op) {
                (Ok(column), op) => (column, right.as_ref(), comparison_operator(op)),
                (Err(_), op) => (
                    resolve_column(right, aliases, canvas)?,
                    left.as_ref(),
                    comparison_operator(op).map(invert_comparison),
                ),
            };
            let operator =
                operator.ok_or_else(|| format!("Opérateur SQL non pris en charge : {op}"))?;
            let value = sql_literal(value)?;
            filters.push(Filter {
                col: format!("{}.{}", column.0, column.1),
                op: operator.into(),
                val: value,
            });
            Ok(())
        }
        Expr::IsNull(column) | Expr::IsNotNull(column) => {
            let (table, column_name) = resolve_column(column, aliases, canvas)?;
            let operator = if matches!(expr, Expr::IsNull(_)) {
                "IS NULL"
            } else {
                "IS NOT NULL"
            };
            filters.push(Filter {
                col: format!("{table}.{column_name}"),
                op: operator.into(),
                val: String::new(),
            });
            Ok(())
        }
        Expr::Like {
            negated: false,
            expr,
            pattern,
            escape_char,
            ..
        } => {
            let (table, column) = resolve_column(expr, aliases, canvas)?;
            let pattern = sql_literal(pattern)?;
            let (operator, value) = parse_like_pattern(&pattern, escape_char.as_deref())?;
            filters.push(Filter {
                col: format!("{table}.{column}"),
                op: operator.into(),
                val: value,
            });
            Ok(())
        }
        _ => Err(format!(
            "Critère SQL non représentable dans la grille : {expr}"
        )),
    }
}

fn parse_having_filters(
    expr: &Expr,
    aliases: &HashMap<String, String>,
    canvas: &[CvTable],
    groups: &BTreeMap<String, String>,
    filters: &mut Vec<Filter>,
) -> Result<(), String> {
    match expr {
        Expr::Nested(inner) => parse_having_filters(inner, aliases, canvas, groups, filters),
        Expr::BinaryOp {
            left,
            op: BinaryOperator::And,
            right,
        } => {
            parse_having_filters(left, aliases, canvas, groups, filters)?;
            parse_having_filters(right, aliases, canvas, groups, filters)
        }
        Expr::BinaryOp { left, op, right } => {
            let (table, column, aggregate, value, operator) =
                match parse_projection(left, aliases, canvas) {
                    Ok((table, column, Some(aggregate))) => (
                        table,
                        column,
                        aggregate,
                        right.as_ref(),
                        comparison_operator(op),
                    ),
                    _ => {
                        let (table, column, aggregate) = parse_projection(right, aliases, canvas)?;
                        let aggregate = aggregate.ok_or_else(|| {
                            "HAVING doit comparer un agrégat à une valeur.".to_string()
                        })?;
                        (
                            table,
                            column,
                            aggregate,
                            left.as_ref(),
                            comparison_operator(op).map(invert_comparison),
                        )
                    }
                };
            let operator =
                operator.ok_or_else(|| format!("Opérateur HAVING non pris en charge : {op}"))?;
            let key = format!("{table}.{column}");
            if groups.get(&key) != Some(&aggregate) {
                return Err(format!("Agrégat HAVING incohérent pour « {key} »."));
            }
            filters.push(Filter {
                col: key,
                op: operator.into(),
                val: sql_literal(value)?,
            });
            Ok(())
        }
        _ => Err(format!("Critère HAVING non représentable : {expr}")),
    }
}

fn parse_empty_filter(
    expr: &Expr,
    aliases: &HashMap<String, String>,
    canvas: &[CvTable],
) -> Result<Option<(QualifiedColumn, &'static str)>, String> {
    let Expr::BinaryOp {
        left,
        op: join_op @ (BinaryOperator::And | BinaryOperator::Or),
        right,
    } = expr
    else {
        return Ok(None);
    };
    let (null_expr, comparison) = if is_null_test(left).is_some() {
        (left.as_ref(), right.as_ref())
    } else {
        (right.as_ref(), left.as_ref())
    };
    let Some((null_column, is_not_null)) = is_null_test(null_expr) else {
        return Ok(None);
    };
    let null_column = resolve_column(null_column, aliases, canvas)?;
    let Expr::BinaryOp {
        left: compare_left,
        op: compare_op,
        right: compare_right,
    } = comparison
    else {
        return Ok(None);
    };
    let (comparison_column, value) =
        if let Ok(column) = resolve_column(compare_left, aliases, canvas) {
            (column, compare_right.as_ref())
        } else {
            (
                resolve_column(compare_right, aliases, canvas)?,
                compare_left.as_ref(),
            )
        };
    if null_column != comparison_column || !sql_literal(value)?.is_empty() {
        return Ok(None);
    }
    match (join_op, is_not_null, compare_op) {
        (BinaryOperator::Or, false, BinaryOperator::Eq) => Ok(Some((null_column, "est vide"))),
        (BinaryOperator::And, true, BinaryOperator::NotEq) => {
            Ok(Some((null_column, "n'est pas vide")))
        }
        _ => Ok(None),
    }
}

fn is_null_test(expr: &Expr) -> Option<(&Expr, bool)> {
    match expr {
        Expr::IsNull(column) => Some((column, false)),
        Expr::IsNotNull(column) => Some((column, true)),
        Expr::Nested(inner) => is_null_test(inner),
        _ => None,
    }
}

fn comparison_operator(operator: &BinaryOperator) -> Option<&'static str> {
    match operator {
        BinaryOperator::Eq => Some("="),
        BinaryOperator::NotEq => Some("≠"),
        BinaryOperator::Gt => Some(">"),
        BinaryOperator::GtEq => Some("≥"),
        BinaryOperator::Lt => Some("<"),
        BinaryOperator::LtEq => Some("≤"),
        _ => None,
    }
}

fn invert_comparison(operator: &'static str) -> &'static str {
    match operator {
        ">" => "<",
        "≥" => "≤",
        "<" => ">",
        "≤" => "≥",
        other => other,
    }
}

fn sql_literal(expr: &Expr) -> Result<String, String> {
    match expr {
        Expr::Value(Value::SingleQuotedString(value))
        | Expr::Value(Value::EscapedStringLiteral(value))
        | Expr::Value(Value::NationalStringLiteral(value)) => Ok(value.clone()),
        Expr::Value(Value::Number(value, _)) => Ok(value.clone()),
        Expr::Value(Value::Boolean(value)) => Ok(value.to_string()),
        Expr::Nested(inner) => sql_literal(inner),
        _ => Err(format!("Valeur de critère non prise en charge : {expr}")),
    }
}

fn parse_like_pattern(
    pattern: &str,
    escape: Option<&str>,
) -> Result<(&'static str, String), String> {
    let escape = escape.unwrap_or("\\");
    let chars: Vec<(char, bool)> = {
        let mut chars = pattern.chars().peekable();
        let mut parsed = Vec::new();
        while let Some(ch) = chars.next() {
            if ch.to_string() == escape {
                let Some(next) = chars.next() else {
                    return Err("Caractère d'échappement LIKE incomplet.".into());
                };
                parsed.push((next, true));
            } else {
                parsed.push((ch, false));
            }
        }
        parsed
    };
    let starts = chars.first() == Some(&('%', false));
    let ends = chars.last() == Some(&('%', false));
    let start = usize::from(starts);
    let end = chars.len().saturating_sub(usize::from(ends));
    let contents = &chars[start..end];
    if contents
        .iter()
        .any(|(ch, escaped)| !escaped && matches!(ch, '%' | '_'))
    {
        return Err("Les motifs LIKE complexes ne sont pas représentables.".into());
    }
    let value = contents.iter().map(|(ch, _)| ch).collect();
    let operator = match (starts, ends) {
        (true, true) => "contient",
        (true, false) => "se termine par",
        (false, true) => "commence par",
        (false, false) => "=",
    };
    Ok((operator, value))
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
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub(crate) fn parse_criteria(txt: &str) -> Option<(String, String)> {
    let t = txt.trim();
    if t.is_empty() {
        return None;
    }
    let standard = t
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase();
    let standard_operator = match standard.as_str() {
        "IS NOT NULL AND <> ''" => Some("n'est pas vide"),
        "IS NULL OR = ''" => Some("est vide"),
        "IS NOT NULL" => Some("IS NOT NULL"),
        "IS NULL" => Some("IS NULL"),
        "<> ''" => Some("≠"),
        "= ''" => Some("="),
        _ => None,
    };
    if let Some(operator) = standard_operator {
        return Some((operator.to_string(), String::new()));
    }
    // Un opérateur seul sans valeur n'est pas un critère exploitable
    if [">", "<", ">=", "<=", "<>", "!=", "=", "≥", "≤", "≠"].contains(&t) {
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
        "est vide" => "IS NULL OR = ''".to_string(),
        "n'est pas vide" => "IS NOT NULL AND <> ''".to_string(),
        "IS NULL" | "IS NOT NULL" => op.to_string(),
        "contient" => format!("contient {val}"),
        "commence par" => format!("commence par {val}"),
        "se termine par" => format!("se termine par {val}"),
        "=" if val.is_empty() => "= ''".to_string(),
        "≠" if val.is_empty() => "<> ''".to_string(),
        "=" => val.to_string(),
        "≠" => format!("<> {val}"),
        ">" => format!("> {val}"),
        "<" => format!("< {val}"),
        "≥" => format!("≥ {val}"),
        "≤" => format!("≤ {val}"),
        other => format!("{other} {val}"),
    }
}
