# Connexion distante — procédure de mise en service

Ce guide décrit la mise en service de l'API Amethys pour un launcher installé sur un autre PC. L'hébergement cible est une VM Oracle Cloud Always Free / Free Tier. La VM reçoit le trafic Internet ; aucun port de la box domestique ne doit être ouvert.

## Noms DNS et responsabilités

- `likounsee.com` : domaine principal.
- `amethys-launcher.likounsee.com` : site vitrine et présentation du launcher uniquement.
- `api.likounsee.com` : hostname API proposé pour le backend Amethys ; à confirmer avant de créer l'enregistrement DNS ou de publier cette valeur dans le launcher.
- La zone DNS peut être gérée chez le registrar ou chez Cloudflare. Le site vitrine et l'API sont deux services distincts et peuvent pointer vers des hébergements différents.

## État de départ

- Le serveur Axum écoute dans le réseau Docker privé.
- Le port hôte actuellement documenté est lié à `127.0.0.1:18081` : il ne doit pas être publié directement sur Internet.
- Le client desktop utilise `AMETHYS_ACCOUNT_API_URL`. Il exige HTTPS hors loopback et désactive les redirections HTTP.
- `/health/ready` doit répondre avec `status: ready` et `service: amethys-account-server`.
- Aucun hostname API n'est encore considéré comme activé tant que DNS, TLS et le test externe ne sont pas validés.

## 1. Pré-requis à confirmer

- [ ] VM Oracle Cloud créée dans les limites du plan Free Tier, avec une capacité compatible avec PostgreSQL, l'API et les services annexes.
- [ ] IP publique réservée/stable associée à la VM (préférable à une IP éphémère).
- [ ] Accès administrateur à la zone DNS de `likounsee.com`.
- [ ] Confirmation du hostname API, proposé ici : `api.likounsee.com`.
- [ ] Règles réseau Oracle (Security List ou Network Security Group) et pare-feu système configurés.
- [ ] SMTP transactionnel disponible avec TLS/STARTTLS.
- [ ] Secrets générés et stockés sur le serveur, jamais dans Git, le launcher ou les logs.
- [ ] Origine réelle de l'interface web de vérification e-mail et de WebAuthn décidée.
- [ ] Sauvegarde hors VM et procédure de restauration testable.

Le plan Free Tier peut avoir des limites de ressources et de capacité régionale ; vérifier les quotas et la disponibilité dans le compte Oracle. Ne pas supposer que la VM est déployée ou accessible tant que les tests n'ont pas été faits.

Ne pas publier l'inscription publique avant que SMTP, les clés de chiffrement, les paramètres WebAuthn et les procédures de récupération soient configurés.

## 2. DNS et ingress Oracle Cloud

Architecture cible :

`PC launcher → HTTPS public → IP publique Oracle → pare-feu Oracle → pare-feu VM → Caddy → réseau Docker privé → account-server → PostgreSQL`

1. Associer une IP publique stable à la VM Oracle.
2. Créer un enregistrement DNS `A` pour `api.likounsee.com` vers cette IP, après confirmation du hostname. Ne pas faire pointer `amethys-launcher.likounsee.com` vers l'API : ce nom est réservé au site vitrine.
3. Dans Oracle Cloud, autoriser les connexions entrantes TCP 443 vers la VM. N'autoriser TCP 80 que si nécessaire pour la redirection HTTP→HTTPS ou le challenge ACME HTTP-01.
4. Limiter SSH (TCP 22) à l'adresse IP d'administration, ou utiliser une méthode d'accès d'administration privée. Ne jamais ouvrir SSH à tout Internet sans nécessité.
5. Appliquer les mêmes restrictions dans le pare-feu du système d'exploitation.
6. Installer Caddy comme reverse proxy TLS et le relier au service account-server sur le réseau Docker privé.
7. Ne publier aucun port PostgreSQL ni port Axum brut sur l'interface publique. Le port local `127.0.0.1:18081` reste local si cette liaison est utilisée.
8. Configurer les limites de débit et protections applicatives ; ajouter Cloudflare Proxy/WAF si souhaité et correctement configuré. Un Cloudflare Tunnel est une alternative possible à l'exposition directe de 443, pas une obligation dans le scénario IP publique Oracle.
9. Vérifier le renouvellement TLS, le redémarrage automatique des services et la persistance des données après redémarrage de la VM.

