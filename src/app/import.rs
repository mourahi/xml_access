//! Import des fichiers XML dans la base : boîte de dialogue, travail en
//! arrière-plan (thread) et journal d'import.
use super::{App, ImportJob, ImportMsg, Tab};
use crate::db::Db;
use crate::xml::import_xml_in_transaction;
use rusqlite::{Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

impl App {
    pub(crate) fn new_db(&mut self) {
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

    pub(crate) fn open_db(&mut self) {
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

    pub(crate) fn pick_and_import(&mut self) {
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

    pub(crate) fn start_import(&mut self, db_path: PathBuf, paths: Vec<PathBuf>) {
        let (tx, rx) = mpsc::channel();
        let total = paths.len();
        self.job = Some(ImportJob {
            rx,
            total,
            done: 0,
            changed: false,
        });
        self.status = format!("Import de {total} fichier(s) en cours…");
        std::thread::spawn(move || {
            let paths = order_paths_by_size(paths);
            let conn = match Connection::open(&db_path) {
                Ok(conn) => conn,
                Err(e) => {
                    let _ = tx.send(ImportMsg::Failed(format!("Ouverture de la base : {e}")));
                    for _ in 1..paths.len() {
                        let _ = tx.send(ImportMsg::Failed(
                            "Import annulé : base inaccessible.".into(),
                        ));
                    }
                    return;
                }
            };
            let _ = conn.pragma_update(None, "journal_mode", "WAL");
            let _ = conn.pragma_update(None, "synchronous", "NORMAL");
            let _ = conn.pragma_update(None, "busy_timeout", 5_000);

            for (p, size) in paths {
                let result = match size {
                    Ok(_) => import_one(&conn, &p),
                    Err(e) => Err(e),
                };
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.display().to_string());
                let msg = match result {
                    Ok(ImportOutcome::Imported(tables, rows)) => {
                        ImportMsg::Imported { name, tables, rows }
                    }
                    Ok(ImportOutcome::Skipped) => ImportMsg::Skipped(name),
                    Err(error) => ImportMsg::Failed(error),
                };
                let _ = tx.send(msg);
            }
        });
    }

    pub(crate) fn poll_import(&mut self) {
        let mut msgs = Vec::new();
        let mut finished = false;
        if let Some(job) = &mut self.job {
            loop {
                match job.rx.try_recv() {
                    Ok(m) => {
                        job.done += 1;
                        msgs.push(m);
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if job.done < job.total {
                            let completed = job.done;
                            job.done = job.total;
                            msgs.push(ImportMsg::Failed(format!(
                                "Import interrompu après {}/{} fichier(s).",
                                completed, job.total
                            )));
                        }
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            finished = job.done >= job.total;
        }
        for m in msgs {
            match m {
                ImportMsg::Imported { name, tables, rows } => {
                    if let Some(job) = &mut self.job {
                        job.changed = true;
                    }
                    self.log(format!(
                        "[OK] {name} → {} table(s), {rows} ligne(s) : {}",
                        tables.len(),
                        tables.join(", ")
                    ));
                }
                ImportMsg::Skipped(name) => {
                    self.log(format!(
                        "[INFO] {name} : déjà importé à l'identique, ignoré."
                    ));
                }
                ImportMsg::Failed(error) => self.log(format!("[ERREUR] {error}")),
            }
        }
        if finished {
            let changed = self.job.as_ref().is_some_and(|job| job.changed);
            self.job = None;
            self.status = "Import terminé.".into();
            if changed {
                self.table_dirty = true;
                self.invalidate_saved_query_caches();
                self.refresh_tables();
            }
        }
    }

    pub(crate) fn import_manual(&mut self) {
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
}

fn order_paths_by_size(paths: Vec<PathBuf>) -> Vec<(PathBuf, Result<u64, String>)> {
    let mut paths: Vec<_> = paths
        .into_iter()
        .map(|path| {
            let size = std::fs::metadata(&path)
                .map(|metadata| metadata.len())
                .map_err(|e| format!("Lecture {} : {e}", path.display()));
            (path, size)
        })
        .collect();
    paths.sort_by_key(|(_, size)| size.as_ref().copied().unwrap_or(u64::MAX));
    paths
}

fn import_one(conn: &Connection, xml_path: &Path) -> Result<ImportOutcome, String> {
    let resolved_path = xml_path
        .canonicalize()
        .map_err(|e| format!("Résolution {} : {e}", xml_path.display()))?;
    let content = std::fs::read(&resolved_path)
        .map_err(|e| format!("Lecture {} : {e}", resolved_path.display()))?;
    let fingerprint = content_fingerprint(&content);
    if let Some((source_id, previous_fingerprint)) = source_for_path(conn, &resolved_path)? {
        if previous_fingerprint.as_deref() == Some(&fingerprint) {
            return Ok(ImportOutcome::Skipped);
        }
        let (tables, rows) =
            replace_source_tables(conn, source_id, &resolved_path, &content, &fingerprint)?;
        return Ok(ImportOutcome::Imported(tables, rows));
    }

    let (tables, rows) = import_new_source(conn, &resolved_path, &content, &fingerprint)?;
    Ok(ImportOutcome::Imported(tables, rows))
}

enum ImportOutcome {
    Imported(Vec<String>, usize),
    Skipped,
}

fn content_fingerprint(content: &[u8]) -> String {
    let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58du128;
    for byte in content {
        hash ^= u128::from(*byte);
        hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013bu128);
    }
    format!("fnv128:{hash:032x}")
}

fn import_new_source(
    conn: &Connection,
    xml_path: &Path,
    content: &[u8],
    fingerprint: &str,
) -> Result<(Vec<String>, usize), String> {
    ensure_source_schema(conn)?;
    crate::xml::cleanup_junk_tables(conn)?;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| format!("Début de l'import XML : {e}"))?;
    let result = (|| {
        let (tables, rows) = import_xml_in_transaction(conn, content)?;
        record_xml_tables(conn, xml_path, &tables, fingerprint)?;
        Ok((tables, rows))
    })();

    match result {
        Ok(imported) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| format!("Validation de l'import XML : {e}"))?;
            Ok(imported)
        }
        Err(error) => {
            conn.execute_batch("ROLLBACK")
                .map_err(|e| format!("{error}; annulation impossible : {e}"))?;
            Err(error)
        }
    }
}

fn ensure_source_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS __massar_xml_sources (
            source_id INTEGER PRIMARY KEY,
            source_path TEXT NOT NULL UNIQUE,
            content_fingerprint TEXT
        );
        CREATE TABLE IF NOT EXISTS __massar_xml_tables (
            table_name TEXT PRIMARY KEY,
            source_id INTEGER NOT NULL
        );",
    )
    .map_err(|e| format!("Enregistrement des sources XML : {e}"))?;
    let has_fingerprint: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM pragma_table_info('__massar_xml_sources')
                WHERE name = 'content_fingerprint'
            )",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !has_fingerprint {
        conn.execute(
            "ALTER TABLE __massar_xml_sources ADD COLUMN content_fingerprint TEXT",
            [],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn source_for_path(
    conn: &Connection,
    xml_path: &Path,
) -> Result<Option<(i64, Option<String>)>, String> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM sqlite_master
                WHERE type = 'table' AND name = '__massar_xml_sources'
            )",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !exists {
        return Ok(None);
    }
    ensure_source_schema(conn)?;
    let source_path = xml_path.to_string_lossy().to_string();
    conn.query_row(
        "SELECT source_id, content_fingerprint FROM __massar_xml_sources WHERE source_path = ?1",
        [source_path],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn replace_source_tables(
    conn: &Connection,
    source_id: i64,
    xml_path: &Path,
    content: &[u8],
    fingerprint: &str,
) -> Result<(Vec<String>, usize), String> {
    let mut stmt = conn
        .prepare("SELECT table_name FROM __massar_xml_tables WHERE source_id = ?1")
        .map_err(|e| e.to_string())?;
    let old_tables = stmt
        .query_map([source_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| format!("Début du remplacement XML : {e}"))?;
    let result = (|| {
        crate::xml::cleanup_junk_tables(conn)?;
        for table in old_tables {
            conn.execute_batch(&format!(
                "DROP TABLE IF EXISTS {}",
                crate::db::quote_ident(&table)
            ))
            .map_err(|e| format!("Suppression de la table « {table} » : {e}"))?;
        }
        conn.execute(
            "DELETE FROM __massar_xml_tables WHERE source_id = ?1",
            [source_id],
        )
        .map_err(|e| e.to_string())?;

        let mut cache_stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table' AND name LIKE '__massar_query_cache_%'",
            )
            .map_err(|e| e.to_string())?;
        let caches = cache_stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        drop(cache_stmt);
        for cache in caches {
            conn.execute_batch(&format!("DROP TABLE {}", crate::db::quote_ident(&cache)))
                .map_err(|e| e.to_string())?;
        }

        let (tables, rows) = import_xml_in_transaction(conn, content)?;
        record_xml_tables(conn, xml_path, &tables, fingerprint)?;
        Ok((tables, rows))
    })();

    match result {
        Ok(imported) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| format!("Validation du remplacement XML : {e}"))?;
            Ok(imported)
        }
        Err(error) => {
            conn.execute_batch("ROLLBACK")
                .map_err(|e| format!("{error}; annulation impossible : {e}"))?;
            Err(error)
        }
    }
}

