# Amethys Launcher 0.3.5 — paramètres et assainissement du dépôt

> Version intermédiaire entre 0.3.0 et 0.4.0. Son objectif est de rendre les paramètres réellement utiles et de laisser un dépôt propre, cohérent et documenté avant le prochain cycle fonctionnel.

## Condition non négociable de sortie

La 0.3.5 n'est **pas terminée** et ne doit pas être taguée/publiée tant que les prix régionaux ne sont pas réellement synchronisés avec le Launcher.

La sortie exige simultanément :
- `price_count > 0` et `fresh_price_count > 0` dans le manifeste public ;
- `regional_prices_index.records > 0`, avec fichier versionné et empreintes compressées/décompressées vérifiées ;
- `latest_price_checked_at` et la génération du catalogue âgés de 48 heures maximum ;
- récupération du sidecar par le Core, validation des identités boutique/produit/URL, fusion dans le cache et transport IPC ;
- affichage du prix exact du pays/devise sélectionné dans la grille et les fiches du Launcher ;
- tests interactifs Windows et Linux confirmant la persistance du pays/devise et l'absence de prix inventés.

Le workflow Release bloque automatiquement toute publication si les données publiques ne satisfont pas ces conditions. Un feed vide, une observation expérimentale ou un prix périmé ne peut jamais être considéré comme une synchronisation réussie.

## 1. Objectifs

1. Compléter les paramètres qui peuvent être appliqués immédiatement par le desktop et le Core existants.
2. Persister les préférences, les valider et préserver les fichiers de configuration des versions précédentes.
3. Supprimer les éléments redondants ou générés qui n'ont pas leur place dans les sources.
4. Mettre à jour la documentation et les références de version devenues obsolètes.
5. Garder les fonctions qui nécessitent un service, un compte, une API ou un support système absent hors de cette version.

La 0.3.5 ne doit pas introduire de faux réglages : chaque contrôle visible doit modifier un comportement réel et survivre au redémarrage.

## 2. Paramètres à livrer

### Général
- Page d'ouverture : Bibliothèque ou Boutique.
- Comportement après le lancement d'un jeu : garder le launcher ouvert ou le fermer.
- Paramètres de démarrage uniquement lorsqu'un comportement est effectivement pris en charge par l'application.

### Apparence et accessibilité
- Couleur d'accentuation personnalisée.
- Palette de couleurs personnalisées persistante.
- Réduction des animations.
- Autres options visuelles uniquement si elles sont prises en charge sur toutes les tailles de fenêtre et les deux systèmes.

### Jeux et bibliothèque
- Tri par défaut de la bibliothèque.
- Confirmation avant le retrait d'un jeu.
- Préférences supplémentaires de bibliothèque uniquement si elles correspondent à des filtres, tris ou comportements déjà implémentés et testables.
- Ne jamais proposer un réglage qui déplace, modifie ou désinstalle les fichiers des launchers officiels.

### Notifications
- Activation/désactivation des notifications non critiques du launcher.
- Les erreurs et alertes nécessaires à la compréhension d'un échec restent visibles.
- Les réglages par type ne seront ajoutés que si les événements correspondants existent réellement.

### Boutique et recommandations
- N'ajouter que des préférences locales ayant un effet réel sur les résultats ou l'affichage.
- Les sélecteurs de pays et de devise sont actifs : afficher uniquement une offre vérifiée correspondant au pays/devise, sans conversion inventée. Les filtres de prix et préférences de genres restent reportés tant que leurs données et leur moteur ne sont pas prêts.
- Les recommandations restent fondées sur la bibliothèque locale ; aucune personnalisation fictive.

## 3. Catégories à laisser en attente

Ces fonctions ne sont pas promises pour 0.3.5 tant que leurs dépendances ne sont pas présentes :
- Langues multiples et traduction complète.
- Démarrage automatique avec Windows/Linux et réduction dans la zone de notification sans intégration native fiable.
- Thèmes clair/synchronisé, densité et taille du texte si les composants ne les prennent pas tous en charge.
- Gestion avancée des dossiers de détection et arguments de lancement par jeu.
- Comptes connectés, connexion automatique et autorisations de plateformes.
- Canaux de mise à jour et mises à jour automatiques.
- Télémétrie, proxy et gestion de sessions.
- Déplacement des caches, nettoyage avancé, statistiques détaillées et export de diagnostics.

Ces éléments ne doivent pas apparaître comme des contrôles actifs tant qu'ils ne fonctionnent pas. Les catégories vides doivent être masquées ou présenter une explication honnête, pas une liste de promesses.

## 4. Exigences techniques

- Garder le Core propriétaire des données persistantes et le desktop client IPC.
- Ajouter des valeurs par défaut sûres et des validations bornées.
- Faire évoluer les schémas de préférences de façon rétrocompatible ; les anciennes configurations doivent être chargées sans perte.
- Écrire les fichiers de préférences de façon atomique et conserver la récupération après corruption.
- Tester les valeurs par défaut, chargement, sauvegarde, migration, valeurs invalides et redémarrage.
- Vérifier les interactions clavier/souris et les mises en page compactes et larges.
- Aucune option ne doit être sauvegardée si son action a échoué.

