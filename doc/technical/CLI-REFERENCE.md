# Référence CLI — Amethys Launcher

Cette référence décrit les commandes réellement exposées par `amethysctl`. Les commandes de lecture sont sans effet sur les installations de jeux. Les commandes de modification agissent sur les enregistrements locaux Amethys ; elles ne déplacent ni ne suppriment les fichiers des launchers officiels.

## Bibliothèque locale

### Lister les jeux

```sh
amethysctl games list
amethysctl games list --platform Steam
amethysctl games list --json
amethysctl games list --platform Steam --json
```

Le JSON de liste utilise le schéma versionné suivant :

- `schema_version` : version du format de sortie ;
- `read_only` : indique que la commande n'a modifié aucune donnée ;
- `total_games` : nombre d'entrées retournées ;
- `games` : entrées complètes, incluant les identifiants locaux, identités catalogue facultatives, plateforme, chemin principal, emplacements secondaires et exécutable configuré.

### Consulter les emplacements d'installation

```sh
amethysctl games locations <id>
amethysctl games locations <id> --json
amethysctl games locations --json <id>
```

La commande affiche l'installation principale et toutes les copies secondaires enregistrées pour une entrée locale. Les chemins identiques après résolution des alias sont dédoublonnés. Le rapport JSON est versionné (`schema_version: 1`), indique `read_only: true`, l'identifiant et le nom du jeu, le chemin principal, le nombre d'emplacements et chaque chemin avec son indicateur `primary`. Cette commande ne vérifie pas l'existence des dossiers et ne modifie aucune installation.

Les emplacements peuvent être gérés explicitement avec `games set-primary-location <id> <chemin>` et `games remove-location <id> <chemin>`. Le retrait ne supprime que l'enregistrement secondaire Amethys ; aucun fichier du jeu n'est supprimé.

### Rechercher dans la bibliothèque

```sh
amethysctl games search "witcher 3"
amethysctl games search cyberpunk steam
amethysctl games search --json cyberpunk steam
amethysctl games search cyberpunk steam --json
```

Tous les termes doivent correspondre aux métadonnées combinées du jeu. Le JSON contient `schema_version`, `read_only`, `query`, `total_results` et `games`. Une recherche vide ou une option `--json` répétée est rejetée avant toute connexion au Core.

### Détecter et vérifier

```sh
amethysctl games scan
amethysctl games scan --verbose
amethysctl games scan --json
amethysctl games import-all --dry-run
amethysctl games import-all --dry-run --json
amethysctl games verify
amethysctl games verify --json
```

- `scan` recherche les installations prises en charge en lecture seule ; il ne les importe pas.
- `import-all --dry-run` compare les installations détectées à la bibliothèque sans rien importer ; la variante `--json` fournit un plan versionné avec le statut de chaque jeu (`already_imported`, `duplicate_in_scan` ou `ready_to_import`), les compteurs correspondants et l'état de complétude du scan.
- `import-all` sans `--dry-run` conserve son comportement : les jeux détectés non encore enregistrés sont importés explicitement.
- `verify` vérifie les chemins enregistrés et les exécutables sans modifier les installations.
- Les rapports JSON de scan et de vérification possèdent leur propre numéro de schéma et déclarent `read_only: true`.
- Une vérification qui détecte des problèmes retourne un code de sortie non nul afin de pouvoir être utilisée dans des scripts.

## Catalogue maître

### Synchroniser et rechercher

```sh
amethysctl catalog sync
amethysctl catalog search "clair obscur"
amethysctl catalog search expedition 33
amethysctl catalog search expedition 33 --limit 100
amethysctl catalog search --json --limit 100 expedition 33
amethysctl catalog search --json expedition 33
amethysctl catalog search expedition 33 --json
amethysctl catalog search action --genre Action
amethysctl catalog search expedition 33 --genre "Action RPG" --sort name --limit 25 --json
amethysctl catalog search elden ring --sort relevance
```

La recherche accepte une limite facultative de 1 à 500 résultats (50 par défaut) via `--limit N`, un filtre de genre exact insensible à la casse via `--genre <genre>`, et un tri `--sort relevance|name` (pertinence par défaut). Les options peuvent être combinées et placées après les termes. Le Core applique le filtre de genre et le tri avant la limite visible, en parcourant au maximum 100 000 entrées candidates de l'index local ; un résultat correspondant après les 500 premiers éléments ne disparaît donc plus simplement parce que la limite d'affichage est atteinte. La recherche catalogue utilise le dernier index synchronisé et fonctionne hors ligne. Une première synchronisation nécessite une connexion HTTPS et un catalogue distant compatible. Le résultat JSON contient `schema_version`, `read_only`, `query`, `genre_filter`, `sort`, `total_results` et `games`, avec les identifiants Amethys, titres, slugs, genres et références de jaquette disponibles.

### Lire une fiche et consulter les promotions

```sh
amethysctl catalog show 12345
amethysctl catalog show 12345 --json
amethysctl catalog show --json 12345
amethysctl catalog promotions
amethysctl catalog promotions 100
amethysctl catalog promotions --json
amethysctl catalog promotions 100 --json
amethysctl catalog promotions --json 100
```

La commande `catalog show <amethys-id> --json` exporte une fiche détaillée au format JSON versionné (`schema_version: 1`, `read_only: true`, `game`). L'option `--json` peut être placée avant ou après l'identifiant. Les champs absents restent explicitement à `null` et les listes sans élément restent des tableaux vides.

La limite des promotions est comprise entre 1 et 500 (50 par défaut). Le JSON utilise `schema_version`, `read_only`, `total_games`, `total_promotions` et `games`. Chaque promotion conserve sa boutique, son identifiant externe, ses prix en unités mineures, sa devise, sa période de validité, son horodatage de vérification et son URL source officielle.

Une offre n'est affichée que si elle passe les contrôles de validité et de fraîcheur du catalogue. Le CLI ne convertit pas les devises et ne fabrique pas de prix absents.

## Contrat et sécurité

- Les schémas JSON sont versionnés ; les scripts doivent vérifier `schema_version` avant de dépendre de champs précis.
- Les rapports de liste, recherche, scan et vérification sont en lecture seule.
- Une entrée catalogue ne prouve ni achat, ni licence, ni possession, ni installation, ni autorisation de téléchargement.
- Les installations protégées, DRM, licences, authentification, anti-cheat et téléchargements restent sous la responsabilité des plateformes officielles.
- Les erreurs de commande, du Core, du réseau ou du catalogue retournent un code de sortie non nul.
- Le dossier de données peut être redirigé avec `AMETHYS_DATA_DIR`.

Voir aussi [l'intégration du catalogue maître](MASTER-CATALOG-INTEGRATION.md), [le protocole IPC](IPC.md) et la [roadmap 0.3](../releases/0.3.0-scope-archive.md).
