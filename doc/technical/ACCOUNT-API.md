# Amethys Account System — contrat API cible

> Contrat partiellement implémenté. Les routes explicitement marquées « active » sont exposées par le serveur Rust. Les autres restent des cibles de conception et ne doivent pas être appelées par le client.

## 1. Conventions

- Base : https://<service-host>/api/v1
- HTTPS obligatoire.
- JSON UTF-8, dates RFC 3339 UTC, UUID opaques.
- Pagination par curseur.
- Limites de taille et de débit par route.
- Autorisation côté serveur pour chaque ressource.
- Erreurs stables et non révélatrices.
- Identifiant de corrélation renvoyé pour le support.

Exemple d'erreur :

~~~json
{
  "error": {
    "code": "AUTH_INVALID_CREDENTIALS",
    "message_key": "auth.invalid_credentials",
    "request_id": "opaque-correlation-id"
  }
}
~~~

Ne jamais renvoyer stack trace, SQL, existence de compte ou secret.

## 2. Inscription et profil

| Méthode | Route | Fonction |
|---|---|---|
| POST | /accounts | **Active** — création pending et envoi du mail de vérification |
| POST | /accounts/email/verify | **Active** — valider le code e-mail à 6 chiffres et obtenir le jeton d’amorçage MFA |
| POST | /accounts/email/resend | Renvoyer sans révéler l'existence |
| GET | /profiles/me | Lire le profil courant |
| PATCH | /profiles/me | Modifier champs autorisés |
| POST | /profiles/me/display-name/check | Vérifier disponibilité |
| POST | /profiles/me/display-name/change | Changer avec MFA récente et cooldown |

Aucun champ DOB n'est accepté dans la création de compte. La disponibilité finale et les filtres de pseudo sont toujours contrôlés côté serveur.

## 3. Authentification et MFA

Le bootstrap initial TOTP expose également `POST /accounts/mfa/totp/bootstrap`, `POST /accounts/mfa/totp/begin` et `POST /accounts/mfa/totp/confirm` (actives). La route `bootstrap` renouvelle le jeton expiré ou perdu après vérification du mot de passe du compte pending dont l’e-mail est déjà vérifié ; les anciens jetons d’amorçage sont invalidés. Ces routes ne remplacent pas l’enrôlement MFA authentifié des comptes existants : elles exigent le jeton d’amorçage opaque, à usage unique et à durée limitée, délivré après vérification e-mail. La confirmation du premier code TOTP active atomiquement le facteur et le compte pending. Les réponses contenant le secret `otpauth://` ou le jeton d’amorçage portent `Cache-Control: no-store`.

État HTTP : **actives** : `POST /auth/login`, `POST /auth/mfa/totp/verify`, `GET /auth/mfa/factors`, `POST /auth/mfa/totp/reauthenticate`, `POST /auth/refresh`, `POST /auth/logout`. L’enrôlement TOTP authentifié des comptes déjà actifs, WebAuthn, révocation des facteurs, codes de récupération et récupération de mot de passe : **non exposés**.

| Méthode | Route | Fonction |
|---|---|---|
| POST | /auth/login | **Active** — mot de passe et début du challenge MFA |
| POST | /auth/mfa/totp/verify | **Active** — valider TOTP et créer la session |
| POST | /auth/mfa/totp/reauthenticate | **Active** — réauthentifier la session courante par TOTP |
| POST | /auth/mfa/totp/enroll | Commencer un enrôlement TOTP authentifié |
| POST | /auth/mfa/totp/confirm | Vérifier le code d'enrôlement et activer TOTP |
| POST | /auth/mfa/webauthn/options | Créer les options d'assertion WebAuthn |
| POST | /auth/mfa/webauthn/verify | Vérifier une assertion WebAuthn |
| POST | /auth/mfa/webauthn/register/options | Créer les options d'enrôlement WebAuthn |
| POST | /auth/mfa/webauthn/register/verify | Vérifier et activer la nouvelle credential |
| GET | /auth/mfa/factors | **Active** — lister les facteurs TOTP actifs du compte courant |
| DELETE | /auth/mfa/factors/{factor_id} | Révoquer un facteur après réauthentification récente |
| POST | /auth/mfa/recovery-codes/regenerate | Régénérer les codes de secours après MFA forte |
| POST | /auth/logout | **Active** — révoquer la session courante |
| POST | /auth/refresh | **Active** — rotation refresh token |
| POST | /auth/password/change | Changement avec réauthentification |
| POST | /auth/password/reset/request | Démarrer récupération |
| POST | /auth/password/reset/complete | Terminer récupération |

