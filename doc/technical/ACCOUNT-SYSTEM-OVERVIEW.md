# Amethys Account System — architecture serveur

> Statut : première fondation du backend présente dans `apps/account-server` : serveur Axum, configuration validée, pool PostgreSQL, health/readiness et migration initiale MFA. Les endpoints métier d'identité, de connexion et de MFA restent à implémenter.

## 1. Rôle

Le serveur fournit identité, authentification, sessions, appareils, récupération, politiques d'âge, famille, notifications, modération et administration. Le launcher reste client du service et conserve son Core local et sa bibliothèque SQLite.

Le service de compte ne remplace pas les systèmes de licence, DRM, anti-cheat, authentification ou remboursement des boutiques.

## 2. Architecture cible

~~~mermaid
flowchart TB
  Desktop["Desktop / GhostEngine"] --> Local["Core local + IPC"]
  Desktop -->|"HTTPS /api/v1"| Edge["TLS ingress"]
  Mobile["Future mobile"] -.-> Edge
  Admin["Console admin"] --> Edge
  Edge --> API["Account API Rust / Axum"]
  API --> Modules["Modules métier"]
  Modules --> PG[("PostgreSQL")]
  Modules --> Outbox[("Transactional outbox")]
  Worker["Worker Tokio"] --> Outbox
  Worker --> Mail["E-mail transactionnel"]
  API --> Audit[("Audit records")]
  Backup["Backup / monitoring"] --> PG
~~~

Ce diagramme décrit une cible, pas des composants déjà déployés.

## 3. Architecture logicielle

Commencer par un **monolithe modulaire** : un seul service Rust avec modules de domaine explicites. Cela réduit le coût d'exploitation, les secrets et les frontières réseau tout en gardant la possibilité d'extraire un module si une mesure réelle le justifie.

| Couche | Responsabilité |
|---|---|
| HTTP handlers | Routes, parsing, statut HTTP, DTO |
| Middleware | Authentification, request ID, limites, tracing |
| Domain services | Règles métier et autorisations |
| Repositories | Accès SQLx et transactions |
| Workers | Outbox, e-mails, nettoyage et tâches différées |
| Adapters | E-mail, KMS, stockage, fournisseurs externes |

Les handlers ne portent pas les règles métier. Les modules ne doivent pas accéder directement aux tables d'un autre domaine sans interface définie.

## 4. Stack cible

| Élément | Proposition |
|---|---|
| Langage | Rust, édition 2024 |
| Runtime | Tokio |
| HTTP | Axum |
| Sérialisation | Serde |
| Base distante | PostgreSQL managé Neon Free (région UE à confirmer) |
| DB access | SQLx + migrations |
| Mot de passe | Argon2id |
| MFA | WebAuthn/FIDO2 et TOTP via bibliothèques maintenues |
| Identifiants | UUID |
| E-mail | Fournisseur transactionnel derrière un adapter |
| Tâches différées | PostgreSQL outbox + worker Tokio |
| Observabilité | tracing, métriques, health/readiness |
| Déploiement | Render Free Web Service (Rust/Axum natif ou conteneur) |

Les crates exactes seront sélectionnées lors de l'implémentation après vérification de leur maintenance, compatibilité, advisories et licence.

## 5. Modules métier

- identity : compte, e-mail, pseudo et profil ;
- authentication : mot de passe, passkeys, TOTP et MFA ;
- sessions : émission, rotation et révocation ;
- devices : enregistrement, confiance et révocation ;
- recovery : dossiers et preuves ;
- age_policy : catégories déclarées et règles pays ;
- family : liens parent/enfant et permissions ;
- purchases : protections des paiements initiés par Amethys ;
- notifications : e-mail et événements de sécurité ;
- moderation : signalements, sanctions et appels ;
- administration : RBAC et opérations admin ;
- audit : événements sensibles.

Le module modération ne lit pas les secrets MFA. Le support ne peut pas impersonner un utilisateur. Le module achats ne prétend pas contrôler les paiements des boutiques externes.

