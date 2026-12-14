# Connexion distante — procédure de mise en service

Ce guide décrit la mise en service de l'API Amethys pour un launcher installé sur un autre PC. Il ne présume ni du nom de domaine API ni de l'existence d'un ingress public.

## État de départ

- Le serveur Axum écoute dans le réseau Docker privé.
- Le port hôte actuellement documenté est lié à `127.0.0.1:18081` : il ne doit pas être publié directement sur Internet.
- Le client desktop utilise `AMETHYS_ACCOUNT_API_URL`. Il exige HTTPS hors loopback et désactive les redirections HTTP.
- `/health/ready` doit répondre avec `status: ready` et `service: amethys-account-server`.
- `amethys-launcher.likounsee.com` est réservé au site vitrine. Le hostname API doit être choisi et validé séparément ; `api.likounsee.com` n'est qu'une proposition et ne doit pas être configuré sans validation DNS.

## 1. Pré-requis à confirmer

- [ ] Accès administrateur à la zone DNS du domaine choisi.
- [ ] Hostname API approuvé par le propriétaire du domaine.
- [ ] Accès au compte Cloudflare et possibilité de créer un Tunnel.
- [ ] SMTP transactionnel disponible avec TLS/STARTTLS.
- [ ] Secrets générés et stockés sur le serveur, jamais dans Git, le launcher ou les logs.
- [ ] Origine réelle de l'interface web de vérification e-mail et de WebAuthn décidée.

Ne pas publier l'inscription publique avant que SMTP, les clés de chiffrement, les paramètres WebAuthn et les procédures de récupération soient configurés.

## 2. Ingress réseau recommandé

Architecture cible :

`PC launcher → HTTPS public → Cloudflare Tunnel → Caddy → réseau Docker privé → account-server → PostgreSQL`

1. Créer le Tunnel Cloudflare sur le serveur et stocker son jeton dans le gestionnaire de secrets ou un fichier de secrets non versionné, accessible uniquement au compte de service.
2. Configurer le hostname API approuvé pour pointer vers Caddy via le Tunnel.
3. Configurer Caddy pour transmettre uniquement vers le service account-server sur le réseau Docker privé.
4. N'exposer aucun port Axum/PostgreSQL sur une interface publique.
5. Conserver les protections applicatives et ajouter les limites distribuées/WAF au niveau ingress pour l'inscription, la vérification e-mail, MFA, refresh et gestion de sessions.
6. Vérifier le renouvellement TLS et la reprise automatique du Tunnel après redémarrage.

Ne pas placer de jeton Cloudflare, mot de passe SMTP, clé Vault ou secret applicatif dans les commandes copiées dans un ticket.

## 3. Validation depuis le serveur

Depuis le serveur, vérifier le service local :

```sh
curl --fail --silent --show-error http://127.0.0.1:18081/health/live
curl --fail --silent --show-error http://127.0.0.1:18081/health/ready
```

La réponse readiness doit identifier le service attendu. Un résultat local ne prouve pas l'accessibilité depuis Internet.

## 4. Validation externe obligatoire

Depuis un PC qui n'est pas sur le réseau du serveur (par exemple une connexion mobile) :

```sh
curl --fail --silent --show-error https://<hostname-api-approuve>/health/live
curl --fail --silent --show-error https://<hostname-api-approuve>/health/ready
```

Contrôler également :

- [ ] Certificat TLS valide, chaîne complète et hostname correspondant.
- [ ] Aucun accès direct au port Axum depuis Internet.
- [ ] Aucun endpoint sensible accessible sans authentification.
- [ ] Réponses 429 sur les routes soumises aux limites après un test contrôlé.
- [ ] Logs sans jetons, mots de passe, preuves e-mail ni données MFA.
- [ ] Les réponses d'erreur n'exposent ni stack trace ni détails PostgreSQL.

## 5. Configuration du launcher

Sur le PC client, définir `AMETHYS_ACCOUNT_API_URL` avec l'origine HTTPS approuvée, par exemple :

```text
AMETHYS_ACCOUNT_API_URL=https://<hostname-api-approuve>/
```

Le hostname est volontairement un placeholder : ne pas le remplacer par le domaine du site vitrine ou par une adresse supposée. Redémarrer le launcher après modification.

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

## 7. Critère de clôture

La connexion distante n'est considérée comme opérationnelle qu'après un test PC client → HTTPS public → ingress → API → PostgreSQL, suivi d'un parcours de compte réussi. Les tests locaux et CI ne remplacent pas cette preuve.

Les sessions de jeu sont un flux séparé : les événements restent dans l'outbox SQLite jusqu'à l'accusé de réception API. La synchronisation distante doit être vérifiée après la validation de l'ingress, puis les cas Steam doivent être testés sans confondre la fin du client Steam avec celle du jeu.
