# Amethys MFA — architecture indépendante des fournisseurs

> État au 8 décembre 2026. Le serveur Axum, le stockage PostgreSQL, le MFA TOTP, les codes de récupération, les sessions opaques et la rotation des refresh tokens sont implémentés. Les endpoints HTTP TOTP, la réauthentification récente, la révocation protégée, les preuves e-mail durables et les fonctions de compte sont en place. WebAuthn/passkeys utilisent désormais `webauthn-rs 0.5.5` pour l'enrôlement, la vérification d'assertion et la gestion des facteurs ; le parcours passkey est un second facteur après mot de passe, avec TOTP conservé comme secours. Le serveur persiste l'état de cérémonie dans PostgreSQL pour cinq minutes, à usage unique. Le key ring versionné prend en charge les clés hexadécimales d'environnement ou le déchiffrement de DEK par Vault Transit. La rotation applicative des secrets TOTP et des preuves e-mail est automatisée par lots. Les validations de navigateur/authentificateur, le KMS AWS/Azure et la politique de suppression de compte restent à terminer.

## 1. Décision fondamentale

Amethys possède et contrôle son moteur MFA. Il ne délègue pas la vérification des facteurs à un fournisseur SaaS.

Les facteurs cryptographiques natifs sont vérifiés par le serveur Amethys :
- TOTP : secret détenu par Amethys et vérification locale côté serveur ;
- WebAuthn / passkeys / clés FIDO2 : challenge généré par Amethys et assertion vérifiée par le serveur ;
- codes de récupération : générés, hachés et consommés par Amethys.

