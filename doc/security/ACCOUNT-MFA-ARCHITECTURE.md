# Amethys MFA — architecture indépendante des fournisseurs

> Décision de conception pour 0.4.0. Le serveur Axum et la migration SQL initiale existent. Les primitives TOTP (RFC 6238), le chiffrement authentifié des secrets, un key ring versionné et le chargement des clés injectées dans l'environnement au démarrage sont implémentés ; les services de domaine couvrent maintenant l'enrôlement TOTP avec réauthentification récente, la confirmation/activation transactionnelle, la vérification active avec anti-rejeu, la révocation auditée avec protection du dernier facteur et les codes de récupération Argon2id à usage unique avec régénération atomique. Des tests PostgreSQL couvrent expiration, activation concurrente, rejeu, révocation, réauthentification ancienne et consommation concurrente des codes de récupération. Le domaine de sessions opaques est également implémenté : access tokens de dix minutes, durée absolue de session de trente jours, rotation atomique des refresh tokens, détection de réutilisation avec révocation de la session, liste des appareils actifs et révocation individuelle ou globale des autres sessions. Le passage mot de passe → TOTP utilise maintenant un challenge de pré-authentification de cinq minutes, dont seul le hash du jeton est stocké ; cinq échecs épuisent ce challenge et sa consommation avec l'émission de session est atomique. Les endpoints authentifiés, WebAuthn et les tests HTTP restent à réaliser. Le KMS externe et la ré-encryption automatisée des secrets lors d'une rotation restent à intégrer.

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

- Le serveur génère et stocke un challenge aléatoire, à durée courte, lié au compte, à l'opération et à la session.
- Vérifier strictement challenge, origine autorisée, RP ID, type d'opération, signature, credential ID, présence et vérification utilisateur selon la politique.
- Enrôlement : la nouvelle credential reste en attente jusqu'à validation complète de l'attestation/credential ; elle n'est pas utilisable avant finalisation.
- Persister le credential ID, la clé publique, les transports connus si utiles, les métadonnées nécessaires et les dates ; ne jamais stocker de clé privée.
- Ne pas supposer que le compteur de signature est toujours strictement croissant : les passkeys synchronisées peuvent avoir des compteurs nuls ou non fiables. Appliquer la détection de clonage selon les signaux réellement disponibles, sans bloquer abusivement une passkey légitime.
- La politique exige la vérification utilisateur (UV) pour les opérations où le facteur doit prouver l'intention de l'utilisateur. Une passkey n'est considérée comme facteur MFA satisfaisant que si les propriétés vérifiées correspondent à la politique du compte.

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
- `mfa_challenges` : id, account_id, pre_auth_session_id, purpose, method, challenge_hash, expires_at, consumed_at, attempts ;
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

Le key ring accepte plusieurs versions : la version active chiffre les nouveaux secrets et les anciennes versions restent disponibles pour déchiffrer les facteurs existants. Au démarrage, `MFA_TOTP_KEYS` reçoit des entrées `version=hex` séparées par des points-virgules et `MFA_TOTP_ACTIVE_KEY_VERSION` désigne la version active. Les clés doivent être injectées par le gestionnaire de secrets du déploiement, jamais commitées ni journalisées. La rotation cryptographique est amorcée, mais la tâche de ré-encryption des lignes existantes et l'adaptateur KMS externe restent à développer. Une interface de notification permet de changer Brevo ou un autre fournisseur. Ces interfaces ne doivent pas masquer les différences de sécurité entre TOTP et WebAuthn, ni transformer un échec fournisseur en validation MFA.

## 9. API cible

Les routes de connexion déjà listées dans le contrat API sont complétées par :
- `GET /auth/mfa/factors` : lister les facteurs du compte courant (métadonnées uniquement) ;
- `POST /auth/mfa/totp/enroll` : commencer un enrôlement TOTP ;
- `POST /auth/mfa/totp/confirm` : confirmer et activer TOTP ;
- `POST /auth/mfa/webauthn/register/options` : options de création ;
- `POST /auth/mfa/webauthn/register/verify` : vérifier et activer la credential ;
- `DELETE /auth/mfa/factors/{factor_id}` : révoquer un facteur après réauthentification récente ;
- `POST /auth/mfa/recovery-codes/regenerate` : régénérer les codes de secours après MFA forte.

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

Aucun service de compte ne doit être ouvert avant la réussite des tests de sécurité, de récupération et de restauration définis dans le plan 0.4.0.
