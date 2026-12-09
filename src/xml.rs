use quick_xml::events::Event;
use quick_xml::Reader;
use rusqlite::{params_from_iter, types::Value as SqlValue, Connection};
use std::collections::HashMap;

/// Nœud XML simplifié
#[derive(Debug, Clone)]
pub struct Node {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    /// Feuille = pas d'élément enfant ni d'attribut → devient une colonne du parent
    fn is_leaf(&self) -> bool {
        self.children.is_empty() && self.attrs.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Analyse du fichier XML
// ---------------------------------------------------------------------------

fn local_name(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    s.rsplit(':').next().unwrap_or(&s).to_string()
}

/// Attribut réservé XML (xml:space, xml:lang, xmlns*, xsi:*) — pas une donnée,
/// ne doit jamais devenir une colonne.
fn reserved_attr(raw: &[u8]) -> bool {
    let s = String::from_utf8_lossy(raw);
    s.starts_with("xml:")
        || s.starts_with("xmlns")
        || s.starts_with("xsi:")
        || s.starts_with("xlink:")
}

pub fn parse_xml(content: &[u8]) -> Result<Node, String> {
    let mut reader = Reader::from_reader(content);
    reader.config_mut().trim_text(true);

    let mut root: Option<Node> = None;
    let mut stack: Vec<Node> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = local_name(e.name().as_ref());
                let mut attrs = Vec::new();
                for a in e.attributes() {
                    let a = a.map_err(|e| e.to_string())?;
                    if reserved_attr(a.key.as_ref()) {
                        continue;
                    }
                    let key = local_name(a.key.as_ref());
                    let val = a
                        .decode_and_unescape_value(reader.decoder())
                        .map_err(|e| e.to_string())?
                        .to_string();
                    attrs.push((key, val));
                }
                stack.push(Node { tag, attrs, text: String::new(), children: Vec::new() });
            }
            Ok(Event::Empty(e)) => {
                let tag = local_name(e.name().as_ref());
                let mut attrs = Vec::new();
                for a in e.attributes() {
                    let a = a.map_err(|e| e.to_string())?;
                    if reserved_attr(a.key.as_ref()) {
                        continue;
                    }
                    let key = local_name(a.key.as_ref());
                    let val = a
                        .decode_and_unescape_value(reader.decoder())
                        .map_err(|e| e.to_string())?
                        .to_string();
                    attrs.push((key, val));
                }
                let node = Node { tag, attrs, text: String::new(), children: Vec::new() };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => root = Some(node),
                }
            }
            Ok(Event::End(_)) => {
                let node = stack.pop().ok_or("XML mal formé")?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => root = Some(node),
                }
            }
            Ok(Event::Text(t)) => {
                if let Some(n) = stack.last_mut() {
                    if let Ok(s) = t.decode() {
                        n.text.push_str(s.trim());
                    }
                }
            }
            Ok(Event::CData(t)) => {
                if let Some(n) = stack.last_mut() {
                    n.text.push_str(&String::from_utf8_lossy(t.as_ref()));
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(format!("Erreur XML : {e}")),
        }
    }

    root.ok_or_else(|| "Fichier XML vide.".to_string())
}

// ---------------------------------------------------------------------------
// Aplatissement en tables
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum ColKind {
    Attr,
    LeafChild,
    Text,
}

#[derive(Clone)]
struct ColSpec {
    kind: ColKind,
    source: String, // nom d'attribut ou balise enfant ; vide pour Text
    name: String,   // nom final de colonne SQL
}

struct TSpec {
    name: String,
    cols: Vec<ColSpec>,
    types: Vec<u8>, // 0 = texte, 1 = entier, 2 = réel (rempli par l'inférence)
}

#[derive(Default)]
struct Registry {
    tables: Vec<TSpec>,
    map: HashMap<String, usize>,
}

fn sanitize(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() {
        s = "col".into();
    }
    if s.chars().next().unwrap().is_ascii_digit() {
        s = format!("c_{s}");
    }
    s
}

impl Registry {
    fn table_for(&mut self, tag: &str) -> usize {
        if let Some(&i) = self.map.get(tag) {
            return i;
        }
        let name = tag.to_string();
        self.tables.push(TSpec { name, cols: Vec::new(), types: Vec::new() });
        let i = self.tables.len() - 1;
        self.map.insert(tag.to_string(), i);
        i
    }

