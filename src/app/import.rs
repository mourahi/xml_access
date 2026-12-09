//! Import des fichiers XML dans la base : boîte de dialogue, travail en
//! arrière-plan (thread) et journal d'import.
use std::path::{Path, PathBuf};
use rusqlite::Connection;
use std::sync::mpsc;
use crate::db::Db;
use crate::xml::import_xml;
use super::{App, ImportJob, Tab};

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

    pub(crate) fn poll_import(&mut self) {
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


fn import_one(db_path: &Path, xml_path: &Path) -> Result<(Vec<String>, usize), String> {
    let content = std::fs::read(xml_path).map_err(|e| format!("Lecture {} : {e}", xml_path.display()))?;
    let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    import_xml(&conn, &content)
}