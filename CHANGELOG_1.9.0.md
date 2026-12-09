# IQL 1.9.0

- Ajout de `ConcurrentDatabase`, handle clonable multi-thread.
- File de commandes bornée pour admission et contre-pression des producteurs.
- Séquenceur de commit unique par base avec ordre WAL linéarisable.
- Ajout de transactions `batch` multi-documents dans l'acteur.
- Serveur IDB migré vers le writer actor : plusieurs sessions peuvent soumettre des écritures simultanément.
- Nouvelle opération IQLP `document.batch` (1 à 1 000 opérations).
- Tests Rust ajoutés pour 8 producteurs concurrents et batch atomique.
- TLS natif rustls de 1.8 conservé.

Limites : séquenceur unique par base, lectures également sérialisées, pas de multi-processus
ni de MVCC. Compilation/tests Rust à effectuer avec Cargo avant production.
