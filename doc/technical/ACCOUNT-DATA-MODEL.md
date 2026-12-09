# Amethys Account System — modèle de données cible

 > Modèle logique cible et état SQL réellement présent. Les migrations `0001` à `0017` couvrent comptes/MFA, sessions, e-mail, profils sociaux, relations d'amis, connexions de plateformes, temps de jeu et succès. Les API natives de profil et d'amitié sont exposées ; médias et synchronisation des fournisseurs restent à développer.

## 1. Principes

- PostgreSQL est la source de vérité des comptes distants.
- Identifiants UUID et horodatages UTC.
- Contraintes d'unicité et d'autorisation imposées en base.
- Secrets MFA chiffrés ou hashés selon leur nature.
- Rétention, export et suppression prévus dès les premières migrations.
- Données synthétiques uniquement en tests.

## 2. Entités

### accounts

Identifiant, statut, e-mail principal normalisé et vérifié, e-mail de récupération facultatif, nom/prénom si la collecte est juridiquement validée, pays/région, catégorie d'âge déclarée, dates de création/modification et demande de suppression.

**Aucun champ date_of_birth dans le profil.** La date saisie dans la confirmation locale des pages matures n'est pas envoyée à cette table.

### account_profiles

**Implémenté en SQL par les migrations `0016` et `0017`, avec API HTTP et UI de base.** Un profil est créé automatiquement à l'insertion d'un compte, y compris pour les comptes existants via backfill. Il contient un handle unique sans distinction de casse, une bio, des clés d'assets avatar/bannière (jamais des URL arbitraires), la visibilité du profil et de l'activité (`public`, `friends`, `private`) ainsi que les préférences de présence et d'activité. Les handles générés pour les anciens comptes sont stables (`player_<id>`). Le serveur valide le handle et limite son changement à une fois tous les 30 jours. L'édition du handle, de la bio et des paramètres de visibilité est disponible dans l'écran Compte. L'upload d'avatar/bannière et les médias servis restent à développer.

### password_credentials

Implémentation actuelle : table `password_credentials` séparée, hash Argon2id PHC à paramètres fixes, sel aléatoire, date de changement. Aucun mot de passe en clair. Les services de domaine permettent initialisation, vérification de login sans émission de session et changement protégé par MFA avec révocation des autres sessions.

### mfa_credentials

Compte, type de facteur, état, dates, nom d'appareil/facteur. TOTP : secret chiffré avec clé externe à la base. WebAuthn : credential ID et clé publique. Codes de récupération : valeurs aléatoires affichées une fois et stockées hashées.

### account_friendships

**Implémenté en SQL par la migration `0016` avec API HTTP et interface de base.** Une relation unique par paire de comptes, ordonnée en base, couvre les demandes en attente, les amitiés acceptées et les blocages. Le demandeur et l'auteur du blocage sont conservés ; les contraintes empêchent les relations incohérentes.

### account_platform_connections

**Implémenté en SQL par la migration `0016` ; OAuth et synchronisation à développer par fournisseur.** Une connexion par fournisseur et par compte, identifiant externe unique, état de connexion et champs réservés aux tokens chiffrés avec version de clé. Aucun mot de passe de plateforme ni cookie brut n'est prévu. Une intégration ne doit jamais être requise pour créer un profil ou utiliser les amis Amethys.

### account_game_activity

**Implémenté en SQL par la migration `0016` ; collecte et agrégation à développer.** Temps total en secondes par compte/source/jeu, identifiants externes et identifiant canonique de catalogue facultatif, dates de première et dernière activité. La donnée est agrégée, pas un journal détaillé de chaque session.

### account_game_achievements

**Implémenté en SQL par la migration `0016` ; import et normalisation à développer.** Succès par compte/source/jeu, identifiant externe, titre et description snapshot, clé d'asset, progression et date de déblocage. Les IDs canoniques permettent une présentation unifiée lorsque le catalogue sait faire correspondre les jeux.

### devices

Compte, identifiant d'installation opaque, nom choisi, type/version client, clé publique éventuelle, statut de confiance, dates et révocation. Éviter les fingerprints matériels intrusifs. Une réinstallation peut devenir un nouvel appareil.

### sessions

