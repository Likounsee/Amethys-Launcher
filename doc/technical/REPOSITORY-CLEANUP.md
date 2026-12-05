# Audit de nettoyage du dépôt

Date : 5 décembre 2026  
Branche auditée : `main`  
Dépôt : [Likounsee/Amethys-Launcher](https://github.com/Likounsee/Amethys-Launcher)

## Structure conservée

La structure source est organisée par responsabilités :

- `.github/` : workflows, sécurité et contribution.
- `apps/` : agent, CLI et application desktop principale.
- `crates/` : bibliothèques Amethys Core.
- `amethys-boutique/` : copie de travail desktop distincte, encore concernée par des correctifs de sécurité ; ne pas supprimer ni fusionner sans vérifier son rôle.
- `vendor/ghostengine/` : snapshot source requis par le desktop.
- `scripts/` : packaging et automatisation.
- `doc/` : documentation, rapports et actifs.
- `website/` : source du site publié par GitHub Pages.

Ces dossiers ne doivent pas être déplacés uniquement pour changer leur apparence : leurs frontières sont cohérentes avec les workflows et les manifestes Cargo.

## Redondances identifiées

| Élément | Constat | Décision |
|---|---|---|
| `index.html` à la racine | Même blob Git que `website/index.html` ; le workflow Pages copie uniquement `website/.` | Supprimé sur `main` (`cc5f071`) |
| `amethys-site.zip` à la racine | Archive ajoutée manuellement, non référencée par les workflows ni par la documentation ; les sources du site sont présentes dans `website/` | Supprimée sur `main` (`cc36287`) |
| `website/index.html` | Source effectivement utilisée par `.github/workflows/deploy-pages.yml` | Conserver |
| `.nojekyll` | Le workflow Pages publie un artefact assemblé depuis `website/` et ne copie pas le fichier racine | Supprimé à la racine ; le déploiement Pages n'en dépend pas |
| Captures PNG et WebP | Les PNG sont conservés pour la documentation ; les WebP sont utilisés par le site et réduisent le poids des images | Conserver les deux formats |

## Roadmaps et documents de version

- `ROADMAP-0.2.md` : roadmap historique devenue obsolète après la release 0.2.0 ; supprimée.
- `ROADMAP-0.3.md` : roadmap terminée ; retirée de la racine et conservée sous `doc/releases/0.3.0-scope-archive.md` comme archive de périmètre.
- `doc/releases/0.3.0-pre-release-checklist.md` : checklist pré-release obsolète dont les cases restaient décochées malgré la validation finale ; supprimée. Le registre `doc/technical/0.3-RELEASE-READINESS.md` conserve les preuves réelles.
- `ROADMAP-0.3.5.md` : roadmap active pour le cycle 0.3.5.

## Fichiers à conserver

- `apps/desktop/assets/` : polices et jaquettes utilisées par l'application.
- `doc/asset/` : logos et captures utiles à la documentation et au site.
- `vendor/ghostengine/` : dépendance source locale nécessaire à la compilation desktop.
- `amethys-boutique/` : conservé à ce stade. Le rapport de sécurité du 4 décembre 2026 mentionne explicitement des correctifs appliqués dans les deux copies desktop ; les commits récents confirment que ce dossier n'est pas un simple résidu ancien.
- Notes de release, rapports de validation et documents d'architecture historiques : utiles pour comprendre les décisions et prouver les validations.

## Hygiène et documentation

- `.gitignore` couvre déjà les sorties Cargo, `dist/`, IDE, données locales, journaux et fichiers SQLite.
- Les archives de release doivent rester dans GitHub Releases et les artefacts temporaires dans GitHub Actions.
- Les versions de README et de la documentation de release doivent être synchronisées avec les tags réellement publiés.
- Les documents explicitement historiques doivent rester identifiés comme tels.
- Aucun `Cargo.lock` n'est suivi dans l'arborescence actuelle, alors que plusieurs commandes documentées utilisent `--locked`. La CI génère les lockfiles pendant ses jobs ; il faut décider explicitement si les lockfiles doivent être versionnés ou si les instructions locales doivent générer ceux-ci avant les commandes verrouillées.
- Le dossier `catalogs/` n'existe pas dans l'arborescence Git actuelle ; les fixtures actuellement suivies se trouvent sous `doc/fixtures/`.

## Nettoyage déjà appliqué

- Suppression de la copie racine `index.html`, identique à `website/index.html` et ignorée par le workflow Pages.
- Suppression de `amethys-site.zip`, archive non référencée ; le site est conservé sous forme de source dans `website/` et assemblé par GitHub Actions.
- Suppression de `.nojekyll` à la racine : le workflow Pages publie un artefact déjà assemblé et n'utilise pas le traitement Jekyll de la branche.
- Correction de la documentation des captures desktop : le chemin historique inexistant `prototypes/ghostengine-amethys-preview/` a été remplacé par les vrais emplacements `apps/desktop/` et `vendor/ghostengine/`.

## Prochaine passe recommandée

1. Déterminer le rôle exact de `amethys-boutique/` et, si elle doit rester, documenter son mode de construction et sa relation avec `apps/desktop/`.
2. Décider de la politique des lockfiles pour les deux workspaces Cargo.
3. Vérifier les références des documents historiques avant toute suppression ou archive supplémentaire.
4. Comparer les ressources et les fichiers sources similaires avant de fusionner ou supprimer des copies.

## Limites de cet audit

L'audit porte sur l'arborescence Git, les manifestes, la documentation et les workflows visibles. Il ne justifie pas la suppression de code, d'actifs, de fichiers de tests ou de données de catalogue. Aucune suppression de ces éléments n'est autorisée sans analyse de leurs références et usages.
