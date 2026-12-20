# Amethys Launcher ↔ serveur — audit de connexion

**État vérifié : 17 décembre 2026 — intégration de l’API publique Cloudflare et configuration par défaut du client desktop.**

Ce document sépare les fonctions réellement présentes, les limites du déploiement
actuel et les travaux nécessaires pour obtenir une connexion distante utilisable.
Il ne certifie pas une exposition publique qui n'a pas été configurée ni testée.

## 1. Architecture déjà présente

- Le launcher desktop garde son Core local, son IPC versionné et sa base SQLite.
- Le client desktop `apps/desktop/src/account_client.rs` implémente les appels HTTP
  typés vers l'API de comptes et une sonde `check_connection()` qui appelle
  `/health/ready` sans envoyer de jeton, puis vérifie l'identité du service.
- Le client utilise par défaut `https://api.likounsee.com`, validé via le tunnel
  Cloudflare en production. `AMETHYS_ACCOUNT_API_URL` reste disponible comme
  surcharge pour développement et staging. HTTPS est obligatoire, sauf pour
  les adresses loopback de développement.
- Le backend Rust/Axum est dans `apps/account-server`, avec PostgreSQL,
  migrations, authentification, TOTP/MFA, récupération, passkeys WebAuthn,
  sessions, profils sociaux, relations d'amitié et sessions de jeu.
- Le service fournit `/health/live` et `/health/ready`.
- Le client desktop possède des tests HTTP de bout en bout contre le serveur,
  notamment inscription, MFA, connexion, renouvellement et déconnexion.
- L'API et le client ont déjà une opération d'enregistrement de session de jeu,
  mais son déclenchement automatique par le cycle de vie d'un processus n'est pas
  raccordé (voir section 4).

## 2. Situation opérationnelle du serveur

Sur le serveur auto-hébergé actuellement configuré :

- PostgreSQL et les workers de sauvegarde restent dans Docker et sur leurs réseaux privés.
- Le conteneur API écoute sur le réseau Docker privé `amethys_web` ; son port 8081
  n'est pas publié sur l'hôte.
- Le conteneur `cloudflared` est raccordé uniquement à `amethys_web` et au réseau
  Internet dédié `amethys_cloudflared_egress`, sans accès aux réseaux DB ou SMTP.
- Le tunnel `amethys-api-prod` publie `api.likounsee.com` vers
  `http://amethys-account-server-1:8081`.
- Les sondes vérifiées le 17 décembre 2026 retournent HTTP 200 depuis le réseau
  Docker privé et depuis `https://api.likounsee.com/health/ready`.
- Le DNS public du hostname API résout vers les adresses proxy Cloudflare.

Le tunnel et l'API sont donc joignables publiquement en HTTPS sans publier le
port applicatif, PostgreSQL ni SMTP. La readiness confirme le service et sa
connexion à PostgreSQL, mais ne remplace pas un parcours d'authentification E2E
réalisé depuis un poste extérieur.

## 3. Ce qui empêche encore la connexion distante

### A. Adresse réseau et ingress

1. DNS et zone Cloudflare : validés pour `api.likounsee.com`.
2. Tunnel `amethys-api-prod` : connecté avec quatre connexions QUIC enregistrées ;
   jeton stocké dans `/etc/amethys-cloudflared/token` avec permissions restrictives.
3. TLS public : validé par une réponse HTTPS/HTTP2 200 sur la sonde readiness.
4. API : accessible via le réseau Docker privé ; port 8081 non publié.
5. À faire : configurer et vérifier les limites distribuées par IP et par route
   dans Cloudflare WAF/rate limiting pour inscription, vérification, MFA,
   renouvellement et gestion des sessions.
6. À faire : parcours API authentifié complet depuis un autre poste/réseau.

Le limiteur de tentatives de connexion partagé PostgreSQL est déjà suivi dans
l'issue GitHub #18 et protège la couche applicative. Il ne remplace pas un WAF
ni les règles réseau de l'ingress : ces deux couches restent à configurer et à
valider séparément.

### B. Configuration du launcher

