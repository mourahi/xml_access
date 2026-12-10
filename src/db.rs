use rusqlite::{types::Value as SqlValue, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Résultat de requête affichable : colonnes + lignes (valeurs en texte).
#[derive(Clone, Debug, Default)]
pub struct QResult {
    pub cols: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug)]
pub struct SavedQuery {
    pub id: i64,
    pub name: String,
    pub sql: String,
}

pub struct Db {
    pub conn: Connection,
    pub path: PathBuf,
}

impl Db {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let conn = Connection::open(&path).map_err(|e| e.to_string())?;
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        let _ = conn.pragma_update(None, "busy_timeout", 5_000);
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS __massar_saved_queries (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                sql TEXT NOT NULL
            )",
        )
        .map_err(|e| format!("Initialisation des requêtes enregistrées : {e}"))?;
        crate::xml::cleanup_junk_tables(&conn)
            .map_err(|e| format!("Nettoyage des tables XML parasites : {e}"))?;
        Ok(Self { conn, path })
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// Liste des tables utilisateur : (nom, nb lignes, nb colonnes)
    pub fn tables(&self) -> Result<Vec<(String, i64, usize)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type='table' AND name NOT LIKE 'sqlite_%'
                   AND name NOT IN ('__massar_xml_sources', '__massar_xml_tables')
                   AND name != '__massar_saved_queries'
                   AND name NOT LIKE '__massar_query_cache_%'
                 ORDER BY name",
            )
            .map_err(|e| e.to_string())?;
        let names: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();

        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let rows: i64 = self
                .conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM {}", quote_ident(&name)),
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let cols = self.visible_columns(&name).len();
            out.push((name, rows, cols));
        }
        Ok(out)
    }

    pub fn table_xml_sources(&self) -> Result<HashMap<String, (i64, String)>, String> {
        let exists: bool = self
            .conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM sqlite_master
                    WHERE type='table' AND name='__massar_xml_tables'
                )",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !exists {
            return Ok(HashMap::new());
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT tables.table_name, sources.source_id, sources.source_path
                 FROM __massar_xml_tables AS tables
                 JOIN __massar_xml_sources AS sources USING (source_id)",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (row.get::<_, i64>(1)?, row.get::<_, String>(2)?),
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn visible_columns(&self, table: &str) -> Vec<String> {
        self.columns(table)
            .into_iter()
            .filter(|column| !is_internal_column(column))
            .collect()
    }

    /// Colonnes d'une table, dans l'ordre
    pub fn columns(&self, table: &str) -> Vec<String> {
        let mut stmt = match self
            .conn
            .prepare(&format!("PRAGMA table_info({})", quote_ident(table)))
        {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let cols = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default();
        cols
    }

    /// Exécute du SQL. Retourne (résultat, message). Les SELECT sont limités à `max_rows`.
    pub fn run_sql(&self, sql: &str, max_rows: usize) -> Result<(QResult, String), String> {
        run_sql_conn(&self.conn, sql, max_rows)
    }

    pub fn saved_queries(&self) -> Result<Vec<SavedQuery>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, sql FROM __massar_saved_queries ORDER BY name")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(SavedQuery {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    sql: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn save_query(&self, name: &str, sql: &str) -> Result<i64, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Indiquez un nom pour la requête.".into());
        }
        let existing_id = self
            .conn
            .query_row(
                "SELECT id FROM __massar_saved_queries WHERE name = ?1",
                [name],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let id = if let Some(id) = existing_id {
            self.conn
                .execute_batch(&format!(
                    "DROP TABLE IF EXISTS {}",
                    quote_ident(&query_cache_table(id))
                ))
                .map_err(|e| e.to_string())?;
            self.conn
                .execute(
                    "UPDATE __massar_saved_queries SET sql = ?1 WHERE id = ?2",
                    rusqlite::params![sql, id],
                )
                .map_err(|e| e.to_string())?;
            id
        } else {
            self.conn
                .execute(
                    "INSERT INTO __massar_saved_queries (name, sql) VALUES (?1, ?2)",
                    rusqlite::params![name, sql],
                )
                .map_err(|e| e.to_string())?;
            self.conn.last_insert_rowid()
        };
        Ok(id)
    }

    pub fn invalidate_query_caches(&self) -> Result<(), String> {
        let ids = self
            .saved_queries()?
            .into_iter()
            .map(|query| query.id)
            .collect::<Vec<_>>();
        for id in ids {
            self.conn
                .execute_batch(&format!(
                    "DROP TABLE IF EXISTS {}",
                    quote_ident(&query_cache_table(id))
                ))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn query_cache_table(id: i64) -> String {
    format!("__massar_query_cache_{id}")
}

pub(crate) fn run_saved_query_page(
    conn: &Connection,
    query_id: i64,
    sql: &str,
    offset: usize,
    page_size: usize,
    refresh_cache: bool,
) -> Result<(QResult, i64, bool), String> {
    let cache_table = query_cache_table(query_id);
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [&cache_table],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if refresh_cache || !exists {
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS {};
             CREATE TABLE {} AS {sql}",
            quote_ident(&cache_table),
            quote_ident(&cache_table)
        ))
        .map_err(|e| format!("Création du cache de la requête : {e}"))?;
    }

    let count: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM {}", quote_ident(&cache_table)),
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let page_sql = format!(
        "SELECT * FROM {} LIMIT {} OFFSET {offset}",
        quote_ident(&cache_table),
        page_size.saturating_add(1)
    );
    let (mut result, _) = run_sql_conn(conn, &page_sql, page_size.saturating_add(1))?;
    let has_more = result.rows.len() > page_size;
    result.rows.truncate(page_size);
    Ok((result, count, has_more))
}

