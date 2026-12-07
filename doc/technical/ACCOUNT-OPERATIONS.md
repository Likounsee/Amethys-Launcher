# Amethys Account System — infrastructure et exploitation

> Décision pour démarrer à **0 € : Render Free pour l'API Rust/Axum + Neon Free pour PostgreSQL**. Scaleway n'est plus le choix de départ ; il reste une option future si Amethys a besoin de ressources et de garanties payantes. Cette architecture gratuite est réservée au développement, aux démonstrations et à une bêta limitée. Elle n'offre ni disponibilité garantie, ni sauvegardes de production complètes, ni SLA.

## 1. Objectifs et limites

- Coût d'hébergement visé : 0 €/mois tant que les quotas gratuits suffisent.
- Ne pas saisir de moyen de paiement ni activer de dépassement facturé sur les comptes gratuits.
- Mettre des alertes de quota et arrêter proprement les opérations avant toute consommation payante.
- Ne jamais confondre gratuité, disponibilité et fiabilité de production.
- Ne pas stocker de données critiques d'utilisateurs réels tant que les sauvegardes/restaurations indépendantes et la conformité ne sont pas démontrées.

Les offres gratuites peuvent changer, être suspendues, ou imposer des limites. Vérifier les conditions au moment de créer les comptes.

## 2. Hébergement gratuit retenu

### API Rust : Render Free

- Service : Render Web Service Free, région Europe/Frankfurt si disponible au moment de la création.
- Déploiement : dépôt GitHub et build natif Rust ou Dockerfile.
- Runtime : binaire Rust/Axum/Tokio ; aucun port d'administration public.
- HTTPS et certificat gérés par Render.
- Quota documenté : 750 heures d'instance gratuites par workspace et par mois, suffisant pour un service unique ; veille après 15 minutes sans trafic ; redémarrage à la requête suivante avec environ une minute de réveil.
- Ressources modestes : dimensionner l'application pour la mémoire/CPU de l'offre gratuite et tester les builds.
- Système de fichiers éphémère : aucune donnée métier, SQLite, clé ou fichier uploadé ne doit y être conservé.
- Pas de worker Render séparé, cron, disque persistant ni réseau privé sur l'offre gratuite.

Source officielle : https://render.com/docs/free et https://render.com/hosting/rust.

Conséquence : l'API peut être lente au premier appel après veille. Les clients doivent gérer timeout, retry borné et état « service en réveil ». Une disponibilité continue n'est pas promise.

### Base de données : Neon Free

- PostgreSQL managé sur l'offre Free.
- Région européenne à choisir, de préférence Frankfurt (AWS eu-central-1) si proposée lors de la création.
- Quota publié en décembre 2026 : 1 Go de stockage par projet, 100 CU-heures de calcul par mois et par projet, suspension automatique du compute lorsqu'il est inactif, fenêtre de restauration instantanée de six heures.
- Utiliser le pooler/endpoint recommandé par Neon et SQLx avec TLS obligatoire et validation du certificat.
- Utiliser une base et un projet distincts pour le développement et les tests lorsque les quotas le permettent.
- Ne pas utiliser Render Postgres Free : la documentation Render indique que ces bases expirent 30 jours après leur création et ne fournissent pas de sauvegardes.
- Neon reste un service externe : son infrastructure et ses opérateurs traitent les données selon leur contrat et leur politique. La région européenne ne signifie pas que tous les accès de support et sous-traitants sont nécessairement limités à cette région.

Sources officielles : https://neon.com/pricing et https://neon.com/blog/neon-free-plan-1-gb-per-project.

### Topologie gratuite

1. Launcher Amethys → HTTPS → API Rust/Axum sur Render.
2. API → PostgreSQL Neon via TLS strict ; aucun accès DB depuis le launcher.
3. Les migrations sont exécutées depuis un job CI contrôlé avec un rôle dédié, jamais avec le rôle runtime.
4. Le traitement outbox peut tourner comme tâche Tokio opportuniste dans le processus API, avec verrous/claims atomiques et idempotence ; il doit reprendre après redémarrage. Pas de worker indépendant sur Render Free.
5. Les e-mails restent derrière un adapter ; en local/CI utiliser un faux fournisseur. Avant une bêta, choisir un service transactionnel proposant un quota gratuit et une API HTTPS. Render Free bloque les ports SMTP sortants 25, 465 et 587 ; ne pas dépendre de SMTP direct.
6. Les sauvegardes indépendantes doivent être exportées périodiquement vers un emplacement distinct, chiffrées côté Amethys, et leur restauration testée. La fenêtre Neon de six heures n'est pas une stratégie de sauvegarde suffisante.

## 3. Sécurité même sur une offre gratuite

- PostgreSQL n'est jamais appelé directement par le client desktop/mobile.
- SQLx avec paramètres liés pour toutes les valeurs ; aucun SQL construit à partir d'entrées externes.
- TLS strict sur la connexion PostgreSQL ; secrets en variables sécurisées du fournisseur, jamais dans le dépôt.
- Rôles DB séparés : migration et runtime. Le runtime n'est ni propriétaire, ni superuser, ni créateur de rôles/bases.
- Rate limiting et contrôles d'autorisation dans l'API ; les quotas du fournisseur ne remplacent pas ces contrôles.
- Journaux sans mots de passe, tokens, codes MFA ou données personnelles inutiles.
- MFA résistante au phishing pour les consoles Render, Neon et GitHub.
- Aucun secret de production dans les workflows CI exécutés sur des contributions non fiables.
- Export de sauvegarde chiffré, accès distinct et exercice de restauration.
- Pas de données réelles sensibles en staging ; données synthétiques uniquement.