Le client appelle `AccountClient::from_env()` pour les opérations de compte. Il ne
faut pas utiliser le domaine du site vitrine comme adresse API par défaut.
`AMETHYS_ACCOUNT_API_URL` devra pointer vers `https://amethys-launcher-api.likounsee.com` après achat du domaine et configuration du DNS, du tunnel, du TLS et des routes
`/health/ready` et `/api/v1`. Le client expose désormais `check_connection()` pour
vérifier la readiness et l'identité `amethys-account-server` sans authentification.

Il reste à ajouter un paramètre persistant visible dans l'interface si des
utilisateurs doivent pouvoir choisir un serveur non standard sans variable
d'environnement. Pour la production standard, aucune configuration manuelle
n'est désormais nécessaire.

### C. Inscription et authentification

L'API est déjà implémentée, mais l'inscription et la vérification initiale
dépendent de la configuration SMTP, des trousseaux cryptographiques et des
paramètres WebAuthn cohérents avec le domaine public.

Avant d'activer les comptes réels :
- configurer SMTP avec TLS/STARTTLS ;
- choisir l'origine du parcours web de compte avant de renseigner
  `ACCOUNT_PUBLIC_BASE_URL` (liens de vérification et de récupération).
  Elle peut utiliser le site vitrine uniquement si celui-ci héberge réellement
  ces pages et routes ;
- configurer `WEBAUTHN_RP_ID` et `WEBAUTHN_RP_ORIGIN` selon l'origine réelle
  de l'interface qui effectue les cérémonies WebAuthn. Ils ne doivent pas être
  déduits du hostname API ni du site vitrine par défaut ;
- terminer la rotation contrôlée des secrets qui ont été exposés dans une
  sortie de configuration partagée précédemment, en conservant les anciennes
  versions de clés tant que des données chiffrées en dépendent ;
- exécuter un parcours synthétique de compte dans un environnement de test.

Ne jamais afficher ni transmettre les secrets dans les journaux ou les commandes
partagées.

## 4. Suivi réel des processus de jeu

Le code actuel ne ferme pas encore la boucle de temps de jeu :

- Pour les jeux non-Steam, le desktop envoie maintenant `StartGame` via IPC ;
  le Core Agent récupère le jeu depuis SQLite, vérifie que l'installation
  sélectionnée est enregistrée, canonicalise le chemin et refuse tout exécutable
  situé hors du dossier d'installation.
- Le Core Agent conserve désormais le handle `tokio::process::Child`, attend
  sa terminaison sans bloquer la boucle IPC et journalise le code de sortie.
  Un même jeu ne peut pas être lancé deux fois simultanément sous cette
  supervision.
- Si le launcher demande l'arrêt du Core alors qu'un jeu est supervisé, le Core
  diffère sa fermeture jusqu'à la fin des jeux suivis. Cela évite de perdre le
  superviseur lorsque la fenêtre se ferme.
- Steam reste un cas distinct : Amethys transmet une URI au client officiel et
  ne reçoit toujours pas le PID du processus réel du jeu.
- Les sessions terminées sont désormais écrites dans `game-sessions.sqlite`
  par un outbox SQLite en WAL avec synchronisation FULL, UUID idempotent,
  détection des collisions de payload et accusé de remise.
- Le Core expose par IPC la lecture des sessions en attente et leur accusé de
  remise. Lorsque l'utilisateur est connecté, le desktop envoie les événements
  via `AccountClient::record_game_session`, puis accuse réception dans l'outbox
  uniquement après le succès de l'API.
- La synchronisation périodique utilise un backoff exponentiel après échec :
  60 secondes au départ, puis doublement jusqu'à 15 minutes. Le délai repart à
  60 secondes après succès ou expiration du jeton (le renouvellement est prioritaire).
- Le délai de nouvelle tentative est calculé à partir de la fin de la tentative
  précédente, y compris pour la première synchronisation déclenchée au chargement
  du profil ; cela évite une boucle de requêtes immédiates après un échec.
- En cas d'indisponibilité réseau, les événements restent en attente dans SQLite
  et ne sont accusés qu'après acceptation par l'API.
