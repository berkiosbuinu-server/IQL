# 3.4.1 — correctifs idb-core (A0)

- Compilation : suppression des sequences `\n` litterales dans `mvcc.rs`, ajout de `put_u64` dans `mvcc_disk_index.rs`, accolades du module de tests.
- Correctif de fond : l'ajout au sidecar MVCC pagine pouvait se faire dans le desordre et l'erreur etait ignoree (documents invisibles apres reouverture). Ajout d'un verrou d'ordre de commit ; si l'ajout echoue, l'index pagine est desactive au lieu de masquer des documents.
- Tests : 2 tests perimes mis a jour, identifiants de test uniques (`test_unique_id`), 2 tests de non-regression.
- Verifie : `idb-core` seule, 104 tests verts. Les autres crates n'ont pas pu etre compilees (pas de reseau) : a verifier avec `cargo test --workspace`.
- Connu : sous forte contention (32 ecrivains) `put`/`delete` echouent explicitement apres 64 tentatives (pas de perte). Ecarts rustfmt (334) et clippy non traites : commit de formatage separe a prevoir.
