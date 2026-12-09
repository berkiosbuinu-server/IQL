# Documentation de travail

- `adr/` : registre des decisions D0-D8 (statut : acceptees provisoirement, a confirmer par l'auteur — porte G1).
- `../spec/canon1/` : contrat d'identite canonique (spec, schema JSON, implementations Python et JavaScript, vecteurs, tests).
- `theorie/` : noyau formel du Tome I v2 (B3), avec `../spec/metric1/` (métrique de référence et tests).
- `RAPPORT_A0_B1_B2.md` : rapport d'execution des etapes A0, B1, B2.

Tests du contrat (depuis `spec/canon1`) :

    python -I -m unittest discover -s tests -p "test_contract.py" -v
    node reference/run_vectors.js