- Le Core persiste désormais chaque session active (UUID, PID, heure de création
  réelle du processus, jeu et dernier heartbeat) avant de confirmer le lancement.
- Au redémarrage, il vérifie le PID et l'heure de création via l'API système
  multiplateforme `sysinfo`. Il reprend la surveillance si l'identité correspond,
  ce qui évite de s'attacher à un PID réutilisé.
- Un heartbeat SQLite est écrit toutes les 5 secondes. Si le jeu s'est terminé
  pendant l'arrêt du Core, la session est clôturée au dernier heartbeat connu :
  cela peut sous-estimer légèrement la durée, mais ne compte pas le temps pendant
  lequel le Core était indisponible comme du temps de jeu.
- Le passage d'une session active vers l'outbox terminée est transactionnel :
  l'événement et la suppression de l'état actif sont validés ensemble.
- La récupération d'un processus actif après redémarrage est implémentée ; les
  tests de lancement/crash multiplateformes et le test réel restent à exécuter.

### Travail restant

1. Ajouter des tests d'intégration au lancement supervisé IPC sur Windows et
   Linux : exécutable valide, chemin hors installation, installation secondaire,
   lancement double, échec de spawn et sortie du processus.
2. Ajouter des tests de bout en bout de l'idempotence client/serveur et des
   collisions d'UUID, y compris les reprises après perte réseau.
3. Ajouter des tests ciblés du backoff exponentiel et vérifier le comportement
   lors du renouvellement/expiration du jeton.
4. Ajouter des tests de récupération après crash du Core, notamment PID absent,
   PID réutilisé et processus de jeu toujours actif au redémarrage.
5. Ajouter un test de bout en bout PC → API → PostgreSQL lorsque l'API distante
   sera exposée derrière son propre domaine HTTPS.
6. Définir une stratégie explicite pour les jeux lancés via Steam et les autres
   launchers : ne pas assimiler la fin du processus du client Steam à la fin du jeu.
7. Tester les sorties normales, crashs, lancement refusé, doublons, perte réseau,
   fermeture du launcher, arrêt/redémarrage de l'agent et les différences Windows/Linux.
8. Afficher les temps de jeu uniquement à partir des sessions effectivement
   enregistrées côté serveur.

## 5. Ordre de réalisation

| Lot | Résultat attendu | État |
|---|---|---|
| Surveillance serveur | Docker, disques, sauvegardes, compteurs, readiness locale | En place, tests locaux réussis |
| API comptes | Contrat HTTP, authentification, PostgreSQL, migrations | Implémenté, CI validée |
| Ingress distant | Domaine, DNS, tunnel, TLS, WAF et test externe | Bloqué par configuration réelle |
| Configuration desktop | URL persistante, validation, diagnostic de connexion | À implémenter |
| Cycle de vie des jeux | Supervision Core pour exécutable direct ; tests et stratégie Steam restants | En cours |
| Outbox de sessions | SQLite durable, UUID idempotent, sync authentifiée et accusé IPC | Implémenté, tests CI à valider |
| Validation complète | Parcours PC client → HTTPS → API → PostgreSQL → retour UI | À exécuter après ingress |

## 6. Critères de connexion considérée comme fonctionnelle

La connexion ne sera déclarée terminée que lorsque :

- le launcher lancé sur un autre PC atteint l'API en HTTPS ;
- l'état de connexion est visible et les erreurs réseau sont compréhensibles ;
- un parcours d'authentification de test réussit de bout en bout ;
- les jetons persistants restent dans le coffre-fort du système d'exploitation ;
- un jeu lancé directement produit une session à sa terminaison ;
- les événements survivent à une coupure réseau et sont envoyés une seule fois
  grâce à l'idempotence ;
- les jeux lancés via Steam sont suivis sans faux temps de jeu ;
- le serveur, PostgreSQL et les sauvegardes restent surveillés.

**Important :** une API locale healthy, une compilation réussie ou des tests
d'intégration ne suffisent pas à prouver la connexion depuis un autre PC.