Render Free ne fournit pas de réseau privé pour le service web gratuit : la connexion DB traverse Internet et doit donc utiliser TLS avec validation stricte. Si le plan gratuit ne permet pas une restriction réseau côté DB, le risque résiduel doit être documenté ; les identifiants DB restent secrets et limités au rôle runtime.

## 4. Architecture logicielle et portabilité

- Monolithe modulaire Rust/Axum/Tokio.
- PostgreSQL standard et SQLx/migrations.
- Déploiement par conteneur OCI ou build Rust natif.
- Aucun appel métier spécifique à Render ou Neon dans les modules de domaine.
- Configuration par variables d'environnement et adapters.
- Pas de Kubernetes, Redis ou microservices.
- Outbox PostgreSQL et worker opportuniste idempotent.
- La migration vers un serveur payant doit se limiter à la configuration, aux secrets, au DNS et à la procédure de migration/restauration, sans réécriture du domaine.

## 5. Quand quitter le gratuit

Migrer vers une offre payante ou un serveur maîtrisé avant :
- ouverture publique avec comptes et données personnelles réelles à grande échelle ;
- besoin de disponibilité 24/7, sans réveil à froid ;
- dépassement régulier des quotas de calcul, stockage ou requêtes ;
- nécessité de workers/cron dédiés, réseau privé ou stockage persistant ;
- besoin de sauvegardes PITR, rétention longue, haute disponibilité et SLA ;
- incident ou risque de perte de données que l'offre gratuite ne permet pas de maîtriser.

La future cible payante sera comparée entre Scaleway Paris et d'autres fournisseurs européens. Aucun fournisseur payant n'est engagé aujourd'hui.

## 6. Environnements

- Local : PostgreSQL local en conteneur, fournisseur e-mail simulé.
- CI : PostgreSQL éphémère, tests d'intégration et données synthétiques ; aucune clé de production.
- Preview/staging : Render/Neon uniquement si les quotas le permettent ; données synthétiques et secrets séparés.
- Production : pas de production critique sur les offres gratuites. Une éventuelle bêta gratuite doit être explicitement limitée, surveillée et annoncée comme telle.

Aucun secret, compte de service ou DB n'est partagé entre environnements.

## 7. E-mails

Fournisseur transactionnel derrière un adapter :
- vérification d'adresse ;
- reset et récupération ;
- alertes de sécurité ;
- notifications familiales/modération configurées.

Configurer SPF, DKIM et DMARC ; liens courts, expirants et à usage unique ; jetons hashés ; templates localisés ; limitation d'envoi ; gestion des rebonds. Ne jamais considérer l'e-mail seul comme MFA forte.

Le fournisseur traite nécessairement l'adresse et le contenu technique du message pour le délivrer ; il doit être encadré et ne pas réutiliser ces données pour sa propre publicité. L'offre gratuite et les conditions commerciales doivent être vérifiées avant choix.

## 8. Sauvegardes et reprise

- Export PostgreSQL régulier et chiffré côté client, vers une cible distincte.
- Rétention documentée, accès distinct et protection contre suppression accidentelle.
- Test de restauration complet avant toute bêta avec comptes réels.
- Définir RPO/RTO et vérifier qu'ils sont compatibles avec les offres choisies.
- La fenêtre de restauration Neon ne remplace ni export indépendant ni test de restauration.

En cas d'incident : geler les déploiements, évaluer l'intégrité, isoler les secrets compromis, restaurer en environnement isolé, vérifier schéma/comptes/sessions, révoquer les sessions compromises, remettre en ligne progressivement et documenter.

## 9. Observabilité

Métriques : disponibilité/latence API, erreurs par route, pool DB, retards outbox, e-mails, échecs auth agrégés, réutilisation refresh, CPU/mémoire, quotas Render/Neon, âge de la dernière sauvegarde et résultat du dernier restore.

Logs structurés UTC, request ID, aucune valeur de mot de passe/token/MFA, adresse complète ou contenu privé. IP minimisée. Accès logs contrôlé et audité.

## 10. Pipeline

Format/lint/tests Rust, tests PostgreSQL, tests contrat API, scan dépendances/secrets, build artefact immuable, déploiement staging, smoke tests, validation migration, approbation manuelle avant bêta, health checks et rollback.

Migrations selon stratégie expand/contract pour permettre coexistence temporaire de versions serveur.

## 11. Mode hors ligne du launcher

Bibliothèque locale et jeux configurés restent accessibles. Le compte affiche service indisponible/session expirée. Les fonctions distantes sont désactivées. Les mutations non confirmées restent non confirmées. Retries avec backoff et idempotence.

## 12. Décisions restant ouvertes

- Région Render exacte et disponibilité de Frankfurt au moment de la création.
- Région Neon exacte et vérification contractuelle de résidence/sous-traitants.
- Domaine API et DNS (un domaine personnalisé peut coûter de l'argent ; utiliser le sous-domaine fourni au départ).
- Fournisseur e-mail HTTP et quota gratuit.
- Procédure et destination des exports chiffrés.
- RPO/RTO de bêta.
- Critères et budget de migration vers une infrastructure payante.
- Obligations légales par marché.

## 13. Runbooks

Écrire et tester : API en veille/réveil, API indisponible, DB indisponible/quota dépassé, secret divulgué/rotation, admin compromis, vol de refresh tokens, e-mail bloqué, export échoué, restauration complète, migration échouée, incident données personnelles et suspension d'intégration externe.
