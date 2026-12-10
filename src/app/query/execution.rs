use super::super::{VqResult, VqView};
use crate::app::App;
use crate::db::{count_query_rows, quote_ident, run_saved_query_page, run_sql_conn};
use eframe::egui;
use rusqlite::Connection;
use std::path::PathBuf;

struct QueryRequest {
    database_path: PathBuf,
    sql: String,
    saved_query_id: Option<i64>,
    refresh_cache: bool,
    page_size: usize,
    offset: usize,
    append_page: bool,
    existing_total: Option<i64>,
    join_columns: Vec<(String, String)>,
}

impl App {
    /// Lance l'exécution en arrière-plan pour garder l'interface réactive.
    pub(crate) fn run_visual(&mut self) {
        if self.vq_sql_dirty {
            let sql = self.vq_sql.clone();
            if let Err(error) = self.apply_visual_sql(&sql) {
                self.status = format!("SQL non appliqué : {error}");
                return;
            }
        }
        if self.canvas.is_empty() {
            self.status = "Glissez au moins une table dans le canevas.".into();
            return;
        }
        if self.vq_running {
            return;
        }

        self.active_table_tab = None;
        self.vq_sql = self.build_visual_sql();
        let Some(db) = &self.db else { return };
        let sql = self.vq_sql.clone();
        let saved_query_id = self.active_saved_query.filter(|id| {
            self.saved_queries
                .iter()
                .any(|query| query.id == *id && query.sql == sql)
        });
        let append_page = self.vq_append_page;
        let existing_loaded_rows = self
            .vq_res
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|result| result.data.rows.len());
        let existing_total = self
            .vq_res
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|result| result.total_rows);
        if append_page && existing_loaded_rows.is_none() {
            self.vq_append_page = false;
            self.vq_has_more = false;
            self.status =
                "Le résultat précédent est introuvable pour continuer le chargement.".into();
            return;
        }

        let request = QueryRequest {
            database_path: db.path.clone(),
            sql,
            saved_query_id,
            refresh_cache: self.refresh_query_cache,
            page_size: self.vq_page_size.max(1),
            offset: if append_page {
                existing_loaded_rows.unwrap_or_default()
            } else {
                0
            },
            append_page,
            existing_total,
            join_columns: collect_join_columns(db, &self.joins),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.vq_rx = Some(rx);
        self.vq_running = true;
        if !append_page {
            self.vq_res = None;
            self.vq_has_more = false;
        }
        self.status = if append_page {
            "Chargement des lignes suivantes…".into()
        } else {
            "Exécution de la requête…".into()
        };

        std::thread::spawn(move || {
            let _ = tx.send(execute_query(request));
        });
    }

    pub(crate) fn load_next_visual_page(&mut self) {
        if self.vq_running || !self.vq_has_more {
            return;
        }
        self.vq_append_page = true;
        self.run_visual();
    }

    /// Récupère le résultat d'arrière-plan à chaque trame.
    pub(crate) fn poll_vq(&mut self, ctx: &egui::Context) {
        if !self.vq_running {
            return;
        }
        let mut done = None;
        if let Some(rx) = &self.vq_rx {
            if let Ok(result) = rx.try_recv() {
                done = Some(result);
            }
        }
        if let Some(result) = done {
            self.vq_running = false;
            self.vq_rx = None;
            let append_page = self.vq_append_page;
            self.vq_append_page = false;
            self.refresh_query_cache = false;
            match result {
                Ok(mut next) if append_page => {
                    self.vq_has_more = next.has_more;
                    match &mut self.vq_res {
                        Some(Ok(current)) if current.data.cols == next.data.cols => {
                            current.data.rows.append(&mut next.data.rows);
                            current.has_more = next.has_more;
                            current.total_rows = next.total_rows;
                        }
                        Some(Ok(_)) => {
                            self.vq_has_more = false;
                            self.status =
                                "Le résultat a changé pendant le chargement des lignes.".into();
                        }
                        _ => {
                            self.vq_has_more = false;
                            self.status =
                                "Impossible de continuer sans le résultat précédent.".into();
                        }
                    }
                }
                Ok(result) => {
                    self.vq_has_more = result.has_more;
                    self.vq_res = Some(Ok(result));
                    self.vq_view = VqView::Resultats;
                }
                Err(error) if append_page => {
                    self.vq_has_more = false;
                    self.status = format!("Chargement des lignes suivantes impossible : {error}");
                }
                Err(error) => {
                    self.vq_has_more = false;
                    self.vq_res = Some(Err(error));
                    self.vq_view = VqView::Resultats;
                }
            }
        }
        if self.vq_running {
            ctx.request_repaint();
        }
    }
}