fn record_xml_tables(
    conn: &Connection,
    xml_path: &Path,
    tables: &[String],
    fingerprint: &str,
) -> Result<(), String> {
    ensure_source_schema(conn)?;
    let source_path = xml_path.to_string_lossy().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO __massar_xml_sources
         (source_path, content_fingerprint) VALUES (?1, ?2)",
        rusqlite::params![source_path, fingerprint],
    )
    .map_err(|e| format!("Enregistrement de {} : {e}", xml_path.display()))?;
    conn.execute(
        "UPDATE __massar_xml_sources SET content_fingerprint = ?1 WHERE source_path = ?2",
        rusqlite::params![fingerprint, source_path],
    )
    .map_err(|e| format!("Mise à jour de la source {} : {e}", xml_path.display()))?;
    let source_id: i64 = conn
        .query_row(
            "SELECT source_id FROM __massar_xml_sources WHERE source_path = ?1",
            [source_path],
            |row| row.get(0),
        )
        .map_err(|e| format!("Lecture de la source {} : {e}", xml_path.display()))?;

    for table in tables {
        conn.execute(
            "INSERT OR IGNORE INTO __massar_xml_tables (table_name, source_id) VALUES (?1, ?2)",
            rusqlite::params![table, source_id],
        )
        .map_err(|e| format!("Association de la table {table} à son XML : {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        content_fingerprint, import_one, order_paths_by_size, record_xml_tables, ImportOutcome,
    };
    use crate::db::Db;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn sorts_imports_from_smallest_to_largest() {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "massar_xml_import_order_{}_{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let small = dir.join("small.xml");
        let medium = dir.join("medium.xml");
        let large = dir.join("large.xml");
        fs::write(&small, b"<r/>").unwrap();
        fs::write(&medium, b"<root/>").unwrap();
        fs::write(&large, b"<root><child/></root>").unwrap();

        let ordered = order_paths_by_size(vec![
            PathBuf::from(&large),
            PathBuf::from(&small),
            PathBuf::from(&medium),
        ]);

        assert_eq!(
            ordered
                .into_iter()
                .map(|(path, size)| (path, size.unwrap()))
                .collect::<Vec<_>>(),
            vec![(small.clone(), 4), (medium.clone(), 7), (large.clone(), 21),]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn records_xml_sources_for_tables_without_showing_metadata_tables() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE alpha (value); CREATE TABLE beta (value); CREATE TABLE gamma (value);",
        )
        .unwrap();
        let first = vec!["alpha".into(), "beta".into()];
        let second = vec!["beta".into(), "gamma".into()];

        record_xml_tables(
            &conn,
            PathBuf::from("/imports/first.xml").as_path(),
            &first,
            &content_fingerprint(b"first"),
        )
        .unwrap();
        record_xml_tables(
            &conn,
            PathBuf::from("/imports/second.xml").as_path(),
            &second,
            &content_fingerprint(b"second"),
        )
        .unwrap();

        let db = Db {
            conn,
            path: PathBuf::from(":memory:"),
        };
        let sources = db.table_xml_sources().unwrap();
        assert_eq!(sources["alpha"].1, "/imports/first.xml");
        assert_eq!(sources["beta"].1, "/imports/first.xml");
        assert_eq!(sources["gamma"].1, "/imports/second.xml");
        assert_eq!(
            db.tables()
                .unwrap()
                .into_iter()
                .map(|(name, _, _)| name)
                .collect::<Vec<_>>(),
            vec!["alpha", "beta", "gamma"]
        );
    }

    #[test]
    fn un_import_identique_est_ignore_et_un_fichier_modifie_remplace_ses_tables() {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "massar_xml_idempotent_import_{}_{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("source.xml");
        let conn = rusqlite::Connection::open_in_memory().unwrap();

        fs::write(&path, b"<root><row><value>first</value></row></root>").unwrap();
        assert!(matches!(
            import_one(&conn, &path).unwrap(),
            ImportOutcome::Imported(_, 1)
        ));
        assert!(matches!(
            import_one(&conn, &path).unwrap(),
            ImportOutcome::Skipped
        ));
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM row", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);

        fs::write(&path, b"<root><row><value>updated</value></row></root>").unwrap();
        assert!(matches!(
            import_one(&conn, &path).unwrap(),
            ImportOutcome::Imported(_, 1)
        ));
        let value: String = conn
            .query_row("SELECT value FROM row", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, "updated");
        fs::remove_dir_all(dir).unwrap();
    }
}