## 6. Structure de code indicative

~~~text
apps/
  account-server/
    Cargo.toml
    src/
      main.rs
      config.rs
      http/
        routes.rs
        middleware/
        error.rs
      modules/
        identity/
        authentication/
        sessions/
        devices/
        recovery/
        age_policy/
        family/
        purchases/
        notifications/
        moderation/
        administration/
        audit/
      workers/
        outbox.rs
        cleanup.rs
      telemetry.rs
crates/
  amethys-account-contracts/   # si partage client/serveur réellement utile
  amethys-account-testkit/     # fixtures et helpers de test
~~~

Ne pas créer une crate par table ou endpoint. Commencer avec des modules privés dans le binaire et extraire uniquement des frontières utiles. Le choix de workspace Cargo devra tenir compte des workflows et du workspace desktop séparé existant.

## 7. Flux d'une requête

1. Reverse proxy termine TLS et limite taille/connexion.
2. Axum valide route, version, contenu et limites.
3. Middleware authentifie et construit le contexte minimal.
4. Le service vérifie l'autorisation côté serveur.
5. Le domaine exécute une transaction SQLx.
6. Les événements différés sont écrits dans l'outbox dans la même transaction.
7. Le worker les traite de façon idempotente.
8. La réponse ne contient que les champs autorisés.

Toutes les entrées client et réponses de fournisseurs externes sont non fiables.

## 8. Workers

Premiers travaux : vérification e-mail, récupération, alertes configurées, propagation de changements d'appareils, nettoyage de challenges/sessions, export/suppression et alertes de bots.

Chaque événement possède un identifiant idempotent, un nombre d'essais borné, un backoff et un état d'échec. Les payloads outbox ne contiennent aucun secret.

## 9. Disponibilité

PostgreSQL est requis pour les opérations de compte. Si le service est indisponible, la bibliothèque locale reste utilisable ; les fonctions distantes sont signalées indisponibles. Aucun compte local fictif ni session expirée n'est créé pour masquer la panne.

Redis, broker, moteur de recherche et microservices ne sont pas requis au départ.

## 10. État constaté

- Core local, SQLite et IPC versionné : présents dans le projet.
- Backend de comptes distant : à créer.
- PostgreSQL comptes : à créer.
- API comptes et MFA serveur : à créer.
- Gestion distante appareils/sessions : à implémenter.
- Worker/outbox : à implémenter.
- Console d'administration : à implémenter.
- Hébergement de démarrage choisi : Render Free + Neon Free ; aucun environnement n'est encore créé ni déployé. Ce palier gratuit est destiné au développement/bêta limitée et ne garantit pas la disponibilité de production.


## 11. Politique SQL anti-injection

L'accès PostgreSQL est exclusivement réalisé par repositories SQLx. Les valeurs sont toujours liées comme paramètres (`.bind`) ; aucune entrée utilisateur n'est intégrée à une chaîne SQL. Les identifiants SQL non paramétrables (tri, colonne, table) sont sélectionnés par correspondance avec une liste blanche constante.

Les macros SQLx vérifiables à la compilation sont privilégiées lorsque cela reste maintenable. Pour les requêtes dynamiques, seuls des fragments statiques contrôlés sont autorisés. Les migrations sont exécutées avec un rôle séparé ; le rôle runtime n'a que les permissions nécessaires aux opérations métier. Il n'est ni propriétaire des tables, ni superuser, ni autorisé à créer des rôles/bases ou à contourner RLS.

La CI doit utiliser PostgreSQL réel pour tester les repositories, les frontières inter-comptes, les injections SQL classiques et les tentatives de contournement des filtres. La validation métier, les requêtes paramétrées, l'autorisation par ressource et le moindre privilège se complètent : aucun de ces contrôles ne suffit seul. La politique détaillée et ses critères bloquants sont définis dans [l'architecture de sécurité des comptes](../security/ACCOUNT-SECURITY-ARCHITECTURE.md).