## 5. Nettoyage du dépôt

- Supprimer les copies exactes non utilisées et les archives de build commitées lorsqu'une source maintenable et un pipeline reproductible existent.
- Conserver les sources du site dans `website/` ; le workflow Pages assemble le site depuis ce dossier et `doc/asset/`.
- Garder les binaires, archives de release et artefacts de CI dans GitHub Releases / Actions, pas dans les sources.
- Vérifier les références croisées avant toute suppression ou déplacement.
- Garder les actifs réellement utilisés par le launcher et les captures/documentations utiles.
- Vérifier les fichiers de build, fichiers temporaires, fichiers IDE et données locales dans `.gitignore`.
- Corriger les liens morts, versions obsolètes, descriptions contradictoires et documents historiques insuffisamment étiquetés.
- Ne pas supprimer les anciennes notes de release, les rapports de validation ou les documents historiques utiles à l'audit.

## 6. Validation et critères de sortie

- Tous les paramètres actifs ont un effet observable, sont persistants et ont des tests.
- Les préférences précédentes sont conservées lors de la migration.
- Aucun réglage inactif ou simulé n'est présenté comme disponible.
- Les parcours Paramètres sont utilisables sur Windows et Linux.
- Le dépôt ne contient plus de copies ou archives redondantes identifiées.
- Les workflows CI, desktop et Pages passent après le nettoyage.
- README, index documentaire, roadmap et notes de release décrivent la version réelle.
- Aucun changement de fonctionnalité 0.4 ne doit être glissé dans cette version.

## 7. Ordre de réalisation

| Lot | Travail | Résultat |
|---:|---|---|
| 1 | Audit des réglages et de leurs consommateurs | Réglages actifs, effets, persistance et limites documentés | **Terminé**
| 2 | Paramètres immédiatement réalisables | Contrôles existants vérifiés ; persistance et restauration après échec renforcées | **Terminé**
| 3 | Suppression des placeholders | Six catégories actives, aucune carte de réglage fictive | **Terminé**
| 4 | Nettoyage des sources | Doublons, archives inutiles et roadmaps périmées retirés ; historique utile conservé | **Terminé**
| 5 | Documentation | README, index, audit des paramètres, archive 0.3.0 et roadmap 0.3.5 synchronisés | **Terminé**
| 6 | Validation | 66 tests desktop, qualité Windows/Linux, packaging Linux, intégration desktop et Pages validés sur le commit `f1ecb50` | **CI réussie**

## 8. Règles de réalisation

- Développer directement sur `main`, sans Pull Request.
- Examiner les appels, états, stockage et tests avant chaque modification.
- Regrouper les changements cohérents, éviter les micro-commits.
- Ne jamais annoncer une validation qui n'a pas été exécutée.
- Mettre à jour cette roadmap à partir des résultats réels.


## 9. État de validation du lot settings/nettoyage (2 décembre 2026)

- Commit de code validé : `f1ecb50103a0876e91c77a321f455a2b5c10c92d`.
- CI GitHub Actions : [run 46764414512](https://github.com/Likounsee/Amethys-Launcher/actions/runs/46764414512), tous les cinq jobs terminés avec succès : tests desktop (66), intégration desktop, packaging Linux et smoke test, qualité Windows, qualité Ubuntu.
- GitHub Pages : [run 46764413357](https://github.com/Likounsee/Amethys-Launcher/actions/runs/46764413357), build et déploiement réussis.
- Les paramètres actifs sont conservés sans ajouter de contrôles redondants : le tri et le filtre de disponibilité sont déjà des préférences de bibliothèque persistées, pas des réglages globaux à dupliquer.
- Cette validation CI ne remplace pas une nouvelle vérification interactive sur machines physiques de la version 0.3.5. La release 0.3.5 n'est donc pas déclarée publiée ni prête à être taguée par cette seule validation.

## 11. Compléments fonctionnels demandés le 2 décembre 2026

Le document [0.3.5-FUNCTIONAL-FOLLOWUP.md](doc/technical/0.3.5-FUNCTIONAL-FOLLOWUP.md) suit les compléments fonctionnels : prix/promotions, synchronisation des prix régionaux, couverture du catalogue, intégrité SHA-256 et éligibilité des jeux à la Boutique. Les sélecteurs de langue, de devise et de région sont maintenant implémentés et persistés ; les prix réels restent le verrou de release.

## 10. Validation manuelle avant release

La checklist détaillée à exécuter sur Windows et Linux est disponible dans [doc/releases/0.3.5-validation-checklist.md](doc/releases/0.3.5-validation-checklist.md). Les résultats, le commit testé et les anomalies doivent y être consignés avant toute création du tag `v0.3.5`.
