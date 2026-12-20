# Registre interne prévisionnel des traitements — Amethys Launcher

> Document de travail interne. À compléter avec les traitements réellement actifs, les bases juridiques retenues, les prestataires et les durées exactes. Ce registre ne remplace pas une analyse juridique.

| Traitement | Données | Finalité | Base envisagée | Durée / statut |
|---|---|---|---|---|
| Création de compte | Pseudonyme, e-mail, prénom/nom facultatifs | Ouvrir et gérer le compte | Contrat | Durée du compte |
| Authentification | Hash Argon2id, passkeys, sessions | Authentifier et protéger l'accès | Contrat / sécurité | À définir par donnée |
| Vérification e-mail | E-mail, preuve temporaire | Vérifier la maîtrise de l'adresse | Contrat | Jetons temporaires |
| Appareils | Identifiant session, type d'appareil, IP | Afficher et révoquer les sessions | Contrat / intérêt légitime à évaluer | Historique visible : 7 jours après déconnexion |
| Localisation réseau | IP et informations de routage | Estimation approximative pour l'utilisateur | Intérêt légitime à évaluer | À définir ; minimisation requise |
| Activité de jeu | Temps de jeu, trophées | Statistiques de bibliothèque | Contrat / intérêt légitime à évaluer | Durée du compte, sous réserve d'arbitrage |
| Rapports de crash | Données techniques de crash | Diagnostiquer les erreurs | Consentement ou intérêt légitime à évaluer | À définir ; envoi facultatif |
| Télémétrie de jeu | Temps de jeu, trophées | Statistiques du service | À décider avant activation | Activée par défaut envisagée, désactivable |
| Famille et mineurs | Tranche d'âge, rôles, autorisations | Contrôle familial et obligations liées aux mineurs | À déterminer selon chaque finalité | À définir |
| Modération / sécurité | Signalements, événements de sécurité | Prévenir fraude et abus | Intérêt légitime à évaluer | À définir |
| Sauvegarde | Données nécessaires du compte | Continuité et restauration | Sécurité / intérêt légitime | Vie du compte ; purge sous 30 jours après suppression visée |
| Inactivité | Dernière connexion / lancement jeu | Prévenir suppression de comptes abandonnés | Intérêt légitime à évaluer | Rappels 6, 12, 18, 24 mois ; suppression à 24 mois à préciser |

## Sous-traitants et destinataires

À compléter après inventaire de production :
- hébergeur juridique et exploitant d'infrastructure ;
- fournisseur d'e-mails transactionnels ;
- DNS / registrar ;
- protection réseau / reverse proxy / CDN ;
- fournisseur éventuel de géolocalisation IP ;
- stockage et sauvegarde ;
- observabilité et gestion des erreurs.

Free est indiqué par le porteur du projet comme fournisseur d'accès Internet. Cela ne permet pas de le qualifier automatiquement d'hébergeur du service.

## Mesures de sécurité prévues

- Argon2id pour les mots de passe ;
- passkeys/WebAuthn ;
- TLS pour les communications ;
- accès selon le moindre privilège ;
- chiffrement des sauvegardes et secrets ;
- journalisation sans secrets ni contenu privé ;
- révocation des sessions ;
- procédure de restauration et réapplication des suppressions.

## À documenter

Pour chaque traitement actif, ajouter : propriétaire, systèmes concernés, catégorie de personnes, destinataires, pays, base juridique définitive, durée précise, mécanisme d'effacement, mesures de sécurité, date de revue et preuve de validation.