Un mot de passe valide ne crée pas une session pleinement authentifiée avant réussite du second facteur. Le service de vérification Argon2id existe mais ne crée jamais de session ; il est suivi par un service de challenge TOTP de pré-authentification de cinq minutes, lié à une tentative et à usage unique. Le jeton de pré-authentification n'est stocké qu'en hash ; cinq codes incorrects épuisent ce challenge. La création de session exige ensuite un état MFA fiable côté serveur et le facteur précis qui vient d'être vérifié.

Les routes d'enrôlement et de révocation exigent une session pleinement authentifiée et une réauthentification récente. L'API ne renvoie jamais de secret TOTP après l'enrôlement, de clé privée, de code de récupération déjà affiché ou de challenge réutilisable. Les opérations sensibles sont auditées.

## 4. Appareils et sessions

Les services de domaine implémentés couvrent la création de session après MFA, access token opaque de dix minutes, refresh token rotatif à usage unique, échéance absolue de trente jours, détection de rejeu avec révocation de la session, liste des sessions actives, révocation individuelle et révocation des autres sessions. Les jetons ne sont stockés qu'en hash SHA-256 côté serveur. Les routes HTTP actives sont `GET /sessions`, `DELETE /sessions/{session_id}` et `POST /sessions/revoke-others`. La révocation d'une autre session et de toutes les autres sessions exige une MFA récente ; la déconnexion de la session courante reste possible sans step-up.

Le client desktop implémente maintenant le listing et la révocation des sessions, la réauthentification TOTP préalable aux opérations sensibles et la rotation automatique des jetons avant expiration. L'option « Rester connecté » est désactivée par défaut ; si elle est activée, seul le refresh token rotatif et l'adresse e-mail sont enregistrés dans le coffre-fort natif du système. Le jeton d'accès reste en mémoire. La persistance utilise Windows Credential Manager, macOS Keychain ou Linux Secret Service. Si le coffre-fort est indisponible, la connexion non persistante reste possible.

| Méthode | Route | Fonction |
|---|---|---|
| GET | /devices | **Planned** — no separate device registry; use active sessions below |
| PATCH | /devices/{id} | **Planned** — session labels are currently set at login, not renamed |
| DELETE | /devices/{id} | **Planned** — revoke the associated session using `/sessions/{session_id}` |
| GET | /sessions | **Active** — lister sessions |
| DELETE | /sessions/{session_id} | **Active** — révoquer session avec MFA récente |
| POST | /sessions/revoke-others | **Active** — révoquer autres sessions avec MFA récente |
| GET | /security/events | **Active** — historique paginé des événements compte et sessions (limite 1–100, `before_unix` pour continuer) |
| POST | /account/emergency-secure | **Planned** — kill switch global non encore exposé par HTTP |
| GET | /security/events | Historique paginé |

Cible de propagation des changements aux clients connectés : moins d'une minute. Le mécanisme peut être SSE/WebSocket ou polling optimisé ; le choix sera fait selon les contraintes réelles. Une connexion approuvée n'impose pas de push sur tous les appareils.

## 5. Récupération

- POST /recovery/cases : ouvrir un dossier.
- GET /recovery/cases/{id} : consulter son état.
- POST /recovery/cases/{id}/evidence : fournir une preuve autorisée.
- POST /recovery/cases/{id}/appeal : demander un réexamen si applicable.

Ne jamais exposer notes internes non communicables, secrets ou données d'un autre compte.

## 5 bis. Export des données personnelles

- GET /account/export — **Active**. Exige une session authentifiée et une réauthentification MFA datant de moins de cinq minutes. La réponse JSON est marquée no-store.
- Le paquet comprend le profil du compte et le profil social, les amitiés et demandes en attente, l'activité et les sessions de jeu, les succès, les connexions de plateformes sans jetons, les liens familiaux et politiques propres au compte, les métadonnées non secrètes des facteurs MFA et sessions, les événements de sécurité et l'historique de notifications.
- Sont exclus les hashes de mots de passe et jetons, secrets TOTP, hashes de codes de récupération, matériel privé WebAuthn, jetons de fournisseur chiffrés et payloads secrets des outboxes.
- Les collections volumineuses sont bornées dans l'export ; une procédure complémentaire sera nécessaire pour les comptes dépassant ces limites.

## 6. Famille et politique d'âge

Routes familiales HTTP actives sur l'API v1 :

