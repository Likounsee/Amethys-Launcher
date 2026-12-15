# Dossier juridique Amethys Launcher

> **Statut : brouillons de travail — non validés juridiquement et non prêts à être publiés comme documents définitifs.**  
> Dernière préparation : 15 décembre 2026.

Ce dossier prépare les documents destinés au site `https://amethys-launcher.likounsee.com` et au launcher. Il décrit les choix communiqués par le porteur du projet et distingue les fonctionnalités prévues de celles qui devront être vérifiées dans la version effectivement déployée.

## Documents

- [Mentions légales](MENTIONS-LEGALES.md)
- [Conditions générales d'utilisation](CGU.md)
- [Politique de confidentialité](POLITIQUE-CONFIDENTIALITE.md)
- [Protection des mineurs et espace familial](PROTECTION-MINEURS.md)
- [Politique de conservation et suppression](CONSERVATION-DONNEES.md)
- [Politique cookies et traceurs](COOKIES.md)
- [Registre interne prévisionnel des traitements](REGISTRE-TRAITEMENTS.md)

## Informations de projet confirmées

- Service : Amethys Launcher, gratuit et ouvert au public.
- Éditeur public souhaité : « Likounsee » (pseudonyme).
- Contact : `likounsee@gmail.com`.
- Site : `https://amethys-launcher.likounsee.com`.
- Domaine parent : `likounsee.com`.
- Infrastructure envisagée : serveur personnel situé en France, raccordé à Internet par Free.
- Authentification : mots de passe hachés avec Argon2id et prise en charge prévue des passkeys.
- Compte : pseudonyme et e-mail obligatoires ; prénom et nom facultatifs.
- Âge : tranche d'âge déclarée ; association à un compte adulte pour les moins de 15 ans selon la règle de service, avec vérification de la qualité du représentant lorsque la loi l'exige.
- Appareils : historique visible par l'utilisateur et les personnes légalement autorisées, révocation des sessions et alertes de nouvelle connexion.
- Historique de connexion affiché : suppression prévue 7 jours après la déconnexion de l'appareil.
- Activité de jeu : temps de jeu et trophées, dans un esprit de statistiques de bibliothèque ; aucun enregistrement de frappe, capture d'écran, conversation ou activité privée.
- Rapports de crash : facultatifs et limités aux informations techniques utiles, sans secrets ni données privées.
- Télémétrie de jeu : activée par défaut selon le choix produit, désactivable ; sa base juridique et le parcours d'information/consentement doivent être validés avant activation publique.
- Inactivité : avertissements prévus à 6, 12, 18 et 24 mois ; après le rappel de 24 mois, délai de grâce de 30 jours puis suppression si aucune connexion effective ni lancement de jeu via Amethys.
- Sauvegardes : conservation pendant la vie du compte ; après suppression, purge des sauvegardes visée sous 30 jours au plus, y compris après restauration d'une sauvegarde.
- Jeux : Amethys est un launcher/catalogue compagnon ; les jeux et leurs contenus restent fournis par les plateformes et éditeurs tiers. Amethys ne diffuse pas les jeux.

## Points bloquants avant publication

1. **Identité légale de l'éditeur et adresse de contact légale.** « Likounsee » est un pseudonyme et l'e-mail seul ne remplace pas nécessairement les mentions obligatoires. La possibilité de ne pas publier l'adresse personnelle doit être vérifiée au regard du statut d'éditeur non professionnel et du dispositif d'hébergement réellement utilisé.
2. **Hébergeur juridique.** Free est indiqué comme fournisseur d'accès Internet, pas automatiquement comme hébergeur du site ou du serveur. Identifier l'hébergeur au sens juridique, le registrar DNS et les contrats applicables.
3. **Données réellement traitées.** Comparer chaque document aux migrations SQL, routes API, journaux, workers, télémétrie et services tiers de la version déployée.
4. **Bases légales et durées.** Finaliser la base légale de chaque traitement, les durées des journaux de sécurité, données réseau, rapports de crash et statistiques de jeu.
5. **Télémétrie activée par défaut.** Déterminer si le traitement peut reposer sur l'intérêt légitime avec opposition simple ou s'il requiert un consentement préalable. Ne pas déduire qu'un interrupteur de désactivation suffit.
6. **Mineurs et âge.** Valider le parcours de vérification du représentant légal, les rôles d'adulte référent et l'application des classifications PEGI. Une tranche déclarée n'est pas, à elle seule, une vérification d'âge.
7. **Cookies et traceurs.** Inspecter le site et le launcher en production avant de publier une politique ou une bannière.
8. **Suppression et sauvegardes.** Tester la suppression sur base active, exports, stockage objet, e-mails, journaux, sauvegardes et procédure de restauration. Une obligation légale de conservation peut justifier une exception limitée.
9. **Sécurité et sous-traitants.** Identifier les prestataires réels (e-mail, DNS, protection réseau, géolocalisation IP, stockage, observabilité) et conclure les accords nécessaires.
10. **DPO et AIPD.** Évaluer si la désignation d'un DPO ou une analyse d'impact est nécessaire selon les traitements réellement mis en œuvre.

## Règle de publication

Ne pas présenter ces brouillons comme une certification CNIL ou comme une garantie de conformité. Les pages publiques doivent être relues et complétées avant l'ouverture des inscriptions. Les éléments entre crochets sont des champs à compléter ; ne pas inventer d'identité, d'adresse ou de prestataire.
