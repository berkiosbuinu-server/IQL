# IQL 1.8.0

- Ajout du transport TLS natif au serveur IDB via rustls.
- Chargement de la chaîne de certificats PEM et de la clé privée PEM depuis le manifeste.
- TLS activé lorsque `tls` est défini ; TCP en clair conservé uniquement pour développement/réseau privé.
- Exemple de configuration TLS et guide de déploiement ajoutés.
- Base multi-tenant, authentification et admission control de 1.7.0 conservés.

Validation : archive et cohérence structurelle vérifiées. La compilation et les tests Rust
doivent encore être exécutés dans un environnement équipé de Cargo/rustc.