    fn add_col(&mut self, ti: usize, kind: ColKind, source: &str) {
        let t = &mut self.tables[ti];
        if t.cols.iter().any(|c| c.kind == kind && c.source == source) {
            return;
        }
        // Nom unique dans la table ("_id" et "_parent_id" sont réservés)
        let mut used: std::collections::HashSet<String> =
            t.cols.iter().map(|c| c.name.clone()).collect();
        used.insert("_id".into());
        used.insert("_parent_id".into());
        let base = if kind == ColKind::Text {
            "_text".to_string()
        } else {
            sanitize(source)
        };
        let mut name = base.clone();
        let mut n = 2;
        while used.contains(&name) {
            name = format!("{base}_{n}");
            n += 1;
        }
        t.cols.push(ColSpec { kind, source: source.to_string(), name });
        t.types.push(0);
    }

    fn col_type_decl(kind: u8) -> &'static str {
        match kind {
            1 => "INTEGER",
            2 => "REAL",
            _ => "TEXT",
        }
    }
}

fn coerce(s: &str) -> SqlValue {
    let t = s.trim();
    if t.is_empty() {
        return SqlValue::Null;
    }
    if let Ok(i) = t.parse::<i64>() {
        return SqlValue::Integer(i);
    }
    if let Ok(f) = t.parse::<f64>() {
        return SqlValue::Real(f);
    }
    match t.to_ascii_lowercase().as_str() {
        "true" => return SqlValue::Integer(1),
        "false" => return SqlValue::Integer(0),
        _ => {}
    }
    SqlValue::Text(t.to_string())
}

/// Première passe : recenser les tables et leurs colonnes
fn collect(reg: &mut Registry, elem: &Node) {
    let ti = reg.table_for(&elem.tag);
    for (k, _) in &elem.attrs {
        reg.add_col(ti, ColKind::Attr, k);
    }
    if !elem.text.trim().is_empty() {
        reg.add_col(ti, ColKind::Text, "");
    }
    for c in &elem.children {
        if c.is_leaf() {
            reg.add_col(ti, ColKind::LeafChild, &c.tag);
        } else {
            collect(reg, c);
        }
    }
}

/// Deuxième passe : inférer le type de chaque colonne (majorité des valeurs)
fn infer(reg: &mut Registry, elem: &Node) {
    let ti = reg.table_for(&elem.tag);
    // Clone la liste des colonnes pour éviter les conflits d'emprunt
    let cols: Vec<ColSpec> = reg.tables[ti].cols.clone();
    let values = extract_row_values(&cols, elem);
    for (i, v) in values.iter().enumerate() {
        let k = match v {
            SqlValue::Null => None,
            SqlValue::Integer(_) => Some(1u8),
            SqlValue::Real(_) => Some(2u8),
            SqlValue::Text(_) => Some(0u8),
            SqlValue::Blob(_) => Some(0u8),
        };
        if let Some(k) = k {
            let t = &mut reg.tables[ti];
            // 0 (texte) domine, puis 2 (réel), puis 1 (entier)
            let cur = t.types[i];
            if k > cur || (k == 0 && cur != 0) {
                t.types[i] = k;
            }
        }
    }
    for c in &elem.children {
        if !c.is_leaf() {
            infer(reg, c);
        }
    }
}

/// Valeurs d'une ligne alignées sur les colonnes du schéma
fn extract_row_values(cols: &[ColSpec], elem: &Node) -> Vec<SqlValue> {
    cols.iter()
        .map(|c| match c.kind {
            ColKind::Attr => elem
                .attrs
                .iter()
                .find(|(k, _)| *k == c.source)
                .map(|(_, v)| coerce(v))
                .unwrap_or(SqlValue::Null),
            ColKind::Text => {
                let t = elem.text.trim();
                if t.is_empty() {
                    SqlValue::Null
                } else {
                    coerce(t)
                }
            }
            ColKind::LeafChild => {
                // Feuilles répétées avec la même balise → valeurs jointes par " | "
                let mut vals: Vec<String> = Vec::new();
                for ch in &elem.children {
                    if ch.tag == c.source && ch.is_leaf() {
                        vals.push(ch.text.trim().to_string());
                    }
                }
                if vals.is_empty() {
                    SqlValue::Null
                } else {
                    coerce(&vals.join(" | "))
                }
            }
        })
        .collect()
}