L'ouverture des ports se fait dans les règles réseau Oracle et le pare-feu de la VM ; elle ne nécessite aucune modification du routeur/box domestique. Une demande au support Oracle ne devrait être nécessaire que si le compte ou la région rencontre une restriction spécifique documentée.

Ne pas placer de jeton Cloudflare, mot de passe SMTP, clé Vault ou secret applicatif dans les commandes copiées dans un ticket.

## 3. Validation depuis la VM

Depuis la VM, vérifier le service local :

```sh
curl --fail --silent --show-error http://127.0.0.1:18081/health/live
curl --fail --silent --show-error http://127.0.0.1:18081/health/ready
```

La réponse readiness doit identifier le service attendu. Un résultat local ne prouve pas l'accessibilité depuis Internet.

## 4. Validation externe obligatoire

Depuis un PC qui n'est pas sur le réseau de la VM (par exemple une connexion mobile) :

```sh
curl --fail --silent --show-error https://api.likounsee.com/health/live
curl --fail --silent --show-error https://api.likounsee.com/health/ready
```

Ces commandes ne deviennent applicables qu'après confirmation et configuration du DNS API.

Contrôler également :

- [ ] Certificat TLS valide, chaîne complète et hostname correspondant.
- [ ] Aucun accès direct au port Axum ou PostgreSQL depuis Internet.
- [ ] Aucun endpoint sensible accessible sans authentification.
- [ ] Réponses 429 sur les routes soumises aux limites après un test contrôlé.
- [ ] Logs sans jetons, mots de passe, preuves e-mail ni données MFA.
- [ ] Les réponses d'erreur n'exposent ni stack trace ni détails PostgreSQL.

## 5. Configuration du launcher

Sur le PC client, définir `AMETHYS_ACCOUNT_API_URL` avec l'origine HTTPS API approuvée :

```text
AMETHYS_ACCOUNT_API_URL=https://api.likounsee.com/
```

Cette valeur reste une proposition jusqu'à validation du sous-domaine et du déploiement. Ne pas la remplacer par le domaine du site vitrine. Redémarrer le launcher après modification.

Le client vérifie `/health/ready` sans transmettre de jeton avant les opérations de compte. Les jetons de session restent dans le coffre-fort du système d'exploitation ; ils ne doivent jamais être copiés dans les préférences.

## 6. Parcours de validation bout en bout

- [ ] Depuis le PC client, la readiness API réussit.
- [ ] Inscription de test et réception du courriel de vérification.
- [ ] Vérification e-mail et enrôlement MFA.
- [ ] Connexion, renouvellement du jeton et déconnexion.
- [ ] Vérification que la révocation invalide bien le refresh token.
- [ ] Coupure réseau contrôlée : le launcher affiche une erreur compréhensible et ne perd pas les données locales.
- [ ] Retour réseau : reprise de la synchronisation des sessions de jeu sans doublon.
- [ ] Contrôle des logs, métriques, alertes et sauvegardes après le parcours.
- [ ] Redémarrage de la VM : services, TLS et API reviennent correctement.
- [ ] Restauration d'une sauvegarde sur un environnement séparé démontrée.

## 7. Critère de clôture

La connexion distante n'est considérée comme opérationnelle qu'après un test PC client → HTTPS public → ingress Oracle → reverse proxy → API → PostgreSQL, suivi d'un parcours de compte réussi. Les tests locaux et CI ne remplacent pas cette preuve.

Les sessions de jeu sont un flux séparé : les événements restent dans l'outbox SQLite jusqu'à l'accusé de réception API. La synchronisation distante doit être vérifiée après la validation de l'ingress, puis les cas Steam doivent être testés sans confondre la fin du client Steam avec celle du jeu.