Implémentation actuelle : `account_sessions` conserve compte, nom d'appareil facultatif, dates, hash SHA-256 de l'access token, expiration access/refresh, timestamp de dernière authentification MFA et révocation. `account_session_refresh_tokens` conserve chaque hash de refresh token, sa consommation et le hash du token de remplacement. `account_session_security_events` audite création, rotation, révocation et rejeu. Les access tokens expirent après dix minutes ; la session a une échéance absolue de trente jours que la rotation ne prolonge pas. Le rejeu d'un refresh token consommé révoque toute la session. Les jetons bruts ne sont remis qu'au client lors de la création/rotation. La liste active des appareils et la révocation individuelle/des autres sessions sont disponibles dans le domaine, pas encore via HTTP.

### login_events

Résultat, date, appareil, catégorie de risque et métadonnées réseau minimisées. Rétention limitée. Les erreurs ne révèlent pas l'existence d'un compte.

### recovery_cases

Compte, type, statut, références minimales de preuves, résultats, décision, acteur et horodatages. Aucune biométrie faciale ou vocale.

### family_links

Compte parent, compte enfant, état d'invitation/consentement, portée des permissions et dates. Interdire les cycles et liens incohérents.

### age_policy_versions

Pays, région, version, période d'effet, catégories, seuils de contenu, références de politique et statut de revue juridique. La majorité civile, l'accès à un contenu et l'âge d'un service sont séparés.

### user_preferences

Préférences de notification, seuil d'achat (100 € par défaut ou 50 €), filtres et paramètres de sécurité. Les réglages réduisant les alertes sont historisés sans conserver de secret.

### conversation_filter_consents

Conversation, participant, demande, acceptation/révocation et timestamps. Le filtre partagé ne peut être désactivé que si tous les participants requis ont accepté.

### moderation_reports / moderation_actions / appeals

Séparer signalement, décision, sanction et contestation. Conserver références minimales, type, statut, priorité, motif, durée, acteur et décision d'appel. Éviter de dupliquer tout le contenu privé si une référence limitée suffit.

### audit_events

Acteur, action, ressource, résultat, date, corrélation et justification. Pas de mot de passe, token, secret MFA ou contenu privé superflu.

### outbox_events

Identifiant unique, type/version, payload minimisé, disponibilité, tentatives, statut et date de traitement. Les payloads ne contiennent aucun secret.

## 3. Relations

~~~mermaid
erDiagram
  ACCOUNTS ||--|| PUBLIC_PROFILES : has
  ACCOUNTS ||--o{ MFA_CREDENTIALS : enrolls
  ACCOUNTS ||--o{ DEVICES : owns
  ACCOUNTS ||--o{ SESSIONS : opens
  DEVICES ||--o{ SESSIONS : originates
  ACCOUNTS ||--o{ RECOVERY_CASES : requests
  ACCOUNTS ||--o{ FAMILY_LINKS : parent_or_child
  ACCOUNTS ||--o{ USER_PREFERENCES : configures
  ACCOUNTS ||--o{ MODERATION_REPORTS : files
  ACCOUNTS ||--o{ AUDIT_EVENTS : actor
~~~

## 4. Données à ne pas conserver

- DOB exacte dans le profil.
- Photo ou gabarit facial.
- Enregistrement vocal biométrique.
- Mot de passe en clair.
- Access/refresh token brut côté serveur.
- Mot de passe Steam/Epic/EA.
- Cookies bruts d'une session externe.
- Historique détaillé de bibliothèque locale par défaut.
- Localisation GPS continue.
- Données complètes de carte si un prestataire de paiement peut les traiter.

## 5. Transactions obligatoires

- Création compte/profil/credentials/outbox cohérente.
- Rotation refresh token, invalidation de l'ancien et création du suivant atomiques ; détection de rejeu et révocation de session.
- Création/révocation de session et événement de sécurité écrits dans la même transaction.
- Unicité du pseudo garantie par index unique.
- Consommation d'un code de récupération unique.
- Changements de lien familial transactionnels.
- Sanction et audit écrits ensemble.
- Outbox écrite dans la transaction de l'événement métier.

## 6. Migrations

SQL versionné et immuable après production ; migrations présentes : `0001` à `0017`, dont `0016_social_profile_and_gaming.sql` pour profils, amitiés, plateformes, temps de jeu et succès, puis `0017_social_profile_handle_cooldown.sql` pour le cooldown des pseudonymes. La migration `0004` exige le rôle `account_runtime` et lui accorde uniquement USAGE sur le schéma et SELECT/INSERT/UPDATE/DELETE sur les tables applicatives ; les privilèges par défaut s'appliquent aux futures tables créées par le rôle migrateur. Test sur DB vide et depuis la version précédente ; stratégie expand/contract ; pas de migration destructive sans sauvegarde et plan de compatibilité. Les migrations ne sont pas considérées validées avant test de restauration et test CI.
