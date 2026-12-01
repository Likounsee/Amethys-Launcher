# Audit de nettoyage du dépôt

Date : 1 décembre 2026  
Branche auditée : `main`  
Dépôt : [Likounsee/Amethys-Launcher](https://github.com/Likounsee/Amethys-Launcher)

## Structure conservée

La structure source est déjà organisée par responsabilités :
- `.github/` : workflows, sécurité et contribution.
- `apps/` : agent, CLI et application desktop.
- `crates/` : bibliothèques Core.
- `vendor/ghostengine/` : snapshot source requis par le desktop.
- `catalogs/` : fixtures et exemples de catalogue.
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
| `.nojekyll` | Le workflow Pages publie un artefact assemblé depuis `website/` et ne copie pas le fichier racine | Vérifier si nécessaire au déploiement ; ne pas supprimer sans preuve |

## Roadmaps et documents de version

- `ROADMAP-0.2.md` : roadmap historique devenue obsolète après la release 0.2.0 ; supprimée.
- `ROADMAP-0.3.md` : roadmap terminée ; retirée de la racine et conservée sous `doc/releases/0.3.0-scope-archive.md` comme archive de périmètre.
- `doc/releases/0.3.0-pre-release-checklist.md` : checklist pré-release obsolète dont les cases restaient décochées malgré la validation finale ; supprimée. Le registre `doc/technical/0.3-RELEASE-READINESS.md` conserve les preuves réelles.
- `ROADMAP-0.3.5.md` : seule roadmap active avant la 0.4.

## Fichiers à conserver

- `apps/desktop/assets/` : polices et jaquettes utilisées par l'application.
- `doc/asset/` : logo et captures utiles à la documentation.
- `vendor/ghostengine/` : dépendance source locale nécessaire à la compilation desktop.
- Notes de release, rapports de validation et documents d'architecture historiques : utiles pour comprendre les décisions et prouver les validations.

## Hygiène et documentation

- `.gitignore` couvre déjà les sorties Cargo, `dist/`, IDE, données locales, journaux et fichiers SQLite.
- Les archives de release doivent rester dans GitHub Releases et les artefacts temporaires dans GitHub Actions.
- Les versions de README et de la documentation de release doivent être synchronisées avec les tags réellement publiés.
- Les documents explicitement historiques doivent rester identifiés comme tels.

## Nettoyage déjà appliqué

- Suppression de la copie racine `index.html`, identique à `website/index.html` et ignorée par le workflow Pages.
- Suppression de `amethys-site.zip`, archive non référencée ; le site est conservé sous forme de source dans `website/` et assemblé par GitHub Actions.
- Suppression de `.nojekyll` à la racine : le workflow Pages publie un artefact déjà assemblé et n'utilise pas le traitement Jekyll de la branche.

## Limites de cet audit

L'audit porte sur l'arborescence Git et les workflows visibles. Il ne justifie pas la suppression de code, d'actifs, de fichiers de tests ou de données de catalogue. Aucune suppression de ces éléments n'est autorisée sans analyse de leurs références et usages.
