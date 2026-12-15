# Historique de nettoyage du dépôt

> **Document historique — audit initial du 5 décembre 2026.** Les suppressions et constats ci-dessous décrivent cette passe de nettoyage, pas un inventaire exhaustif de l'état actuel. Pour le dernier état technique et les risques encore ouverts, consulter [l'audit technique du 14 décembre 2026](2026-12-14-INITIAL-AUDIT.md). Les opérations de nettoyage ultérieures sont consignées dans l'historique Git de `main`.

Date : 5 décembre 2026  
Branche auditée : `main`  
Dépôt : [Likounsee/Amethys-Launcher](https://github.com/Likounsee/Amethys-Launcher)

## État actuel du document

Ce rapport conserve les décisions de la première passe et leurs justifications. Il ne doit plus servir de checklist active ni de source unique pour savoir quels doublons restent à supprimer. La documentation actuelle est indexée dans [doc/README.md](../README.md). Les suppressions supplémentaires effectuées après cet audit comprennent notamment :

- l'ancien dossier `Amethys_Comptes_Profil/`, contenant des snapshots desktop et un patch redondant ;
- les huit PNG de prévisualisation desktop remplacés par les WebP canoniques déjà utilisés sur le site ;
- la consolidation de l'architecture sécurité des comptes dans un document d'entrée unique, avec renvois vers les documents détaillés conservés.

Les rapports de sécurité, notes de release, checklists de validation et périmètres historiques sont conservés lorsqu'ils constituent des preuves ou décrivent des décisions différentes. Une date ancienne ne suffit pas à justifier la suppression d'un document technique.

## Structure source retenue

- `.github/` : workflows, sécurité et modèles de signalement.
- `apps/` : applications exécutables (agent, CLI et desktop).
- `crates/` : bibliothèques du Core Amethys.
- `vendor/ghostengine/` : snapshot source de GhostEngine requis par le desktop.
- `scripts/` : packaging et automatisation.
- `doc/` : documentation, rapports et actifs.
- `website/` : source du site publié par GitHub Pages.

L'application desktop canonique est `apps/desktop/`. Elle possède son propre `Cargo.toml`, est référencée par les workflows de compilation et de packaging, et constitue le seul desktop construit par le dépôt.

## Nettoyage des copies et redondances

| Élément | Constat | Décision |
|---|---|---|
| `amethys-boutique/apps/desktop/src/` | Six fichiers Rust dupliquaient une partie de l'application desktop. Aucun `Cargo.toml`, aucun workflow ni script ne construisait ce dossier. | Supprimé de `main` après comparaison avec `apps/desktop/src/`. |
| Correctifs de sécurité de l'ancienne copie | Les contrôles de chemins symboliques/reparse points et le test de régression de l'écriture atomique sont présents dans `apps/desktop/src/app.rs`. | La copie parallèle n'est plus nécessaire. Le rapport de sécurité du 4 décembre reste conservé comme trace historique. |
| Correctif des chemins de polices Windows | La copie boutique avait reçu un correctif utilisant `Path::join`. La version canonique utilise désormais directement un `PathBuf` de bout en bout, ce qui évite de convertir et reparcourir un chemin Windows étendu. | La version canonique est conservée. |
| `index.html` à la racine | Même blob Git que `website/index.html` ; le workflow Pages copie uniquement `website/.` | Supprimé sur `main` (`cc5f071`). |
| `amethys-site.zip` à la racine | Archive non référencée par les workflows ; les sources sont présentes dans `website/`. | Supprimée sur `main` (`cc36287`). |
| `.nojekyll` à la racine | Le workflow Pages publie un artefact assemblé depuis `website/` et ne copie pas ce fichier racine. | Supprimé ; le déploiement n'en dépend pas. |
| Captures PNG et WebP | Les PNG servent de référence documentaire ; les WebP sont utilisés par le site. | Conserver les deux formats. |

## Roadmaps et documents de version

- `ROADMAP-0.2.md` : roadmap historique devenue obsolète après la release 0.2.0 ; supprimée.
- `ROADMAP-0.3.md` : roadmap terminée ; retirée de la racine et conservée sous `doc/releases/0.3.0-scope-archive.md` comme archive de périmètre.
- `doc/releases/0.3.0-pre-release-checklist.md` : checklist pré-release obsolète ; supprimée. Le registre `doc/technical/0.3-RELEASE-READINESS.md` conserve les preuves de validation.
- `ROADMAP-0.3.5.md` : roadmap active pour le cycle 0.3.5.

## Fichiers et ressources à conserver

- `apps/desktop/assets/` : polices et jaquettes utilisées par l'application.
- `apps/desktop/languages/` : métadonnées de locales, devises, régions tarifaires et traductions chargées par le desktop.
- `doc/asset/` : logos et captures utiles à la documentation et au site.
- `vendor/ghostengine/` : dépendance source locale nécessaire à la compilation desktop.
- Rapports de sécurité, notes de release, preuves de validation et documents d'architecture historiques : ils conservent les décisions et les résultats des audits.

## Hygiène et documentation

- `.gitignore` couvre les sorties Cargo, `dist/`, IDE, données locales, journaux et fichiers SQLite.
- Les archives de release doivent rester dans GitHub Releases et les artefacts temporaires dans GitHub Actions.
- Les versions de README et de la documentation de release doivent être synchronisées avec les tags réellement publiés.
- Les documents explicitement historiques doivent rester identifiés comme tels.
- Aucun `Cargo.lock` n'est suivi dans l'arborescence actuelle. La CI et les scripts de packaging génèrent séparément les lockfiles Core et desktop, puis les utilisent avec `--locked`. C'est la politique actuelle du dépôt, mais elle reste moins reproductible que des lockfiles versionnés.
- Les fixtures actuellement suivies se trouvent sous `doc/fixtures/` ; aucun dossier racine `catalogs/` n'est présent.

## Nettoyage appliqué

- Suppression de la copie racine `index.html`, identique à `website/index.html` et ignorée par le workflow Pages.
- Suppression de l'archive `amethys-site.zip`, non référencée.
- Suppression de `.nojekyll` à la racine.
- Correction des chemins documentaires des captures desktop.
- Suppression de `amethys-boutique/apps/desktop/src/` après vérification : ce dossier n'était pas un workspace Cargo, n'était pas compilé par la CI et ne faisait l'objet d'aucune référence d'exécution. Ses correctifs pertinents sont déjà présents dans l'application canonique `apps/desktop/`.
- Suppression de `crates/amethys-orchestration/` : aucun binaire ni crate ne dépendait de ce package, aucune référence d'exécution n'existait et il n'était mentionné que dans l'audit d'architecture historique. Ses gestionnaires génériques ne participaient donc pas au produit actuel ; ils pourront être réintroduits sous forme de composant testé lorsqu'un cas d'usage réel en dépendra.
- Suppression de la règle `.gitignore` visant l'ancien dossier `prototypes/`, désormais absent.
- Correction des deux scripts de packaging : les fichiers `LIRE-MOI.txt` générés contenaient un `\\n` littéral au lieu d'un vrai saut de ligne. Le script `apps/desktop/run.cmd` a ensuite été supprimé : il ne faisait que déléguer à `cargo run` et doublonnait les commandes documentées dans `apps/desktop/README.md`. 
- Suppression des documents et modèles de contribution/récompense ; `LICENSE` et `.github/SECURITY.md` sont conservés.

## Vérifications restantes

1. Attendre la fin de la CI et des workflows de packaging Linux/Windows déclenchés par ce nettoyage ; aucun résultat final n'est encore disponible au moment de cette révision.
2. Exécuter `cargo-machete` sur un clone local pour confirmer l'absence de dépendances directes inutilisées ; l'audit statique n'a identifié aucun autre crate manifestement orphelin.
3. Décider ultérieurement si les lockfiles générés doivent être versionnés pour renforcer la reproductibilité des builds.
4. Effectuer un nouveau scan Aikido indépendant : la validation CI ne remplace pas l'analyse de sécurité externe.

Les liens locaux manifestement obsolètes repérés pendant l'audit ont été corrigés. Les références aux anciens prototypes et crates qui subsistent dans `LOT-0-AUDIT-0.3.md` ou `ARCHITECTURE-0.3.md` sont conservées volontairement dans des documents explicitement historiques.

Les fichiers de code, tests, données et ressources ne doivent être supprimés qu'après vérification de leurs usages. Les rapports historiques de sécurité ne sont pas des composants runtime et restent conservés comme preuves d'audit.
