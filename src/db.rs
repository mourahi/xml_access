use rusqlite::{types::Value as SqlValue, Connection};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Résultat de requête affichable : colonnes + lignes (valeurs en texte).
#[derive(Clone, Debug, Default)]
pub struct QResult {
    pub cols: Vec<String>,
    pub rows: Vec<Vec<String>>,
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
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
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
                .query_row(&format!("SELECT COUNT(*) FROM {}", quote_ident(&name)), [], |r| r.get(0))
                .unwrap_or(0);
            let cols = self.columns(&name).len();
            out.push((name, rows, cols));
        }
        Ok(out)
    }

    /// Colonnes d'une table, dans l'ordre
    pub fn columns(&self, table: &str) -> Vec<String> {
        let mut stmt = match self.conn.prepare(&format!("PRAGMA table_info({})", quote_ident(table))) {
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
                    let n = stmt
                        .execute([])
                        .map_err(|e| e.to_string())?;
                    let msg = format!("✓ {} ligne(s) affectée(s) en {:.1} ms", n, ms(t0));
                    Ok((QResult::default(), msg))
                } else {
                    let cols: Vec<String> = (0..col_count)
                        .map(|i| stmt.column_name(i).unwrap_or("?").to_string())
                        .collect();
                    let mut rows = stmt
                        .query([])
                        .map_err(|e| e.to_string())?;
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
                    let mut msg = format!(
                        "✓ {} ligne(s) en {:.1} ms",
                        out.len(),
                        ms(t0)
                    );
                    if truncated {
                        msg = format!("⚠ affichage limité aux {max_rows} premières lignes — {}", msg);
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
