# Politique de conservation et de suppression — Amethys Launcher

> **BROUILLON — durées à confronter au système réel et à valider avant publication.**

## 1. Principes

Chaque catégorie de données doit avoir une finalité, une base juridique, une durée et un mécanisme de suppression définis. La durée « tant que le compte existe » ne peut être retenue que pour les données réellement nécessaires au fonctionnement du compte.

## 2. Historique des appareils

L'historique de connexion visible dans l'espace compte est prévu pour être supprimé 7 jours après la déconnexion de l'appareil concerné.

Cette règle ne signifie pas que tous les journaux techniques ou de sécurité sont automatiquement supprimés au même moment. Ces journaux doivent avoir une durée distincte, justifiée, documentée et limitée.

## 3. Comptes inactifs

Un compte est considéré comme inactif après 24 mois sans :
- connexion effective de l'utilisateur ;
- lancement effectif d'un jeu via Amethys associé à ce compte.

Les e-mails de rappel sont prévus à 6, 12, 18 et 24 mois d'inactivité. Les e-mails, notifications automatiques, tâches en arrière-plan ou activités d'un autre compte ne remettent pas le compteur à zéro.

Après le rappel envoyé à 24 mois, le compte reste dans une période de grâce de 30 jours. Si l'utilisateur ne se reconnecte pas et ne lance pas de jeu via Amethys pendant cette période, la suppression du compte est déclenchée à son terme. Une connexion effective ou un lancement de jeu pendant ce délai annule la suppression pour inactivité et remet le compteur à zéro.

## 4. Suppression demandée par l'utilisateur

Le service doit proposer un parcours accessible de suppression de compte, avec une confirmation adaptée et une information sur les conséquences. La suppression doit déclencher une procédure couvrant :
- compte et profil ;
- sessions, jetons et passkeys ;
- appareils et historique visible ;
- statistiques de jeu et trophées associés ;
- données familiales, selon les droits des personnes concernées ;
- fichiers et médias stockés ;
- files d'e-mails et tâches en attente ;
- données présentes dans les sauvegardes.

Les éléments qu'une obligation légale impose de conserver doivent être isolés, protégés, non réutilisés pour d'autres finalités et supprimés à l'échéance légale.

## 5. Sauvegardes

Les sauvegardes sont prévues pendant la vie du compte pour permettre la restauration du service.

Après suppression du compte, les données personnelles correspondantes doivent être purgées des sauvegardes dans un délai maximal visé de 30 jours. Le système doit enregistrer un marqueur de suppression durable (tombstone ou mécanisme équivalent) afin qu'une restauration ancienne ne ressuscite pas un compte supprimé. Après restauration, les suppressions en attente doivent être rejouées avant la remise en service aux utilisateurs.

Les sauvegardes doivent être chiffrées, protégées contre les accès non autorisés et testées. La promesse de 30 jours ne doit être publiée qu'après validation technique de tous les cycles de sauvegarde, réplications, exports et restaurations.

## 6. Autres catégories

Les durées suivantes restent à définir avant lancement :
- journaux de sécurité et d'authentification ;
- données brutes de routage et résultats de localisation approximative ;
- rapports de crash facultatifs ;
- télémétrie de temps de jeu et trophées ;
- preuves de consentement et événements familiaux ;
- tickets de support et échanges e-mail ;
- données techniques nécessaires à la prévention de la fraude.

## 7. Tableau de synthèse

| Catégorie | Durée envisagée |
|---|---|
| Données de compte | Durée du compte, avec règles d'inactivité |
| Historique visible des appareils | 7 jours après déconnexion |
| Compte inactif | Rappels à 6, 12, 18 et 24 mois ; délai de grâce de 30 jours après le rappel de 24 mois, puis suppression |
| Sauvegardes après suppression | Purge visée sous 30 jours maximum |
| Journaux sécurité | À définir |
| Routage / localisation approximative | À définir |
| Rapports de crash | À définir |
| Télémétrie jeu | À définir |
| Preuves légales | Durée nécessaire à l'obligation concernée |

## 8. Contrôles techniques obligatoires

Avant mise en production, tester :
1. suppression du compte dans la base principale ;
2. révocation de toutes les sessions et passkeys ;
3. purge des fichiers et objets associés ;
4. suppression des messages en attente qui ne doivent plus être envoyés ;
5. expiration des sauvegardes dans les 30 jours ;
6. restauration d'une sauvegarde antérieure puis réapplication automatique des suppressions ;
7. absence de réapparition du compte dans les profils, recherches ou interfaces ;
8. traçabilité du résultat de purge sans conserver inutilement les données supprimées.
