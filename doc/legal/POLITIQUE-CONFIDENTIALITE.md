# Politique de confidentialité — Amethys Launcher

> **BROUILLON — inventaire prévisionnel à confronter au code et à l'infrastructure réellement déployés. Ne pas publier comme version définitive avant revue juridique.**  
> Version de travail du 15 décembre 2026.

## 1. Responsable du traitement et contact

Le projet identifie **Likounsee** comme éditeur public et responsable envisagé des traitements du service Amethys Launcher, exploité à titre personnel. Contact : [likounsee@gmail.com](mailto:likounsee@gmail.com).

L'identité juridique complète du responsable, les coordonnées réglementaires et l'hébergeur juridique doivent être complétés ou rendus accessibles selon le régime légal applicable avant l'ouverture publique.

## 2. Périmètre du service

Amethys Launcher est un launcher compagnon gratuit. Il référence et lance des jeux installés par l'utilisateur depuis des plateformes tierces. Amethys ne diffuse pas les jeux et n'héberge pas leurs contenus.

Le service de compte 0.4.0 est en cours de développement. Les traitements décrits ci-dessous sont un inventaire de conception ; ils ne doivent pas être considérés comme actifs tant qu'ils ne sont pas effectivement déployés.

## 3. Catégories de données envisagées

### Compte et identité
- pseudonyme (requis) ;
- adresse e-mail (requise et vérifiée) ;
- prénom et nom (facultatifs) ;
- mot de passe transformé en empreinte sécurisée par Argon2id, jamais conservé en clair ;
- tranche d'âge déclarée, sans date de naissance exacte si le modèle final le permet.

### Authentification et sécurité
- passkeys et informations techniques WebAuthn nécessaires ;
- identifiants de session, dates de connexion et révocation ;
- adresse IP publique observée lors des connexions ;
- informations techniques de l'appareil et du système ;
- événements de sécurité et alertes de nouvelle connexion ;
- informations réseau utilisées pour produire une localisation approximative.

Une adresse IP et des informations d'appareil peuvent constituer des données personnelles. Le chemin réseau (par exemple des informations de routage) ne fournit pas une position fiable de l'appareil : il peut être incomplet, imprécis ou correspondre à des routeurs intermédiaires. Amethys ne promet pas de géolocalisation physique exacte et ne doit pas utiliser le GPS précis dans ce but sans nécessité distincte et information adaptée.

### Activité de jeu
- temps de jeu par jeu ;
- trophées ou succès débloqués ;
- dates et sessions de jeu nécessaires au calcul des statistiques.

Cette activité est destinée à la bibliothèque et au profil de l'utilisateur, selon les paramètres choisis. Amethys ne vise pas à collecter les frappes clavier, captures d'écran, conversations, fichiers privés ou autres activités sans rapport avec ces statistiques.

### Rapports de crash et télémétrie
- rapports de crash facultatifs ;
- version du launcher, système, informations techniques et traces nécessaires au diagnostic ;
- statistiques de temps de jeu et trophées prévues par la fonction de télémétrie.

Les rapports doivent être filtrés pour exclure les mots de passe, jetons, clés, secrets et contenus privés. La télémétrie de jeu est prévue activée par défaut et désactivable ; cette configuration doit être revue au regard de la base juridique retenue. Si le consentement est requis, aucune collecte ne commence avant un accord valable.

### Famille
- association entre compte mineur et compte adulte ;
- rôle de l'adulte (représentant légal ou adulte référent) ;
- preuve et état des autorisations nécessaires ;
- réglages parentaux, restrictions et événements d'autorisation.

Les données de famille doivent être accessibles uniquement aux comptes concernés selon leurs rôles et permissions.

## 4. Finalités et bases juridiques à confirmer

| Finalité | Données principales | Base juridique envisagée — à valider |
|---|---|---|
| Création et gestion du compte | Pseudonyme, e-mail, authentification | Exécution du contrat |
| Vérification e-mail et récupération | E-mail, jetons à usage limité | Exécution du contrat et sécurité |
| Sessions et appareils | IP, session, appareil, événements | Exécution du contrat et/ou intérêt légitime de sécurité |
| Localisation approximative d'une session | IP et informations réseau | Intérêt légitime à évaluer, avec minimisation |
| Statistiques de jeu | Temps de jeu, trophées | Exécution du service ou intérêt légitime à évaluer |
| Télémétrie de jeu | Temps de jeu, trophées | Base juridique à décider avant activation |
| Rapports de crash | Données techniques de diagnostic | Consentement ou intérêt légitime à évaluer selon le contenu et le contexte |
| Protection familiale | Tranche d'âge, rôles, autorisations | Obligation légale, exécution du service et/ou consentement selon le traitement |
| Prévention de la fraude et des abus | IP, événements de sécurité | Intérêt légitime à évaluer |
| Sauvegarde et restauration | Données de compte nécessaires | Intérêt légitime et sécurité |

