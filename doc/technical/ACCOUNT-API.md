# Amethys Account System — contrat API cible

> Routes indicatives de conception, non implémentées en HTTP. Le domaine serveur contient désormais le hachage/vérification Argon2id des mots de passe et les services de sessions opaques/rotation/révocation ; le contrat final devra être stabilisé dans OpenAPI avant intégration du client.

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
| POST | /accounts | Création en attente, rate-limited |
| POST | /accounts/email/verify | Vérification du challenge |
| POST | /accounts/email/resend | Renvoyer sans révéler l'existence |
| GET | /profiles/me | Lire le profil courant |
| PATCH | /profiles/me | Modifier champs autorisés |
| POST | /profiles/me/display-name/check | Vérifier disponibilité |
| POST | /profiles/me/display-name/change | Changer avec MFA récente et cooldown |

Aucun champ DOB n'est accepté dans la création de compte. La disponibilité finale et les filtres de pseudo sont toujours contrôlés côté serveur.

## 3. Authentification et MFA

| Méthode | Route | Fonction |
|---|---|---|
| POST | /auth/login | Mot de passe et début du challenge MFA |
| POST | /auth/mfa/totp/verify | Valider TOTP |
| POST | /auth/mfa/totp/enroll | Commencer un enrôlement TOTP authentifié |
| POST | /auth/mfa/totp/confirm | Vérifier le code d'enrôlement et activer TOTP |
| POST | /auth/mfa/webauthn/options | Créer les options d'assertion WebAuthn |
| POST | /auth/mfa/webauthn/verify | Vérifier une assertion WebAuthn |
| POST | /auth/mfa/webauthn/register/options | Créer les options d'enrôlement WebAuthn |
| POST | /auth/mfa/webauthn/register/verify | Vérifier et activer la nouvelle credential |
| GET | /auth/mfa/factors | Lister les facteurs du compte courant (métadonnées uniquement) |
| DELETE | /auth/mfa/factors/{factor_id} | Révoquer un facteur après réauthentification récente |
| POST | /auth/mfa/recovery-codes/regenerate | Régénérer les codes de secours après MFA forte |
| POST | /auth/logout | Révoquer session courante |
| POST | /auth/refresh | Rotation refresh token |
| POST | /auth/password/change | Changement avec réauthentification |
| POST | /auth/password/reset/request | Démarrer récupération |
| POST | /auth/password/reset/complete | Terminer récupération |

Un mot de passe valide ne crée pas une session pleinement authentifiée avant réussite du second facteur. Le service de vérification Argon2id existe mais ne crée jamais de session ; il est suivi par un service de challenge TOTP de pré-authentification de cinq minutes, lié à une tentative et à usage unique. Le jeton de pré-authentification n'est stocké qu'en hash ; cinq codes incorrects épuisent ce challenge. La création de session exige ensuite un état MFA fiable côté serveur et le facteur précis qui vient d'être vérifié.

Les routes d'enrôlement et de révocation exigent une session pleinement authentifiée et une réauthentification récente. L'API ne renvoie jamais de secret TOTP après l'enrôlement, de clé privée, de code de récupération déjà affiché ou de challenge réutilisable. Les opérations sensibles sont auditées.

## 4. Appareils et sessions

Les services de domaine implémentés couvrent la création de session après MFA, access token opaque de dix minutes, refresh token rotatif à usage unique, échéance absolue de trente jours, détection de rejeu avec révocation de la session, liste des sessions actives, révocation individuelle et révocation des autres sessions. Les jetons ne sont stockés qu'en hash SHA-256. Ces services ne sont pas encore reliés à des handlers HTTP.

| Méthode | Route | Fonction |
|---|---|---|
| GET | /devices | Lister appareils |
| PATCH | /devices/{id} | Renommer ou modifier confiance |
| DELETE | /devices/{id} | Révoquer appareil |
| GET | /sessions | Lister sessions |
| DELETE | /sessions/{id} | Révoquer session |
| POST | /sessions/revoke-others | Révoquer autres sessions |
| POST | /account/emergency-secure | Kill switch avec MFA récente |
| GET | /security/events | Historique paginé |

Cible de propagation des changements aux clients connectés : moins d'une minute. Le mécanisme peut être SSE/WebSocket ou polling optimisé ; le choix sera fait selon les contraintes réelles. Une connexion approuvée n'impose pas de push sur tous les appareils.

## 5. Récupération

- POST /recovery/cases : ouvrir un dossier.
- GET /recovery/cases/{id} : consulter son état.
- POST /recovery/cases/{id}/evidence : fournir une preuve autorisée.
- POST /recovery/cases/{id}/appeal : demander un réexamen si applicable.

Ne jamais exposer notes internes non communicables, secrets ou données d'un autre compte.

## 6. Famille et politique d'âge

- POST /family/invitations
- POST /family/invitations/{id}/accept
- GET /family/links
- PATCH /family/links/{id}/permissions
- DELETE /family/links/{id}
- GET /policies/age?country=XX&region=YY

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

## 10. OpenAPI

Avant l'intégration UI : produire OpenAPI versionné, schémas complets, erreurs, événements temps réel éventuels, tests contractuels et tests négatifs d'autorisation. Ce document décrit les familles de routes, pas le fichier OpenAPI final.
