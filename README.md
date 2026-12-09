<img src="assets/icon.svg" width="64" height="64" alt="">

# massar_xml

Application de bureau en Rust : importez vos fichiers XML dans une **base locale SQLite** (équivalent moderne et rapide de MS Access), puis interrogez vos données en **mode visuel** ou en **SQL**, avec export CSV.

## Compilation

```bash
cargo build --release   # binaire unique : target/release/massar_xml
```

## Utilisation

1. **Créer une base** (ou la rouvrir) — le fichier `.db` est un vrai fichier portable, copiable comme un Access.
2. **Importer des XML** — un ou plusieurs fichiers à la fois. La hiérarchie est aplatie automatiquement :
   - les attributs et les éléments simples deviennent des **colonnes** ;
   - les éléments répétés ou complexes deviennent des **tables**, reliées par `_id` / `_parent_id` ;
   - les types (entier, réel, texte) sont déduits automatiquement.
3. **Requête visuelle** — choisissez la table, cochez les colonnes, ajoutez des filtres (=, >, contient, commence par…), un tri et une limite ; le SQL est généré pour vous.
4. **SQL** — éditeur avec `Ctrl+Entrée` pour exécuter, modèles de requêtes et affichage du temps d'exécution.
5. **Exporter CSV** les résultats de n'importe quelle requête.

La dernière base utilisée est rouverte automatiquement au démarrage.

## Tests

```bash
cargo test
```

Un fichier d'exemple est fourni : `exemple/clients.xml` (clients → commandes → articles).