Cette table n'est pas une validation des bases juridiques. Chaque finalité doit être associée à une base unique et documentée avant lancement ; un consentement ne doit pas être utilisé artificiellement pour des traitements nécessaires au contrat ou à la sécurité.

## 5. Destinataires et accès

Les données sont destinées aux systèmes Amethys nécessaires au service et aux personnes autorisées à les administrer. L'accès administrateur doit être limité, journalisé et réservé aux besoins de sécurité, d'assistance ou d'exploitation.

L'utilisateur peut consulter ses appareils et historiques. Un parent ou représentant légal ne peut accéder aux données d'un compte mineur que dans le cadre des droits et autorisations valablement établis. Un adulte référent sans autorité parentale ne reçoit pas automatiquement les pouvoirs juridiques du représentant légal.

Les prestataires éventuels (e-mail, DNS, protection réseau, géolocalisation IP, sauvegarde, observabilité) devront être identifiés dans la version finale, avec leurs rôles, pays de traitement et garanties contractuelles. Aucun prestataire non confirmé n'est déclaré ici.

## 6. Transferts hors Espace économique européen

L'infrastructure principale est prévue en France. Aucun transfert hors EEE n'est annoncé par ce brouillon. Les services tiers réellement utilisés devront être audités ; si un transfert a lieu, les garanties et mécanismes applicables seront indiqués.

## 7. Durées de conservation prévues

- Données de compte : pendant la durée d'existence du compte, sous réserve des durées spécifiques et de l'inactivité.
- Historique des appareils affiché à l'utilisateur : suppression prévue 7 jours après la déconnexion de l'appareil.
- Sessions et jetons : jusqu'à expiration ou révocation, puis purge selon les besoins de sécurité.
- Comptes inactifs : avertissements prévus à 6, 12, 18 et 24 mois ; après l'avertissement de 24 mois, délai de grâce de 30 jours puis suppression si aucune connexion effective ni lancement de jeu via Amethys n'a lieu. Une activité réelle pendant le délai annule la suppression pour inactivité et remet le compteur à zéro.
- Sauvegardes : conservation pendant la vie du compte ; après suppression, purge visée sous 30 jours maximum, y compris après restauration.
- Journaux de sécurité, données réseau détaillées, rapports de crash et télémétrie : **durées à définir avant lancement**.
- Données conservées en raison d'une obligation légale ou pour la défense de droits : durée et accès limités à cette obligation.

## 8. Localisation réseau et précision

L'adresse IP et des informations de routage peuvent aider à estimer une zone géographique, mais ne permettent pas de localiser précisément un ordinateur. Les résultats peuvent désigner le point de sortie du réseau, un équipement intermédiaire ou une localisation erronée. L'interface devra afficher « localisation approximative » et ne pas présenter cette estimation comme une preuve de présence ou d'identité. Les données brutes de routage ne doivent pas être conservées plus longtemps que nécessaire.

## 9. Sécurité

Les mesures prévues comprennent :
- hachage Argon2id des mots de passe ;
- passkeys/WebAuthn lorsque disponibles ;
- chiffrement des communications ;
- contrôle d'accès par rôle et moindre privilège ;
- limitation des tentatives et détection de réutilisation des jetons ;
- chiffrement des sauvegardes et secrets ;
- journaux techniques sans secrets ni contenus privés ;
- procédure de restauration et réapplication des demandes de suppression.

Ces mesures doivent être vérifiées sur l'environnement réellement exposé à Internet ; leur présence dans la conception ne prouve pas leur déploiement.

## 10. Droits des personnes

Sous réserve des conditions et exceptions prévues par le RGPD, l'utilisateur peut demander l'accès, la rectification, l'effacement, la limitation, la portabilité et s'opposer à certains traitements. Lorsque le traitement repose sur le consentement, celui-ci peut être retiré à tout moment pour l'avenir.

Contact : [likounsee@gmail.com](mailto:likounsee@gmail.com).

La personne peut également introduire une réclamation auprès de la CNIL (www.cnil.fr). Les modalités de vérification d'identité doivent rester proportionnées à la demande.

## 11. Mineurs

Le service prévoit une association obligatoire à un compte adulte pour les utilisateurs déclarant avoir moins de 15 ans. Le représentant légal requis par la loi doit être distingué d'un simple adulte référent. Les données de mineurs doivent bénéficier de paramètres protecteurs et d'une information adaptée. Le parcours de preuve et de révocation doit être finalisé avant activation.

## 12. Modifications

La politique sera mise à jour lorsque les traitements changent. Les modifications substantielles seront signalées aux utilisateurs ; un nouveau consentement sera demandé si nécessaire.

- Version : brouillon 0.1.
- Date de dernière mise à jour : **[À COMPLÉTER À LA PUBLICATION]**.
