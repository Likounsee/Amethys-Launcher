# Audit des paramètres — 0.3.5

Date : 1 décembre 2026  
Source : `apps/desktop/src/pages.rs` et `apps/desktop/src/app.rs` sur `main`.

## État actuel

La page Paramètres ne présente plus que les quatre catégories qui contiennent des réglages actifs : Général, Apparence, Jeux & bibliothèque et Notifications.

Huit réglages/comportements sont actuellement présentés comme fonctionnels :

| Catégorie | Réglage | État observé |
|---|---|---|
| Général | Page au démarrage (Bibliothèque / Boutique) | Fonctionnel, persisté |
| Général | Fermer Amethys après le lancement d'un jeu | Fonctionnel, persisté |
| Apparence | Couleur d'accentuation personnalisée | Fonctionnel, persisté |
| Apparence | Palette de couleurs personnalisées (8 emplacements) | Fonctionnelle, persistée |
| Apparence | Réduction des animations | Fonctionnelle, persistée |
| Jeux & bibliothèque | Tri par défaut (nom / plateforme) | Fonctionnel, persisté dans `launcher-preferences-v1` |
| Jeux & bibliothèque | Confirmation avant retrait | Fonctionnelle, persistée |
| Notifications | Notifications non critiques du launcher | Fonctionnelles, persistées ; les erreurs restent visibles |

La palette est un sous-contrôle du sélecteur d'accentuation et ne constitue pas un réglage indépendant. Le tri de bibliothèque est stocké séparément des sept champs de `DesktopSettings`.

Les préférences desktop utilisent des fichiers dédiés (`launcher-settings-v1` et `launcher-preferences-v1`). Le format de `launcher-settings-v1` est versionné (schéma 5 au moment de l'audit), borné et écrit de façon atomique. Toute extension doit préserver les anciennes configurations.

## Catégories et contrôles retirés de l'interface

Les catégories Boutique, Comptes, Sécurité et Stockage ont été retirées de la navigation Paramètres : elles ne contenaient aucun réglage actif. Les cartes « Bientôt disponible » ont été supprimées. Les capacités ci-dessous restent des pistes futures, pas des promesses visibles dans l'application.

- Général : langue de l'interface, démarrage avec Windows, comportement à la fermeture/réduction dans la zone de notification.
- Apparence : thème clair/synchronisation système, densité, taille du texte.
- Jeux : détection automatique planifiée, gestion des dossiers de jeux, arguments/options de lancement par jeu.
- Boutique : région/pays, devise, préférences de découverte.
- Comptes : comptes connectés, connexion automatique, autorisations.
- Notifications : alertes de bibliothèque séparées, mise à jour automatique, canal stable/bêta/dev.
- Sécurité : données de diagnostic, proxy, protection des comptes/sessions.
- Stockage : emplacement des caches, gestion de l'espace, journaux et diagnostics.

## Vérifications à faire avant d'ajouter un réglage

1. Identifier son propriétaire réel (desktop, Core, système ou plateforme tierce).
2. Vérifier qu'une API et un effet réel existent sur Windows et Linux.
3. Définir valeur par défaut, validation, migration et comportement en cas de configuration corrompue.
4. Persister le choix et l'appliquer à tous les chemins concernés.
5. Ajouter des tests de chargement, sauvegarde, migration, valeurs invalides et redémarrage.
6. Si la dépendance n'existe pas, ne pas afficher le contrôle comme actif ; le reporter avec une raison explicite.

## Priorités 0.3.5

- Vérifier et rendre persistants tous les réglages actuellement exposés.
- Examiner les options immédiatement applicables sans nouveau service : mémorisation des préférences d'affichage déjà prises en charge, choix du comportement de lancement et réglages d'interface réellement supportés.
- Enrichir les réglages de bibliothèque uniquement si le filtre/tri correspondant existe déjà et si son état peut être appliqué proprement.
- Retirer les cartes « à venir » qui donnent l'impression que des réglages non disponibles sont déjà proposés.
- Garder les réglages dépendant de comptes, d'intégrations système, de services réseau ou de données commerciales pour une version ultérieure.

Aucun réglage supplémentaire n'est déclaré implémenté par cet audit. Ce document est la base de travail et doit être mis à jour avec les changements et les résultats de tests réels.

## Mise à jour après nettoyage de l'interface

- La navigation Paramètres contient désormais quatre catégories réellement actives.
- Les catégories vides et leurs cartes « Bientôt disponible » ont été supprimées de l'interface.
- Le tri de bibliothèque n'est modifié en mémoire qu'après la réussite de sa sauvegarde.
- En cas d'échec d'écriture de `launcher-settings-v1`, l'état en mémoire est restauré depuis la dernière configuration durable (ou les valeurs par défaut si aucun fichier valide n'existe).
- La validation automatisée de ces changements reste à effectuer après le commit.