| Méthode | Route | État / sécurité |
|---|---|---|
| GET | /account/families | **Active** — liste les liens et politiques visibles par le compte authentifié |
| POST | /account/families | **Active** — crée une famille avec l'appelant comme guardian |
| POST | /account/families/{family_id}/children | **Active** — invitation par handle ; MFA récente exigée, réponse générique pour limiter l'énumération |
| POST | /account/families/{family_id}/accept | **Active** — seul le compte invité peut accepter |
| POST | /account/families/{family_id}/decline | **Active** — seul le compte invité peut refuser |
| PUT | /account/families/{family_id}/children/{child_account_id}/policy | **Active** — guardian actif + MFA récente ; événement d'audit |
| DELETE | /account/families/{family_id}/children/{child_account_id} | **Active** — retrait par guardian actif + MFA récente ; politique supprimée et événement d'audit |

La politique initiale est restrictive. Les restrictions allow_profile_discovery et allow_friend_requests sont appliquées côté serveur, y compris au destinataire d'une demande d'ami. Les autres champs sont stockés et modifiables, mais ne sont pas encore appliqués à des fonctions produit absentes ou non intégrées (chat, contenu mature, achats et connexions externes).

**Limite importante :** l'acceptation d'une invitation par le compte enfant n'est pas, à elle seule, une preuve vérifiable de consentement parental légal. Aucun contrôle d'âge ou processus de consentement vérifié n'est actuellement revendiqué. La revue juridique et la conception de ce mécanisme restent bloquantes avant activation publique des contrôles parentaux.

Le serveur ne reçoit pas la date saisie dans la fenêtre locale de confirmation d'une page mature. Il ne reçoit pas de DOB persistante.

## 7. Achats et boutiques externes

Les routes d'achat ne sont activées que si un checkout Amethys existe réellement. Aucun endpoint ne simule un achat externe. Les achats des boutiques externes restent sur leurs propres flux et politiques.

Toute intégration de plateforme nécessite une API/OAuth officiellement autorisée, des scopes minimaux et une révocation.

## 8. Modération et administration

Routes séparées et protégées pour signalements, dossiers, sanctions, appels, alertes de bots et audit. Chaque action admin vérifie rôle, portée, MFA récente et justification. Aucune route d'impersonation ou de lecture de secrets.

## 9. Idempotence et abus

- Clé d'idempotence pour opérations sensibles et paiements éventuels.
- Contrôle de version ou update conditionnel pour les changements concurrents.
- Challenges expirants et essais bornés.
- Quotas par compte, IP et signaux d'abus sans énumération.
- Révocation idempotente.
- Retries avec backoff ; pas de rejouement aveugle d'opérations non idempotentes.

## 10. Limites de l'implémentation HTTP actuelle

- Corps JSON limité à 16 KiB.
- Login limité en mémoire par e-mail normalisé (8 tentatives) et IP du pair TCP (60 tentatives) sur 15 minutes.
- Le limiteur est local au processus et se réinitialise au redémarrage ; une protection distribuée et une limite à l'ingress restent nécessaires avant exposition publique.
- Les en-têtes `X-Forwarded-For` et similaires ne sont pas considérés comme fiables.
- Les routes HTTP d’inscription, de renvoi et de vérification e-mail, ainsi que l’amorçage/récupération du premier facteur TOTP, sont actives. La récupération de mot de passe, le profil et la gestion HTTP des facteurs MFA des comptes déjà actifs ne sont pas encore exposés.
- L’envoi d’e-mails requiert `ACCOUNT_SMTP_HOST`, `ACCOUNT_SMTP_PORT`, `ACCOUNT_SMTP_USERNAME`, `ACCOUNT_SMTP_PASSWORD`, `ACCOUNT_SMTP_FROM` et `ACCOUNT_PUBLIC_BASE_URL`. Le transport SMTP impose TLS/STARTTLS ; l’URL publique doit être HTTPS hors localhost. L’inscription exige aussi `MFA_TOTP_KEYS` et `MFA_TOTP_ACTIVE_KEY_VERSION` ; sans trousseau TOTP, le serveur refuse de consommer un jeton de vérification. Sans SMTP ou trousseau TOTP, les routes d’inscription renvoient 503. Le port SMTP 465 utilise TLS implicite ; les autres ports configurés exigent STARTTLS.
- Les jetons e-mail et d’amorçage font 256 bits et seul leur hash SHA-256 est stocké. Le premier expire après 30 minutes, le second après 15 minutes. Le jeton e-mail est placé dans le fragment URL (`#token=`) afin de ne pas être transmis dans les requêtes HTTP ni les journaux d’accès classiques ; la page de vérification doit lire ce fragment puis le transmettre en POST.

## 11. OpenAPI

Produire OpenAPI versionné, schémas complets, erreurs, événements temps réel éventuels, tests contractuels et tests négatifs d'autorisation reste nécessaire avant de déclarer le contrat public stabilisé. L'interface desktop utilise actuellement les routes actives documentées ci-dessus ; ce document décrit les familles de routes, pas encore le fichier OpenAPI final.
