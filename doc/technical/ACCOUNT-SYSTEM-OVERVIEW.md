# Amethys Account System — architecture serveur

> **État au 13 décembre 2026 :** le backend de comptes 0.4.0 est implémenté dans
> `apps/account-server`. L'API Axum, PostgreSQL, les migrations, les flux
> d'authentification/MFA, les sessions, les profils et les workers sont présents.
> Le déploiement distant et l'exploitation publique restent à valider.

## 1. Rôle

Le serveur fournit l'identité Amethys, l'authentification, les sessions,
la récupération, les profils sociaux, les relations d'amitié et les données
d'activité de jeu. Le launcher conserve son Core local, son IPC et sa bibliothèque
SQLite. Le service de compte ne remplace jamais les licences, DRM, anti-cheat,
authentification ou politiques des boutiques externes.

## 2. Architecture déployable

~~~mermaid
flowchart TB
  Desktop["Amethys Desktop / GhostEngine"] --> Core["Core local + IPC + SQLite"]
  Desktop -->|"HTTPS /api/v1"| Edge["Ingress TLS + WAF"]
  Edge --> API["Account API Rust / Axum"]
  API --> PG[("PostgreSQL")]
  API --> Assets[("Profile assets")]
  API --> Outbox[("Encrypted mail outbox")]
  Worker["Tokio workers"] --> Outbox
  Worker --> SMTP["SMTP TLS"]
  Backup["Encrypted backup worker"] --> PG
  Backup --> Assets
  Monitor["Local monitoring + restore verification"] --> Host["Docker host"]
~~~

Le schéma représente l'architecture cible. L'ingress TLS/WAF public n'est pas
considéré comme déployé tant que DNS, tunnel, TLS, limites et tests externes
n'ont pas été vérifiés.

## 3. Implémentation actuelle

| Couche | État |
|---|---|
| HTTP | Axum, routes versionnées `/api/v1`, erreurs stables, limites de corps |
| Persistance | PostgreSQL + SQLx + migrations versionnées |
| Identifiants | Argon2id, jetons opaques, rotation refresh idempotente |
| MFA | TOTP, codes de récupération et WebAuthn/passkeys |
| Sessions | Création, refresh, révocation, réauthentification MFA |
| Profils | Profil de compte, profil social, visibilité et relations d'amitié |
| Activité | Persistance des sessions de jeu et agrégats de temps joué |
| E-mail | Outbox chiffrée, leases, retries bornés, SMTP TLS/STARTTLS |
| Clés | Trousseaux versionnés, rotation en ligne, option Vault Transit |
| Sauvegardes | Archive PostgreSQL + assets chiffrée avec age |
| Surveillance | Docker, SMART, montage HDD, sauvegardes et readiness locale |

Voir `apps/account-server/README.md` et
`doc/api/account-openapi.yaml` pour le contrat et les détails opérationnels.

## 4. Frontière de sécurité

- Le rôle PostgreSQL runtime n'a pas de privilèges DDL ; les migrations utilisent
  une identité distincte.
- L'identité de compte provient uniquement d'un bearer token validé.
- Les secrets MFA, mots de passe, preuves et jetons ne sont pas journalisés.
- Les jetons refresh sont conservés côté desktop dans le coffre-fort natif du
  système d'exploitation lorsque l'utilisateur active « Rester connecté ».
- Les en-têtes de forwarding fournis par le client ne sont pas considérés comme
  fiables par le service.
- Le limiteur de connexion partagé PostgreSQL ne remplace pas les limites
  distribuées IP/route à l'ingress.
- Le port applicatif brut doit rester privé derrière l'ingress.

## 5. Déploiement actuel et limites

Le chemin de déploiement choisi est le Docker Compose auto-hébergé. PostgreSQL,
le serveur et les workers tournent sur le même hôte. Les sauvegardes restent
locales sur `/ServerData`, conformément à la décision actuelle du projet.

L'API est publiée localement sur `127.0.0.1:18081` pour les tests depuis l'hôte.
Cela ne la rend pas accessible depuis un autre ordinateur. Le nom de domaine retenu pour cette instance est
`amethys-launcher.likounsee.com` (site + API de comptes). Le domaine racine
`likounsee.com` reste séparé pour le site principal et les paiements. DNS,
Cloudflare Tunnel, Caddy public, WAF distribué et SMTP doivent encore être
configurés et testés avant l'ouverture des comptes réels.

Le statut détaillé et les critères de validation sont dans
[ l'audit de connexion desktop ↔ serveur ](AMETHYS-SERVER-CONNECTION-AUDIT.md)
et le [runbook de production](../deployment/account-server-production.md).

## 6. Disponibilité et comportement dégradé

PostgreSQL est requis pour les opérations de compte. Si le service distant est
indisponible, la bibliothèque locale doit rester utilisable et les fonctions
distantes doivent signaler explicitement l'indisponibilité. Aucun compte local
fictif ni session expirée ne doit masquer une panne.

Redis, broker et microservices ne sont pas requis à ce stade.

## 7. Périmètre non implémenté

Les fonctions suivantes ne doivent pas être présentées comme disponibles tant
qu'elles ne sont pas conçues, implémentées et testées : console d'administration,
politiques familiales complètes, modération, paiements Amethys, synchronisation
cloud de sauvegardes de jeux et intégrations partenaires officielles.

Le suivi automatique du cycle de vie des processus de jeu et la remise durable
des événements de session côté desktop restent à raccorder. L'API de persistance
de sessions existe déjà, mais le launcher ne déclenche pas encore ces événements
à la fin réelle d'une partie.

## 8. SQL et tests

Les requêtes SQL utilisent SQLx et des paramètres liés ; les identifiants
dynamiques doivent provenir de listes blanches statiques. Les migrations sont
exécutées avec le rôle migrator, distinct du rôle runtime.

La CI couvre les tests Rust, les migrations, les flux HTTP, les privilèges SQL,
les sauvegardes chiffrées et les builds conteneurs. Les tests de production
doivent encore inclure un parcours synthétique via l'ingress réel et un test
depuis le PC desktop.
