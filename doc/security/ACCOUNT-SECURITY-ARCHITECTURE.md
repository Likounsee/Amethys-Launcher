# Amethys Account System — architecture de sécurité

> Exigences de conception à implémenter et vérifier. Ce document n'est ni une certification ni une garantie d'inviolabilité.

## 1. Actifs et menaces

Actifs : comptes, données personnelles, hash de mots de passe, facteurs MFA, sessions, appareils, dossiers de récupération, liens familiaux, modération, accès admin, clés d'infrastructure et sauvegardes.

Menaces : brute force, credential stuffing, phishing, vol d'appareil, malware local, compte admin compromis, abus interne, bot de création de compte, fuite DB, compromission CI/CD/fournisseur, déni de service et abus de récupération.

Un appareil dont le système d'exploitation est compromis ne peut pas être considéré comme entièrement protégé.

## 2. Mot de passe et MFA

- Argon2id, paramètres calibrés sur l'infrastructure réelle et versionnés.
- Sel unique via le format standard du hash.
- Rate limits progressifs et messages anti-énumération.
- Reset avec jeton aléatoire court, usage unique et hashé.
- Aucun secret dans logs, analytics, crash dumps ou traces.
- MFA obligatoire avant activation complète du compte.
- Passkeys/WebAuthn et clés FIDO2 privilégiées ; TOTP disponible.
- Codes de récupération aléatoires, affichés une fois, hashés et consommables une seule fois.
- SMS/e-mail ne remplacent pas seuls un facteur fort.
- Modification d'un facteur exige authentification récente et alerte.

WebAuthn doit vérifier challenge unique, origine, RP ID, signature, credential, expiration et liaison à la tentative. Ne jamais réimplémenter la cryptographie.

## 3. Sessions

- Access token court, audience et scopes minimaux.
- Refresh token opaque, CSPRNG, hashé en DB.
- Rotation atomique à chaque refresh.
- Détection de réutilisation d'un ancien token et révocation de sa famille.
- Révocation par session, appareil, autres sessions ou compte.
- Stockage client dans coffre OS.
- Aucun jeton dans JSON, SQLite de bibliothèque, logs ou cookies copiés.
- Horloges et expirations contrôlées côté serveur.

## 4. Appareils de confiance

Enregistrement explicite, nom choisi, révocation à distance et clé d'appareil possible. La confiance réduit la friction mais ne supprime pas la réauthentification des opérations sensibles. Une réinstallation ou un changement matériel ne prouve pas une attaque.

## 5. QR et phishing — après 0.4.0

Le protocole mobile futur doit utiliser un challenge aléatoire à usage unique, expiration maximale de cinq minutes, sans mot de passe ni jeton permanent dans le QR. Afficher appareil/opération/contexte disponible et demander une confirmation explicite sur un téléphone déjà authentifié. Rejeter défi expiré, consommé ou modifié. Aucune approbation silencieuse.

## 6. Alertes

- Cinq échecs sur 24 heures glissantes déclenchent une alerte selon les préférences.
- Désactiver les notifications ne désactive ni rate limits ni protections serveur.
- Agréger les alertes pour éviter le spam.
- Historique et appareils visibles sur clients connectés, cible < 60 secondes.
- Pas de push automatique sur tous les appareils à chaque connexion approuvée.
- IP et ville estimée ne sont pas des preuves.

## 7. Kill switch

MFA forte récente obligatoire, confirmation claire, révocation atomique de toutes les sessions et refresh token families, invalidation des autorisations suspectes, blocage temporaire optionnel des nouvelles connexions, notification par canaux sûrs et récupération renforcée. Rate limit et audit contre les abus.

## 8. Localisation et achats

GPS facultatif, expliqué et demandé pour une finalité précise ; aucun suivi continu. VPN autorisé ; pas de blocage sur sa seule présence. Le risque d'achat combine plusieurs signaux. Paiement Amethys : réauthentification au-dessus de 100 € par défaut, option 50 €, et challenge en cas de risque élevé. Les règles des boutiques externes restent leurs propres règles.

## 9. Administration et RBAC

Rôles minimaux : support, modération, sécurité, exploitation. Passkey/clé matérielle, MFA récente, moindre privilège, justification, journal protégé, accès break-glass limité et audité. Aucun compte partagé, identifiant par défaut, super-compte d'impersonation ou accès aux secrets utilisateur. Le support peut déclencher une réinitialisation, jamais lire ou choisir le mot de passe.

## 10. Données

TLS partout ; chiffrement volumes et sauvegardes ; chiffrement applicatif des champs particulièrement sensibles si nécessaire ; clés hors base via KMS/secret manager ; rotation documentée. Pas de PII/secrets dans logs. Pas de DOB exacte au profil, biométrie faciale/vocale, vente de données ou partage publicitaire. Rétention minimale et accès audités.

## 11. Déploiement

Secrets fournis à l'exécution, jamais dans Git ou image ; dépendances et actions CI épinglées ; environnements séparés ; données synthétiques ; revue des changements sensibles ; migrations compatibles ; sauvegarde avant migration destructive ; rollback documenté.

## 12. Tests requis

- Brute force, credential stuffing et énumération.
- Replay MFA, WebAuthn challenge et refresh token.
- Concurrence de rotation, révocation et kill switch.
- IDOR/BOLA sur chaque ressource.
- Escalade de privilèges et accès inter-comptes.
- CSRF si la console web utilise des cookies.
- Contournement des liens familiaux.
- Abus des signalements et sanctions.
- Injection, validation, limites et déni de service.
- Fuite de secrets dans logs, crash reports et backups.
- Export, suppression, rétention et restauration.
- Tests de sécurité du pipeline de déploiement.

CI verte seule n'est pas une garantie de sécurité.