Les prestataires externes ne sont nécessaires que pour des fonctions de transport facultatives (par exemple livrer un e-mail d'alerte ou de récupération). Ils sont placés derrière des adaptateurs interchangeables. Remplacer un prestataire de livraison ne doit modifier ni les facteurs enregistrés, ni les secrets, ni les règles de vérification MFA.

Ne pas créer une abstraction artificielle qui ferait dépendre TOTP ou WebAuthn d'un fournisseur distant : ce sont des protocoles implémentés par Amethys avec des bibliothèques cryptographiques maintenues.

## 2. Aucune limite produit sur les facteurs

Amethys ne fixe pas de nombre maximal arbitraire :
- de connexions MFA ;
- d'utilisations TOTP ou WebAuthn ;
- de facteurs enregistrés par compte ;
- de clés de sécurité ou de passkeys enregistrées ;
- d'appareils utilisant le compte.

L'utilisateur peut ajouter plusieurs facteurs et en révoquer un sans devoir remplacer tous les autres. Une opération sensible (ajout, suppression, remplacement ou régénération) exige une authentification récente par un facteur déjà valide, puis produit un événement de sécurité.

Cette absence de plafond produit ne supprime pas les limites techniques nécessaires contre le déni de service : taille maximale des requêtes, débit d'inscription de facteurs, concurrence bornée et quotas de stockage raisonnables par compte/IP peuvent protéger l'infrastructure. Ils doivent être transparents, proportionnés, configurables et ne jamais empêcher l'usage normal d'un facteur déjà enregistré.

## 3. Facteurs et données persistées

### TOTP

- Génération d'un secret cryptographiquement aléatoire côté serveur.
- Secret chiffré au repos par chiffrement authentifié XChaCha20-Poly1305, lié à l'identifiant du facteur ; un key ring en mémoire sélectionne la version active pour les nouvelles écritures et conserve les anciennes versions pour déchiffrer les facteurs existants. Les clés doivent provenir d'un gestionnaire de secrets ou d'une injection sécurisée, jamais de PostgreSQL.
- Génération de l'URI standard `otpauth://` avec encodage sûr du label ; le secret Base32 temporaire est effacé après construction de l'URI. Le service de domaine crée le facteur en attente, conserve uniquement le secret chiffré, impose une expiration de cinq minutes et active le facteur après confirmation d'un premier code valide. Le rendu QR et le transport HTTP restent à intégrer.
- Stocker l'algorithme, le nombre de chiffres et la période selon un profil compatible documenté ; ne pas accepter de paramètres arbitraires du client.
- Fenêtre temporelle de tolérance minimale et configurable.
- Enregistrer atomiquement le dernier pas de temps accepté afin de refuser le rejeu d'un même code, y compris en cas de requêtes concurrentes. Les opérations de facteur verrouillent d'abord le compte, puis les lignes de facteurs dans un ordre stable, afin de sérialiser vérification, activation et révocation sans course de dernier facteur.
- Ne jamais écrire secret, URI otpauth ou code soumis dans les logs, traces, analytics ou événements d'audit.

### WebAuthn, passkeys et clés FIDO2

- Le serveur utilise `webauthn-rs 0.5.5` pour CBOR, COSE, validation d'origine/RP ID, signatures et données d'authentificateur ; aucune cryptographie WebAuthn n'est réimplémentée.
- `WEBAUTHN_RP_ID`, `WEBAUTHN_RP_ORIGIN` et `WEBAUTHN_RP_NAME` doivent être configurés ensemble. L'origine de production doit être HTTPS ; HTTP est permis uniquement sur localhost. Le RP ID est un identifiant durable qui doit être choisi avant le premier enrôlement.
- Enrôlement : session authentifiée avec MFA récent, challenge à usage unique de cinq minutes, exclusions des credentials déjà enregistrés, validation serveur complète et stockage du credential ID/public key uniquement. Le nom de facteur est lié au challenge côté serveur.
- Connexion : le passkey est proposé comme second facteur après le mot de passe. L'assertion est liée au challenge TOTP de pré-authentification et au jeton opaque. Le serveur exige la vérification utilisateur, met à jour le compteur/backup state et consomme le challenge ainsi que les challenges frères dans la transaction de création de session.
- L'état de cérémonie sérialisé est stocké uniquement dans `mfa_challenges.challenge_state` (migration 0015), jamais envoyé au client. Les états expirés/consommés sont effacés par lots bornés.
- Les facteurs peuvent être listés et révoqués. La dernière credential TOTP reste obligatoire comme solution de secours pour le parcours de connexion actuel ; le passkey ne la remplace pas encore.
- Les tests de compatibilité Windows Hello, clés de sécurité itinérantes et passkeys synchronisées restent requis en staging avant de promettre une compatibilité universelle.

### Codes de récupération

- Générer un ensemble de dix codes aléatoires de 128 bits côté serveur (implémenté).
- Afficher les codes une seule fois ; ne jamais permettre de les relire (implémenté par le service de domaine).
- Stocker uniquement un format versionné sel + hash Argon2id et l'état de consommation (implémenté).
- Consommer un code une seule fois avec comparaison en temps constant et mise à jour atomique, y compris sous concurrence (implémenté et testé).
- Régénérer l'ensemble uniquement après authentification MFA récente ; invalider les anciens codes dans la même transaction (implémenté et testé).
- Les codes sont un mécanisme de secours, pas une méthode d'authentification permanente à privilégier.

### E-mail et SMS

- Un code envoyé par e-mail ou SMS n'est pas considéré comme un facteur fort autonome pour satisfaire l'exigence MFA du compte.
- L'e-mail peut transporter une alerte, un lien de récupération ou une confirmation de sécurité selon le flux.
- Le SMS n'est pas requis pour 0.4.0.
- Tout service de livraison est derrière un adaptateur indépendant du domaine et peut être remplacé sans migration des facteurs cryptographiques.

## 4. Sessions et jetons

La couche de domaine de sessions utilise des jetons opaques aléatoires de 256 bits :
- access token valable dix minutes ;
- refresh token à usage unique, renouvelé à chaque rotation ;
- durée absolue de session de trente jours : la rotation ne prolonge pas cette échéance ;
- seuls les condensats SHA-256 des jetons sont stockés en base ;
- une rotation invalide immédiatement l'ancien access token ;
- la réutilisation d'un refresh token déjà consommé révoque toute la session, y compris les jetons nouvellement émis ;
- liste des sessions actives avec nom d'appareil et marqueur de session courante ;
- révocation d'une session ou de toutes les autres sessions, avec réauthentification MFA récente ;
- événements d'audit séparés pour création, rotation, révocation et détection de rejeu.

La création d'une session pleinement authentifiée exige une preuve MFA récente issue d'un état serveur fiable et au moins un facteur actif. Elle ne doit jamais être appelée directement à partir d'un account_id ou d'un timestamp reçu du client. L'amorçage de la première session limitée à l'enrôlement MFA devra être un flux de pré-authentification distinct.

Les fonctions de session sont actuellement des services de domaine et ne sont pas exposées par Axum. Les routes devront extraire l'identité exclusivement depuis l'access token validé, et jamais depuis un identifiant de compte fourni dans le corps ou les paramètres HTTP.

## 5. Défis et tentatives

Le challenge de pré-authentification TOTP est implémenté dans le domaine : génération d'un jeton aléatoire de 256 bits, stockage SHA-256, expiration à cinq minutes, consommation unique, compteur de cinq échecs et création de session dans la même transaction que la consommation. Les challenges WebAuthn, recovery et les routes HTTP restent à intégrer.

Chaque challenge est :
- aléatoire et imprévisible ;
- associé à un compte, une session de pré-authentification, une méthode et une opération précise ;
- expirant rapidement ;
- à usage unique ;
- consommé atomiquement avant de délivrer une session pleinement authentifiée ;
- invalidé après succès, expiration, révocation ou changement de contexte.

Un challenge WebAuthn ne peut pas être réutilisé pour une autre origine, un autre compte, un autre facteur ou une autre opération. Les challenges de liaison d'appareil par QR (futur mobile) restent un flux distinct, avec leurs propres règles et une expiration maximale de cinq minutes.

Les protections anti-abus portent sur les échecs et la génération de défis, pas sur l'utilisation normale d'un facteur :
- rate limiting progressif par compte, IP et contexte de risque ;
- délai croissant après erreurs répétées, sans verrouillage permanent exploitable pour bloquer le propriétaire ;
- quotas séparés pour l'envoi d'e-mails/SMS et la création de challenges ;
- réponses qui ne révèlent pas l'existence d'un compte ou d'un facteur ;
- alertes agrégées pour éviter le spam ;
- journalisation des métadonnées utiles sans enregistrer les secrets ou les valeurs de codes.

Les seuils définitifs sont configurables et doivent être calibrés par tests de charge et d'abus avant ouverture publique. Ne pas coder des plafonds arbitraires permanents dans les handlers.

## 6. Cycle de vie des facteurs

### Ajouter

1. Exiger une session pleinement authentifiée et une réauthentification MFA récente (le service actuel rejette une preuve temporelle de plus de cinq minutes ; le handler devra la dériver du contexte de session validé, jamais d'un champ libre fourni par le client).
2. Créer une enrôlement temporaire lié au compte et à la méthode.
3. Vérifier la preuve de possession (code TOTP ou cérémonie WebAuthn).
4. Activer le facteur et enregistrer l'événement d'audit dans une transaction cohérente.
5. Informer l'utilisateur par un canal de notification configuré.

### Supprimer ou remplacer

- Exiger une authentification récente avec un facteur existant.
- Empêcher la suppression du dernier moyen de satisfaire MFA tant qu'un remplacement valide ou une procédure de récupération approuvée n'est pas en place. Le service TOTP actuel refuse la révocation du dernier facteur actif et audite chaque révocation réussie.
- Révoquer les challenges associés au facteur supprimé.
- Émettre une alerte et un événement d'audit.
- Ne jamais permettre au support de lire ou d'exporter un secret TOTP ou une clé privée.

### Perte de tous les facteurs

Passer par le processus de récupération de compte défini séparément : preuves graduées, contrôles anti-fraude, revue humaine pour les cas ambigus, délais de sécurité éventuels, audit et notification. Le support ne peut pas contourner directement la MFA ni ajouter un facteur à la place de l'utilisateur.

## 7. Modèle de données logique

Le modèle `mfa_credentials` existant reste l'entité de rattachement, mais l'implémentation SQL doit séparer les données propres à chaque protocole afin d'éviter une table polymorphe remplie de colonnes nulles :

- `mfa_credentials` : id, account_id, kind, display_name, status, created_at, verified_at, last_used_at, revoked_at, enrollment_expires_at (uniquement pendant un enrôlement temporaire) ;
- `totp_credentials` : mfa_credential_id, encrypted_secret, encryption_key_version, algorithm, digits, period, last_accepted_step ;
- `webauthn_credentials` : mfa_credential_id, credential_id, public_key, sign_count, transports, backup_eligible, backup_state, aaguid si nécessaire ;
- `mfa_recovery_codes` : id, account_id, code_hash, created_at, consumed_at ;
- `mfa_challenges` : id, account_id, pre_auth_session_id, purpose, method, challenge_hash, `challenge_state` JSONB privé (WebAuthn uniquement), expires_at, consumed_at, attempts ;
- `security_events` : événements minimisés d'enrôlement, révocation, échec agrégé et récupération.

Les contraintes d'unicité doivent empêcher l'enregistrement deux fois du même credential WebAuthn. Les clés étrangères et transactions doivent empêcher toute lecture ou modification inter-comptes. Les secrets TOTP sont chiffrés avant persistance ; les codes de récupération et challenges sont stockés sous forme non réutilisable (hash ou représentation dérivée adaptée).

## 8. Interfaces internes et indépendance

Le domaine expose des opérations métier stables, par exemple :
- `begin_totp_enrollment` / `confirm_totp_enrollment` ;
- `generate_recovery_codes` / `consume_recovery_code` ;
- `create_authenticated_session` / `authenticate_access_token` / `rotate_refresh_token` ;
- `reauthenticate_session_with_totp` met à jour l'horodatage MFA de la session après vérification d'un nouveau code TOTP ;
- `list_active_sessions` / `revoke_session` / `revoke_other_sessions` ;
- `begin_webauthn_registration` / `finish_webauthn_registration` ;
- `begin_webauthn_assertion` / `finish_webauthn_assertion` ;
- `verify_totp` ;
- `consume_recovery_code` ;
- `list_authenticators` / `revoke_authenticator`.

Les handlers Axum traduisent HTTP vers ces opérations ; ils ne contiennent ni logique cryptographique ni règles métier.

Le key ring accepte plusieurs versions : la version active chiffre les nouveaux secrets et les anciennes versions restent disponibles pour déchiffrer les facteurs existants. Au démarrage, `MFA_TOTP_KEYS` et `ACCOUNT_MAIL_ENCRYPTION_KEYS` acceptent des entrées `version=hex` ou `version=vault:vN:...`. Le fournisseur `ACCOUNT_KEY_PROVIDER=vault-transit` utilise `VAULT_ADDR`, `VAULT_TOKEN`, `VAULT_TRANSIT_KEY` et, facultativement, `VAULT_NAMESPACE` pour déballer les DEK depuis Vault Transit ; le service n'a besoin que du droit `transit/decrypt`. Le provider environnement hexadécimal reste disponible. La rotation applicative ré-encrypte les secrets TOTP et les preuves e-mail par lots de 100. AWS KMS/Azure Key Vault, la création automatisée de DEK et la publication des valeurs enveloppées dans le gestionnaire de secrets restent à développer. Une interface de notification permet de changer Brevo ou un autre fournisseur. Ces interfaces ne doivent pas masquer les différences de sécurité entre TOTP et WebAuthn, ni transformer un échec fournisseur en validation MFA.

## 9. API cible

Les routes implémentées comprennent :
- `GET /api/v1/auth/mfa/factors` : facteurs TOTP (métadonnées uniquement) ;
- `POST /api/v1/auth/mfa/totp/enroll/begin` et `/enroll/confirm` : enrôlement TOTP ;
- `POST /api/v1/auth/mfa/webauthn/enroll/begin` et `/enroll/finish` : enrôlement passkey après MFA récent ;
- `GET /api/v1/auth/mfa/webauthn/factors` et `DELETE /api/v1/auth/mfa/webauthn/factors/{credential_id}` : lister/révoquer les passkeys ;
- `POST /api/v1/auth/mfa/webauthn/login/begin` et `/login/finish` : second facteur passkey après mot de passe ;
- `POST /api/v1/auth/mfa/recovery-codes/regenerate` : régénérer les codes de secours après MFA forte.

Les réponses de listing ne renvoient jamais de secret, code, clé privée ou matériel de challenge réutilisable.

## 10. Tests bloquants

- Vecteurs de test TOTP connus, périodes limites et dérive d'horloge ; URI otpauth, encodage UTF-8/labels et paramètres d'algorithme.
- Refus du rejeu TOTP, y compris deux validations concurrentes du même pas ; vérification d'un facteur actif, rejet d'un autre compte et révocation protégée du dernier facteur.
- Chiffrement TOTP, conservation des anciennes versions de clé pendant la rotation, rejet des versions inconnues et absence de secret dans les logs.
- WebAuthn : challenge, origine, RP ID, signature, type, credential, UV, expiration et rejeu invalides.
- Passkeys synchronisées avec compteur nul/non monotone sans faux blocage systématique.
- Enrôlement non finalisé inutilisable ; expiration TOTP après cinq minutes ; activation atomique face à deux confirmations concurrentes ; révocation immédiate.
- Code de récupération consommé une seule fois même sous concurrence ; régénération invalidant atomiquement l'ancien ensemble et ne renvoyant jamais les codes déjà générés.
- Challenge lié au bon compte, à la session et à l'opération ; TOTP pré-authentification à usage unique et épuisement après cinq échecs (implémenté/testé).
- Aucun plafond arbitraire sur les authentifications ou facteurs enregistrés.
- Rotation refresh concurrente : une seule rotation gagne, la réutilisation révoque la session ; access token précédent invalide immédiatement.
- Expiration absolue de trente jours non prolongée par les rotations ; liste et révocation des sessions isolées par compte.
- Timestamp MFA persisté côté serveur, non renouvelé par refresh, et step-up TOTP qui le met à jour après vérification du facteur exact.
- Rate limits anti-abus sans verrouillage permanent ni fuite d'existence de compte.
- Isolation inter-comptes et opérations transactionnelles.
- Remplacement du fournisseur e-mail sans changement de schéma MFA ni des facteurs existants.

La mise en production des passkeys exige encore les tests authentificateur/navigateur et la validation RP/origin en staging. Les contrôles TOTP, récupération, sessions, rotation et restauration restent des gates de sécurité pour tout déploiement.