pub(crate) fn count_query_rows(conn: &Connection, sql: &str) -> Result<i64, String> {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM ({sql}) AS \"__massar_count\""),
        [],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

pub(crate) fn is_internal_column(column: &str) -> bool {
    matches!(column, "_id" | "_parent_id")
}

/// Exécution d'une requête sur une connexion donnée (utilisable dans un fil séparé)
pub fn run_sql_conn(
    conn: &Connection,
    sql: &str,
    max_rows: usize,
) -> Result<(QResult, String), String> {
    let sql = sql.trim();
    if sql.is_empty() {
        return Err("Requête vide.".into());
    }
    let t0 = Instant::now();

    match conn.prepare(sql) {
        Ok(mut stmt) => {
            let col_count = stmt.column_count();
            if col_count == 0 {
                let n = stmt.execute([]).map_err(|e| e.to_string())?;
                let msg = format!("✓ {} ligne(s) affectée(s) en {:.1} ms", n, ms(t0));
                Ok((QResult::default(), msg))
            } else {
                let cols: Vec<String> = (0..col_count)
                    .map(|i| stmt.column_name(i).unwrap_or("?").to_string())
                    .collect();
                let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
                let mut out: Vec<Vec<String>> = Vec::new();
                let mut truncated = false;
                loop {
                    match rows.next() {
                        Ok(Some(r)) => {
                            if out.len() >= max_rows {
                                truncated = true;
                                break;
                            }
                            let mut row = Vec::with_capacity(col_count);
                            for i in 0..col_count {
                                let v: SqlValue = r.get(i).map_err(|e| e.to_string())?;
                                row.push(value_to_string(&v));
                            }
                            out.push(row);
                        }
                        Ok(None) => break,
                        Err(e) => return Err(e.to_string()),
                    }
                }
                let mut msg = format!("✓ {} ligne(s) en {:.1} ms", out.len(), ms(t0));
                if truncated {
                    msg = format!(
                        "⚠ affichage limité aux {max_rows} premières lignes — {}",
                        msg
                    );
                }
                Ok((QResult { cols, rows: out }, msg))
            }
        }
        Err(_) => {
            // Pas une requête qui retourne des lignes : on exécute en lot
            conn.execute_batch(sql).map_err(|e| e.to_string())?;
            let msg = format!("✓ Requête exécutée en {:.1} ms", ms(t0));
            Ok((QResult::default(), msg))
        }
    }
}

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub fn value_to_string(v: &SqlValue) -> String {
    match v {
        SqlValue::Null => String::new(),
        SqlValue::Integer(i) => i.to_string(),
        SqlValue::Real(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", *f as i64)
            } else {
                format!("{}", f)
            }
        }
        SqlValue::Text(s) => s.clone(),
        SqlValue::Blob(b) => format!("<{} octets>", b.len()),
    }
}

