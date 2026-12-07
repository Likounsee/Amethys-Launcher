# Amethys Account System — modèle de données cible

> Modèle logique cible. Une première migration SQL est maintenant présente dans `apps/account-server/migrations/0001_account_mfa_foundation.sql` ; elle pose les tables initiales des comptes et facteurs MFA, sans constituer encore le schéma complet du modèle.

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

### public_profiles

Compte, pseudo affiché, pseudo canonique normalisé unique, date de dernier changement et indicateur de génération. Le cooldown de 30 jours est contrôlé côté serveur et protégé contre les courses par transaction.

### password_credentials

Compte, hash Argon2id, date de changement et version du credential. Aucun mot de passe ou réponse secrète en clair.

### mfa_credentials

Compte, type de facteur, état, dates, nom d'appareil/facteur. TOTP : secret chiffré avec clé externe à la base. WebAuthn : credential ID et clé publique. Codes de récupération : valeurs aléatoires affichées une fois et stockées hashées.

### devices

Compte, identifiant d'installation opaque, nom choisi, type/version client, clé publique éventuelle, statut de confiance, dates et révocation. Éviter les fingerprints matériels intrusifs. Une réinstallation peut devenir un nouvel appareil.

### sessions

Compte, appareil, hash du refresh token, famille de rotation, émission/expiration/dernière utilisation, révocation et motif. Le token brut n'est remis qu'au client au moment de sa création/rotation.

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
- Rotation refresh token et invalidation de l'ancien atomiques.
- Unicité du pseudo garantie par index unique.
- Consommation d'un code de récupération unique.
- Changements de lien familial transactionnels.
- Sanction et audit écrits ensemble.
- Outbox écrite dans la transaction de l'événement métier.

## 6. Migrations

SQL versionné et immuable après production ; test sur DB vide et depuis la version précédente ; stratégie expand/contract ; pas de migration destructive sans sauvegarde et plan de compatibilité. Les migrations ne sont pas considérées validées avant test de restauration et test CI.