/// Troisième passe : insertion des lignes
fn insert(conn: &Connection, reg: &Registry, elem: &Node, parent_id: Option<i64>) -> Result<(), String> {
    let ti = reg.map.get(&elem.tag).copied().unwrap();
    let t = &reg.tables[ti];
    let mut names: Vec<String> = vec!["\"_parent_id\"".into()];
    names.extend(t.cols.iter().map(|c| format!("\"{}\"", c.name)));
    let sql = format!(
        "INSERT INTO \"{}\" ({}) VALUES ({})",
        t.name,
        names.join(", "),
        vec!["?"; names.len()].join(", ")
    );

    let mut vals: Vec<SqlValue> = vec![parent_id.map(SqlValue::Integer).unwrap_or(SqlValue::Null)];
    vals.extend(extract_row_values(&t.cols, elem));

    conn.execute(&sql, params_from_iter(vals.iter()))
        .map_err(|e| format!("table {} : {e}", t.name))?;
    let id = conn.last_insert_rowid();

    for c in &elem.children {
        if !c.is_leaf() {
            insert(conn, reg, c, Some(id))?;
        }
    }
    Ok(())
}

/// Importe un fichier XML dans la base. Retourne (tables créées, nb de lignes insérées).
/// Supprime les tables parasites créées par les anciennes versions de
/// l'importeur (colonnes exactement _id, _parent_id, space — issue de
/// l'attribut réservé xml:space traité à tort comme une colonne).
fn drop_junk_tables(conn: &Connection) {
    let mut stmt = match conn.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    ) {
        Ok(s) => s,
        Err(_) => return,
    };
    let names: Vec<String> = match stmt.query_map([], |r| r.get::<_, String>(0)) {
        Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
        Err(_) => return,
    };
    drop(stmt);
    for name in names {
        let mut stmt = match conn.prepare(&format!("PRAGMA table_info(\"{name}\")")) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let cols: Vec<String> = match stmt.query_map([], |r| r.get::<_, String>(1)) {
            Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
            Err(_) => continue,
        };
        drop(stmt);
        if cols == ["_id", "_parent_id", "space"] {
            let _ = conn.execute(
                &format!("DROP TABLE \"{}\"", name.replace('"', "\"\"")),
                [],
            );
        }
    }
}