fn collect_join_columns(
    db: &crate::db::Db,
    joins: &[super::super::CvJoin],
) -> Vec<(String, String)> {
    let names = db
        .tables()
        .map(|tables| tables.into_iter().map(|table| table.0).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut columns = Vec::new();
    for join in joins {
        for column in [join.a.clone(), join.b.clone()] {
            if names.iter().any(|name| name == &column.0) && !columns.contains(&column) {
                columns.push(column);
            }
        }
    }
    columns
}

fn execute_query(request: QueryRequest) -> Result<VqResult, String> {
    let conn = Connection::open(&request.database_path).map_err(|error| error.to_string())?;
    let _ = conn.pragma_update(None, "temp_store", "MEMORY");
    let _ = conn.pragma_update(None, "cache_size", -200_000);
    let _ = conn.pragma_update(None, "mmap_size", 1_073_741_824);

    if should_create_join_indexes(&conn, &request)? {
        create_join_indexes(&conn, &request.join_columns);
    }

    let (data, total_rows, has_more) = if let Some(id) = request.saved_query_id {
        run_saved_query_page(
            &conn,
            id,
            &request.sql,
            request.offset,
            request.page_size,
            request.refresh_cache,
        )?
    } else {
        let total_rows = if request.append_page {
            request.existing_total.ok_or_else(|| {
                "Le résultat précédent est introuvable pour continuer le chargement.".to_string()
            })?
        } else {
            count_query_rows(&conn, &request.sql)?
        };
        query_page(
            &conn,
            &request.sql,
            request.offset,
            request.page_size,
            total_rows,
        )?
    };

    Ok(VqResult {
        data,
        has_more,
        total_rows,
    })
}

fn should_create_join_indexes(conn: &Connection, request: &QueryRequest) -> Result<bool, String> {
    let cache_exists = if let Some(id) = request.saved_query_id {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [format!("__massar_query_cache_{id}")],
            |row| row.get::<_, bool>(0),
        )
        .map_err(|error| error.to_string())?
    } else {
        false
    };
    Ok(request.saved_query_id.is_none() || request.refresh_cache || !cache_exists)
}

fn create_join_indexes(conn: &Connection, columns: &[(String, String)]) {
    for (table, column) in columns {
        let safe_table = safe_index_name(table);
        let safe_column = safe_index_name(column);
        let sql = format!(
            "CREATE INDEX IF NOT EXISTS \"idx_{safe_table}_{safe_column}\" ON {}({})",
            quote_ident(table),
            quote_ident(column)
        );
        let _ = conn.execute_batch(&sql);
    }
}

fn safe_index_name(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn query_page(
    conn: &Connection,
    sql: &str,
    offset: usize,
    page_size: usize,
    total_rows: i64,
) -> Result<(crate::db::QResult, i64, bool), String> {
    let fetch_size = page_size.saturating_add(1);
    let page_sql =
        format!("SELECT * FROM ({sql}) AS \"__vq_page\" LIMIT {fetch_size} OFFSET {offset}");
    let (mut data, _) = run_sql_conn(conn, &page_sql, fetch_size)?;
    let has_more = data.rows.len() > page_size;
    data.rows.truncate(page_size);
    Ok((data, total_rows, has_more))
}