pub fn ms(t0: Instant) -> f64 {
    t0.elapsed().as_secs_f64() * 1000.0
}

// ---------------- Dernière base ouverte (persistance légère) ----------------

pub(crate) fn config_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("massar_xml"))
}

pub(crate) fn last_db_path() -> Option<PathBuf> {
    let p = config_dir()?.join("last_db.txt");
    std::fs::read_to_string(p).ok().map(PathBuf::from)
}

pub(crate) fn save_last_db(path: &Path) {
    if let Some(dir) = config_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("last_db.txt"), path.to_string_lossy().as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_comptes_de_tables_sont_des_nombres_exactes_de_lignes() {
        let db = Db::open(PathBuf::from(":memory:")).unwrap();
        db.conn
            .execute_batch(
                "CREATE TABLE rows_test (value INTEGER);
                 INSERT INTO rows_test VALUES (1), (2), (3), (4), (5), (6), (7);",
            )
            .unwrap();

        let tables = db.tables().unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].0, "rows_test");
        assert_eq!(tables[0].1, 7);
    }

    #[test]
    fn les_requetes_enregistrees_reutilisent_un_cache_persistant_jusqua_actualisation() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE source (value INTEGER); INSERT INTO source VALUES (1), (2);",
        )
        .unwrap();
        let sql = "SELECT value FROM source ORDER BY value";

        let (first_page, total, has_more) =
            run_saved_query_page(&conn, 7, sql, 0, 1, false).unwrap();
        assert_eq!(total, 2);
        assert_eq!(first_page.rows, vec![vec!["1".to_string()]]);
        assert!(has_more);

        conn.execute("INSERT INTO source VALUES (3)", []).unwrap();
        let (_, cached_total, _) = run_saved_query_page(&conn, 7, sql, 0, 1, false).unwrap();
        assert_eq!(cached_total, 2);

        let (_, refreshed_total, _) = run_saved_query_page(&conn, 7, sql, 0, 1, true).unwrap();
        assert_eq!(refreshed_total, 3);
    }

    #[test]
    fn le_compte_total_respecte_la_requete_complete() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE source (value INTEGER); INSERT INTO source VALUES (1), (2), (3);",
        )
        .unwrap();

        assert_eq!(
            count_query_rows(&conn, "SELECT value FROM source WHERE value > 1").unwrap(),
            2
        );
    }

    #[test]
    fn enregistrer_une_requete_met_a_jour_son_sql_et_invalide_son_cache() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE __massar_saved_queries (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                sql TEXT NOT NULL
            );
            CREATE TABLE source (value INTEGER);
            INSERT INTO source VALUES (1);",
        )
        .unwrap();
        let db = Db {
            conn,
            path: PathBuf::new(),
        };
        let id = db
            .save_query("Ma requête", "SELECT value FROM source")
            .unwrap();
        run_saved_query_page(&db.conn, id, "SELECT value FROM source", 0, 10, false).unwrap();

        assert_eq!(
            db.save_query("Ma requête", "SELECT value FROM source WHERE value > 1")
                .unwrap(),
            id
        );
        assert_eq!(
            db.saved_queries().unwrap()[0].sql,
            "SELECT value FROM source WHERE value > 1"
        );
        let (_, total, _) = run_saved_query_page(
            &db.conn,
            id,
            "SELECT value FROM source WHERE value > 1",
            0,
            10,
            false,
        )
        .unwrap();
        assert_eq!(total, 0);
    }
}
