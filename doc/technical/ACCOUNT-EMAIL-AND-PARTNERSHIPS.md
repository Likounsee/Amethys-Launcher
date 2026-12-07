# Amethys 0.4.0 — e-mails transactionnels et financement de l'infrastructure

> Statut : planification. Aucun fournisseur e-mail, compte cloud, partenariat ou financement n'est actuellement activé. Les quotas et conditions commerciales doivent être revérifiés avant inscription et avant mise en production.

## 1. Objectifs

- Maintenir le coût d'exploitation à 0 € pendant le développement et la bêta privée, tant que les quotas et conditions le permettent.
- Ne pas faire dépendre l'authentification d'un seul fournisseur d'e-mail.
- Pouvoir changer de fournisseur sans modifier les modules métier du serveur.
- Réserver le quota gratuit aux messages nécessaires au fonctionnement et à la sécurité des comptes.
- Ne jamais promettre une disponibilité ou une livraison d'e-mail garantie par une offre gratuite.
- Préparer une demande de crédits cloud, de prise en charge d'hébergement ou de financement auprès de partenaires potentiels.

## 2. Fournisseur e-mail initial envisagé : Brevo Free

Brevo est le candidat initial à tester pour les e-mails transactionnels :
- offre gratuite annoncée à 300 envois par jour ;
- API REST et relais SMTP annoncés ;
- e-mails transactionnels inclus ;
- limite quotidienne réinitialisée chaque jour ;
- jusqu'à 1 000 e-mails transactionnels supplémentaires peuvent être mis en file de retry après atteinte du quota ; cela ne signifie pas qu'ils sont livrés immédiatement ;
- les messages de l'offre gratuite comportent la marque Brevo.

Sources à revérifier avant activation :
- https://help.brevo.com/hc/fr/articles/208589409-A-propos-des-offres-d-abonnement-de-Brevo
- https://help.brevo.com/hc/en-us/articles/208580669-FAQs-What-are-the-limits-of-the-Free-plan
- https://www.brevo.com/fr/products/transactional-email/

Brevo est un candidat, pas une dépendance déjà approuvée. Avant de l'utiliser avec de vrais comptes, vérifier les conditions contractuelles, le DPA, les sous-traitants, les lieux de traitement, la rétention des journaux, les mécanismes de suppression, les limites anti-abus et la conformité au RGPD. Le fournisseur reçoit nécessairement les adresses destinataires et les données de livraison du message. Les e-mails ne doivent jamais contenir de mot de passe, de secret MFA ou de jeton de session.

## 3. Architecture d'envoi indépendante du fournisseur

Créer une interface applicative dédiée, par exemple `EmailProvider`, derrière un module `notifications`. Les modules métier demandent l'envoi d'un message typé ; ils ne connaissent ni Brevo, ni Oracle, ni une API SMTP.

Responsabilités :
- `EmailProvider` : adaptateur HTTP/API du fournisseur sélectionné ;
- `EmailTemplateRenderer` : templates localisés et échappement du contenu ;
- `EmailOutbox` : stockage transactionnel des messages à envoyer ;
- `EmailDispatcher` : réservation atomique, envoi, retry borné et idempotence ;
- `EmailEvents` : traitement des événements de livraison, rebond, plainte et désinscription lorsque disponibles.

Privilégier l'API HTTPS du fournisseur plutôt que SMTP. L'offre Render Free bloque les ports SMTP sortants 25, 465 et 587 ; l'API HTTP fonctionne par HTTPS sortant. Garder un adaptateur SMTP optionnel uniquement pour les environnements qui l'autorisent.

Aucun appel réseau au fournisseur ne doit être effectué à l'intérieur d'une transaction SQL longue. Écrire d'abord l'événement dans l'outbox dans la transaction métier, puis le dispatcher l'envoie hors transaction.

Chaque message doit avoir :
- un identifiant unique/idempotency key ;
- un type de message et une langue ;
- un destinataire et un template versionné ;
- une priorité ;
- une date d'expiration ;
- un compteur d'essais et le prochain instant de retry ;
- un état explicite : queued, sending, sent, delivered si confirmé, deferred, bounced, failed ou expired.

Les logs ne doivent pas enregistrer le contenu complet ni les secrets des liens. Les liens de vérification et de récupération sont courts, expirants, à usage unique et stockés sous forme hashée côté serveur.

## 4. Priorités et gestion du quota gratuit

Ordre de priorité :
1. Récupération de compte et alertes de sécurité critiques.
2. Vérification d'adresse et opérations nécessaires à l'inscription/connexion.
3. Notifications de sécurité non urgentes.
4. Notifications familiales et modération.
5. Messages non essentiels, uniquement si un jour ils sont autorisés.

Ne pas envoyer de newsletter, publicité ou campagne marketing via le quota transactionnel du compte. Aucun message promotionnel ne doit être ajouté implicitement aux e-mails de sécurité.

Le dispatcher doit :
- connaître les quotas configurés, sans supposer que le fournisseur les communique parfaitement ;
- réserver une marge quotidienne pour les messages critiques ;
- lisser les envois et appliquer un rate limit ;
- mettre en attente les messages non critiques lorsque le quota approche ;
- éviter les retries agressifs et les doublons ;
- appliquer une expiration et une politique de purge ;
- alerter l'opérateur sur les quotas, erreurs, rebonds et plaintes ;
- ne jamais supprimer silencieusement une alerte de sécurité critique.

Si le quota est épuisé, la connexion ne doit pas être rendue incohérente : afficher un état clair, permettre de redemander un e-mail avec délai, et utiliser les autres facteurs de récupération déjà enregistrés lorsque la politique le permet. L'e-mail n'est pas le facteur MFA principal.

