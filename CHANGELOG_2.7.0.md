# IQL 2.7.0

## Ajout
- Nouveau module expérimental `DiskMvccIndex` : index MVCC trié sur disque, découpé en pages de 4 Kio.
- Ouverture avec répertoire clairsemé en RAM plutôt que chargement de tous les enregistrements.
- Lecture de page avec vérification de checksum et recherche de l’état visible à une révision donnée.
- Construction atomique via fichier temporaire et synchronisation disque.

## Limites
- Le moteur `MvccDatabase` continue d’utiliser son index en mémoire : l’intégration active et transactionnelle reste à faire.
- Pas de mises à jour incrémentales, de vacuum, ni de leases de snapshots dans cette version.
- Compilation et tests Rust doivent être exécutés dans un environnement disposant de Rust.