pub fn import_xml(conn: &Connection, content: &[u8]) -> Result<(Vec<String>, usize), String> {
    // Réparer une base importée avec une ancienne version
    drop_junk_tables(conn);

    let root = parse_xml(content)?;

    // La racine devient une table seulement si elle porte des attributs,
    // du texte ou des enfants-feuilles ; sinon ses enfants complexes
    // deviennent directement des lignes de niveau 1.
    let root_as_table = !root.attrs.is_empty()
        || !root.text.trim().is_empty()
        || root.children.iter().any(|c| c.is_leaf());

    // 1. Schéma
    let mut reg = Registry::default();
    if root_as_table {
        collect(&mut reg, &root);
    } else {
        for c in &root.children {
            if !c.is_leaf() {
                collect(&mut reg, c);
            }
        }
    }
    if reg.tables.is_empty() {
        return Err("Aucune donnée exploitable trouvée dans le fichier.".into());
    }

    // 2. Inférence des types
    if root_as_table {
        infer(&mut reg, &root);
    } else {
        for c in &root.children {
            if !c.is_leaf() {
                infer(&mut reg, c);
            }
        }
    }

    // 3. Création des tables
    for t in &reg.tables {
        let mut decls = vec![
            "\"_id\" INTEGER PRIMARY KEY".to_string(),
            "\"_parent_id\" INTEGER".to_string(),
        ];
        for (c, ty) in t.cols.iter().zip(t.types.iter()) {
            decls.push(format!("\"{}\" {}", c.name, Registry::col_type_decl(*ty)));
        }
        conn.execute(
            &format!("CREATE TABLE IF NOT EXISTS \"{}\" ({})", t.name, decls.join(", ")),
            [],
        )
        .map_err(|e| e.to_string())?;
    }

    // 4. Insertion (transaction)
    conn.execute_batch("BEGIN").map_err(|e| e.to_string())?;
    let mut count = 0usize;
    let res = (|| -> Result<(), String> {
        if root_as_table {
            insert(conn, &reg, &root, None)?;
            count += 1;
        }
        for c in &root.children {
            if !c.is_leaf() {
                insert(conn, &reg, c, None)?;
                count += 1;
            }
        }
        Ok(())
    })();
    match res {
        Ok(()) => {
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            Ok((reg.tables.iter().map(|t| t.name.clone()).collect(), count))
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use std::path::PathBuf;

    fn mem_db() -> Db {
        Db::open(PathBuf::from(":memory:")).unwrap()
    }

    #[test]
    fn test_basic_import() {
        let db = mem_db();
        let xml = br##"<catalogue>
            <livre id="1" annee="2020">
                <titre>Rust en pratique</titre>
                <prix devise="EUR">29.9</prix>
                <auteur><nom>Diallo</nom><prenom>Awa</prenom></auteur>
            </livre>
            <livre id="2" annee="2021">
                <titre>SQL moderne</titre>
                <prix devise="EUR">35</prix>
                <auteur><nom>Martin</nom><prenom>Paul</prenom></auteur>
            </livre>
        </catalogue>"##;
        let (tables, n) = import_xml(&db.conn, xml).unwrap();
        assert_eq!(tables, vec!["livre", "prix", "auteur"]);
        assert_eq!(n, 2);

        let (res, _) = db
            .run_sql("SELECT id, annee, titre FROM livre ORDER BY id", 100)
            .unwrap();
        assert_eq!(res.rows[0], vec!["1", "2020", "Rust en pratique"]);
        assert_eq!(res.rows[1], vec!["2", "2021", "SQL moderne"]);

        let (res, _) = db
            .run_sql(
                "SELECT l.titre, p._text, p.devise FROM livre l JOIN prix p ON p._parent_id = l._id WHERE l.id = 2",
                100,
            )
            .unwrap();
        assert_eq!(res.rows[0], vec!["SQL moderne", "35", "EUR"]);
    }

    #[test]
    fn test_repeated_leaves_and_attrs() {
        let db = mem_db();
        let xml = br#"<racine v="a"><item><tag>x</tag><tag>y</tag><n>3</n></item></racine>"#;
        let (tables, _) = import_xml(&db.conn, xml).unwrap();
        assert_eq!(tables, vec!["racine", "item"]);
        let (res, _) = db.run_sql("SELECT tag, n FROM item", 100).unwrap();
        assert_eq!(res.rows[0], vec!["x | y", "3"]);
    }

    #[test]
    fn test_tables_parasites_nettoyees() {
        let db = mem_db();
        // Table parasite créée par une ancienne version de l'importeur
        db.conn
            .execute(
                "CREATE TABLE \"CIN\" (_id INTEGER, _parent_id INTEGER, space TEXT)",
                [],
            )
            .unwrap();
        // Une table légitime ne doit PAS être touchée
        db.conn
            .execute("CREATE TABLE eleve (_id INTEGER, _parent_id INTEGER, nom TEXT)", [])
            .unwrap();
        import_xml(&db.conn, b"<r><eleve><nom>Test</nom></eleve></r>").unwrap();
        let (res, _) = db
            .run_sql("SELECT name FROM sqlite_master WHERE type='table'", 50)
            .unwrap();
        let tables: Vec<&str> = res.rows.iter().map(|r| r[0].as_str()).collect();
        assert!(!tables.contains(&"CIN"), "tables: {tables:?}");
        assert!(tables.contains(&"eleve"), "tables: {tables:?}");
    }

    #[test]
    fn test_xml_space_n_est_pas_une_colonne() {
        // xml:space="preserve" est un attribut réservé : l'élément doit rester
        // une feuille (colonne du parent), pas devenir une table avec une
        // colonne parasite "space".
        let db = mem_db();
        let xml = br##"<r><eleve><Lieu_naissance_Ar xml:space="preserve">Fes</Lieu_naissance_Ar></eleve></r>"##;
        import_xml(&db.conn, xml).unwrap();
        let (res, _) = db
            .run_sql("SELECT name FROM sqlite_master WHERE type='table'", 50)
            .unwrap();
        let tables: Vec<&str> = res.rows.iter().map(|r| r[0].as_str()).collect();
        assert!(tables.contains(&"eleve"), "tables: {tables:?}");
        assert!(!tables.contains(&"Lieu_naissance_Ar"), "tables: {tables:?}");
        let (res, _) = db
            .run_sql("SELECT eleve.Lieu_naissance_Ar FROM eleve", 10)
            .unwrap();
        assert_eq!(res.rows[0][0], "Fes");
    }

    #[test]
    fn test_encoding_latin1() {
        let db = mem_db();
        let mut xml = Vec::new();
        xml.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><r><n>");
        xml.extend_from_slice("École élémentaire".as_bytes());
        xml.extend_from_slice(b"</n></r>");
        // Réencode en latin-1
        let latin: Vec<u8> = "École élémentaire"
            .chars()
            .map(|c| c as u8)
            .collect();
        let mut full = Vec::new();
        full.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><r><n>");
        full.extend_from_slice(&latin);
        full.extend_from_slice(b"</n></r>");
        let _ = xml;
        let (res, _) = db
            .run_sql("SELECT 1", 10)
            .unwrap();
        assert_eq!(res.rows[0][0], "1");
        let (_, _) = import_xml(&db.conn, &full).unwrap();
        let (res, _) = db.run_sql("SELECT n FROM r", 10).unwrap();
        assert_eq!(res.rows[0][0], "École élémentaire");
    }
}
