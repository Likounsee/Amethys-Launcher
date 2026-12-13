# Amethys Launcher ↔ serveur — audit de connexion

**État vérifié : 13 décembre 2026 — branche `main`, mise à jour après le raccordement du contrôle de disponibilité desktop.**

Ce document sépare les fonctions réellement présentes, les limites du déploiement
actuel et les travaux nécessaires pour obtenir une connexion distante utilisable.
Il ne certifie pas une exposition publique qui n'a pas été configurée ni testée.

## 1. Architecture déjà présente

- Le launcher desktop garde son Core local, son IPC versionné et sa base SQLite.
- Le client desktop `apps/desktop/src/account_client.rs` implémente les appels HTTP
  typés vers l'API de comptes et une sonde `check_connection()` qui appelle
  `/health/ready` sans envoyer de jeton, puis vérifie l'identité du service.
- Le client lit exclusivement `AMETHYS_ACCOUNT_API_URL` depuis l'environnement.
  Il n'existe pas de nom de domaine de production implicite. HTTPS est obligatoire,
  sauf pour les adresses loopback de développement.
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

- PostgreSQL et les workers de sauvegarde tournent dans Docker.
- L'API locale est publiée sur `127.0.0.1:18081` côté hôte.
- Le serveur dans son conteneur écoute sur le réseau Docker privé.
- Le port applicatif brut ne doit jamais être publié directement sur Internet.
- Caddy et Cloudflare Tunnel ne sont pas encore activés comme ingress public.
- Le domaine, les enregistrements DNS, le tunnel et le fournisseur SMTP doivent
  être configurés avant l'ouverture de l'inscription publique.
- Les contrôles SMART, la sauvegarde chiffrée, les tests de restauration et les
  timers de surveillance ont été vérifiés localement. Cela ne démontre pas une
  connectivité depuis le PC client.

Le moniteur local vérifie désormais également la readiness HTTP de l'API sur
loopback. Cette sonde ne remplace pas un test depuis le PC qui exécute le launcher.

## 3. Ce qui empêche encore la connexion distante

### A. Adresse réseau et ingress

1. Vérifier la délégation DNS de `likounsee.com` et l'accès à sa zone Cloudflare. Le hostname `amethys-launcher.likounsee.com` est réservé au site vitrine ; le hostname API reste à choisir (par exemple `api.likounsee.com`, proposition non validée).
2. Configurer DNS et Cloudflare Tunnel avec un jeton stocké uniquement dans le
   fichier de secrets du serveur.
3. Activer Caddy derrière le tunnel et vérifier le certificat TLS.
4. Garder l'API accessible uniquement depuis le réseau privé du proxy.
5. Ajouter des limites distribuées par IP et par route à l'ingress/WAF pour
   l'inscription, les vérifications, MFA, refresh et gestion des sessions.
6. Tester `/health/live`, `/health/ready` et les routes API depuis un réseau
   extérieur, sans exposer le port Docker 8081.

Le limiteur de tentatives de connexion partagé PostgreSQL est déjà suivi dans
l'issue GitHub #18 et protège la couche applicative. Il ne remplace pas un WAF
ni les règles réseau de l'ingress : ces deux couches restent à configurer et à
valider séparément.

### B. Configuration du launcher

Le client appelle `AccountClient::from_env()` pour les opérations de compte. Il ne
faut pas utiliser le domaine du site vitrine comme adresse API par défaut.
`AMETHYS_ACCOUNT_API_URL` devra pointer vers le futur hostname API HTTPS, qui reste
à choisir et à configurer après validation du DNS, du tunnel, du TLS et des routes
`/health/ready` et `/api/v1`. Le client expose désormais `check_connection()` pour
vérifier la readiness et l'identité `amethys-account-server` sans authentification.

À ce stade, le launcher ne découvre pas automatiquement l'adresse du serveur et
ne dispose pas d'un écran utilisateur pour la configurer. Une prochaine évolution
devra remplacer cette configuration manuelle par un paramètre persistant et
visible, avec validation stricte de l'URL et un test de connexion. Aucun domaine
API ne doit être inventé ou codé en dur.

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
- `AccountClient::record_game_session` et la route serveur existent, mais
  l'événement de fin de processus n'est pas encore stocké ni envoyé au compte.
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
- Steam n'est toujours pas suivi comme processus de jeu réel.

### Travail restant

1. Ajouter des tests d'intégration au lancement supervisé IPC sur Windows et
   Linux : exécutable valide, chemin hors installation, installation secondaire,
   lancement double, échec de spawn et sortie du processus.
2. Créer un événement de session idempotent avec UUID, identifiant de jeu stable,
   titre et horodatages validés côté client et serveur.
3. Ajouter des tests ciblés du backoff exponentiel et vérifier le comportement
   lors du renouvellement/expiration du jeton.
4. Ajouter des tests de récupération après crash du Core, notamment PID absent,
   PID réutilisé et processus de jeu toujours actif au redémarrage.
5. Définir une stratégie explicite pour les jeux lancés via Steam et les autres
   launchers : ne pas assimiler la fin du processus du client Steam à la fin du jeu.
6. Tester les sorties normales, crashs, lancement refusé, doublons, perte réseau,
   fermeture du launcher, arrêt/redémarrage de l'agent et les différences Windows/Linux.
7. Afficher les temps de jeu uniquement à partir des sessions effectivement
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
