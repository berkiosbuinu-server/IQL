# IQL 2.7.0 — format d’index MVCC paginé

## Objectif

Cette version introduit un format d’index MVCC trié sur disque. Il sépare les métadonnées de version (identifiant, révision, état) des payloads, qui restent dans le WAL IDB. À l’ouverture, seul le répertoire clairsemé des pages est conservé en mémoire. Les pages sont chargées à la demande et contrôlées par checksum.

## API expérimentale

```rust
use idb_core::{DiskMvccIndex, DiskVersionRecord, DiskVersionState};

let records = vec![
    DiskVersionRecord { id: "client/1".into(), revision: 1, state: DiskVersionState::Live },
    DiskVersionRecord { id: "client/1".into(), revision: 4, state: DiskVersionState::Tombstone },
];
DiskMvccIndex::build("clients.mvcc-pages", &records)?;
let index = DiskMvccIndex::open("clients.mvcc-pages")?;
let visible = index.get_visible("client/1", 2)?;
# Ok::<(), std::io::Error>(())
```

`DiskMvccIndex::open` ne charge pas les enregistrements de toutes les pages. `read_page` vérifie le checksum de la page consultée. `get_visible` recherche l’état le plus récent du document qui ne dépasse pas le snapshot demandé.

## Format et garanties

- Enregistrements triés strictement par `(id, revision)` ; doublons et ordre incorrect refusés à la construction.
- Pages de données plafonnées à 4096 octets.
- Répertoire clairsemé en RAM : première clé, révision, offset, longueur et checksum par page.
- Checksum FNV-1a 64 bits par page ; détection des pages altérées à la lecture.
- Construction dans un fichier temporaire, flush + `sync_all`, puis remplacement du fichier cible. Sur les plateformes où `rename` ne remplace pas un fichier existant, le fallback supprime l’ancien fichier avant le renommage ; conserver une sauvegarde pour les données critiques.
- Les payloads ne sont pas copiés dans cet index.

## Limites importantes

Cette API est une brique expérimentale et autonome. **Le `MvccDatabase` existant continue d’utiliser son `VersionIndex` en RAM** pour ses opérations normales ; ce format n’est pas encore le répertoire actif de MVCC. La construction prend actuellement une tranche `&[DiskVersionRecord]`, donc l’appelant doit préparer les enregistrements. Le répertoire clairsemé reste proportionnel au nombre de pages. L’intégration transactionnelle avec le WAL, les mises à jour incrémentales, le cache de pages partagé et le vacuum avec leases de snapshots sont les étapes suivantes.

Le format n’est pas encore une garantie de compatibilité durable entre toutes les versions. Conserver une copie du WAL et des sauvegardes avant tout essai.