## 5. DNS et délivrabilité

Avant tout envoi depuis un domaine Amethys :
- vérifier la propriété du domaine ;
- publier SPF selon les instructions exactes du fournisseur ;
- activer DKIM ;
- publier une politique DMARC initialement prudente puis la renforcer après observation ;
- séparer les sous-domaines transactionnels et marketing si ce dernier usage existe un jour ;
- surveiller rebonds, plaintes et réputation ;
- ne jamais envoyer à une adresse désinscrite ou supprimée, sauf message strictement nécessaire et légalement autorisé.

Ne pas publier de valeur SPF/DKIM/DMARC fictive dans la documentation : les enregistrements exacts seront fournis par le fournisseur après configuration.

## 6. Plan d'hébergement à 0 €

La documentation d'exploitation actuelle retient Render Free pour l'API et Neon Free pour PostgreSQL comme base de travail de développement/bêta limitée. Oracle Cloud Always Free reste une alternative à évaluer, et non une infrastructure déjà créée.

Comparer les deux approches sur des preuves actuelles :
- capacité réellement disponible dans la région européenne ;
- coût durable à 0 € sans activation accidentelle d'un paiement ;
- persistance des données et limites de stockage ;
- veille, redémarrage et disponibilité ;
- sauvegardes et restauration indépendante ;
- réseau privé, TLS et filtrage DB ;
- limites de trafic et d'e-mails ;
- conditions de compte, suspension et récupération ;
- localisation des données et sous-traitants.

Ne pas considérer un quota annoncé comme une garantie de disponibilité. Ne pas héberger de comptes publics critiques sur une offre gratuite tant que sauvegardes indépendantes, restauration testée, surveillance et obligations légales ne sont pas démontrées.

## 7. Demande de soutien aux partenaires

Préparer un dossier de partenariat lorsque le backend est fonctionnel et qu'une démonstration vérifiable existe. Contacter d'abord Valve/Steam pour discuter d'une coopération technique et d'un éventuel soutien, puis les fournisseurs cloud et les autres plateformes concernées.

La demande peut proposer plusieurs formes d'aide, sans supposer qu'elles seront acceptées :
1. crédits cloud ou crédits d'infrastructure ;
2. prise en charge directe d'une partie des coûts d'hébergement, base de données, sauvegardes et réseau ;
3. contribution financière au maintien d'un service gratuit pour les joueurs ;
4. accompagnement technique, accès à des interlocuteurs et intégrations officielles.

Le dossier doit contenir :
- présentation et objectifs du launcher ;
- état réel du développement, démonstration et feuille de route ;
- nombre d'utilisateurs et hypothèses de croissance, clairement identifiés comme estimations ;
- architecture et mesures de sécurité ;
- politique de confidentialité, absence de vente des données et limites du partage avec les fournisseurs techniques ;
- budget mensuel détaillé avec devis et hypothèses ;
- montant ou volume de crédits demandé et durée ;
- utilisation prévue de l'aide et indicateurs de suivi ;
- bénéfices raisonnables pour le partenaire : intégration officielle, compatibilité, visibilité factuelle et retours techniques.

Ne jamais présenter le financement comme acquis, ni promettre une exclusivité ou un accès aux données utilisateurs. Aucun partenaire ne reçoit les données personnelles des comptes pour du ciblage publicitaire. Les intégrations Steam et autres plateformes doivent utiliser les API, autorisations et conditions officielles.

## 8. Étapes de réalisation

### Préparation
- [ ] Garder l'envoi d'e-mails derrière un contrat applicatif indépendant.
- [ ] Comparer Brevo Free avec au moins une alternative au moment de l'implémentation.
- [ ] Vérifier DPA, sous-traitants, lieux de traitement et conditions.
- [ ] Définir les types d'e-mails, priorités et quotas réservés.
- [ ] Définir les templates localisés et les textes légaux.

### Implémentation
- [ ] Implémenter l'outbox transactionnelle et les états idempotents.
- [ ] Implémenter l'adaptateur HTTP du fournisseur.
- [ ] Implémenter rate limiting, retry, expiration et suppression.
- [ ] Ajouter webhooks signés et validation des événements si disponibles.
- [ ] Ajouter SPF, DKIM et DMARC au domaine après choix du fournisseur.
- [ ] Tester quota atteint, fournisseur indisponible, rebonds, doublons et reprise après redémarrage.

### Partenariats
- [ ] Finaliser une démo réelle du backend et du système de comptes.
- [ ] Préparer le budget d'exploitation avec hypothèses mesurées.
- [ ] Rédiger une proposition spécifique à Valve/Steam.
- [ ] Préparer une demande de crédits cloud pour Oracle et d'autres fournisseurs.
- [ ] Suivre les réponses et ne compter aucune aide avant confirmation écrite.

## 9. Critères d'acceptation

- Changer de fournisseur e-mail ne nécessite aucune modification du domaine métier.
- Les messages critiques sont priorisés et idempotents.
- Le quota quotidien ne peut pas être consommé entièrement par des notifications non essentielles.
- Aucun secret d'authentification n'apparaît dans les e-mails ou journaux.
- Les rebonds/plaintes empêchent les envois futurs inappropriés.
- Les liens de vérification/récupération sont courts, à usage unique et expirants.
- La panne ou le quota épuisé ne corrompt ni les comptes ni les sessions.
- Les demandes de financement sont documentées, chiffrées et honnêtes sur l'état réel du produit.
