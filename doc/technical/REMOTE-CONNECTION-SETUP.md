# Architecture distante — serveur Amethys à domicile et relais e-mail Oracle

Ce document décrit l'architecture cible : **le serveur hébergé chez l'opérateur reste le cerveau et la source de vérité d'Amethys**. La VM Oracle Cloud Free Tier n'héberge ni l'API principale, ni PostgreSQL, ni les comptes, ni les profils, ni les sessions de jeu. Elle sert uniquement de relais SMTP sortant.

Aucun port entrant de la box domestique ne doit être ouvert.

## 1. Répartition des responsabilités

### Serveur à domicile — cœur Amethys

Il conserve :
- API account-server et services métier ;
- PostgreSQL et toutes les données persistantes ;
- création des comptes, profils, amis, sessions et événements ;
- génération du contenu des e-mails (vérification, récupération, alertes, etc.) ;
- outbox e-mail durable, suivi des tentatives et traitement des erreurs ;
- secrets applicatifs et clés de chiffrement, stockés localement de manière sécurisée.

Le serveur à domicile reste la source de vérité. La VM Oracle ne reçoit que les messages nécessaires à leur transport SMTP, pas les données métier complètes.

### VM Oracle Cloud Free Tier — transport e-mail uniquement

Elle conserve uniquement :
- un service relais SMTP ;
- une file d'attente SMTP temporaire pour les messages en attente de livraison ;
- les journaux techniques de transport avec rétention minimale ;
- les identifiants strictement nécessaires à l'authentification SMTP.

Elle ne doit pas héberger PostgreSQL, l'API Amethys, les comptes utilisateurs, les profils, les sessions de jeu ou les sauvegardes métier.

## 2. Noms DNS prévus (non activés)

- `likounsee.com` : domaine principal, pas encore acquis.
- `amethys-launcher.likounsee.com` : site vitrine prévu.
- `api.likounsee.com` : API hébergée à domicile derrière le tunnel sortant.
- `smtp.likounsee.com` ou un autre nom dédié : relais SMTP Oracle, à choisir plus tard.
- Domaine d'envoi : à choisir ; SPF, DKIM et DMARC seront publiés une fois le domaine acquis.

Les exemples de configuration utilisent `example.com` pour éviter de dépendre d'un domaine qui n'appartient pas encore à l'opérateur.

## 3. Flux réseau — API et site vitrine

`PC launcher → HTTPS Cloudflare → Cloudflare Tunnel sortant depuis le domicile → Caddy local → account-server → PostgreSQL local`

- Le serveur domestique initie la connexion Cloudflare Tunnel vers l'extérieur.
- Cloudflare reçoit le HTTPS public et transporte la requête dans le tunnel jusqu'à Caddy à domicile.
- Caddy distingue le hostname du site vitrine et celui de l'API.
- `amethys-launcher.likounsee.com` sert le site de présentation.
- `api.likounsee.com` sert les routes API et les pages web de vérification/récupération de compte.
- Le tunnel ne transporte pas les e-mails vers Oracle ; il sert uniquement aux requêtes web/API.
- Aucun port entrant de la box n'est ouvert.

Dans le tableau de bord Cloudflare Tunnel, les deux hostnames seront associés au même service local `http://caddy:80`. Caddy choisit ensuite le site selon l'en-tête Host. Le DNS et le tunnel ne seront configurés qu'après acquisition du domaine.

La disponibilité de l'API dépendra de l'alimentation, de la connexion Internet et de la disponibilité du serveur domestique. Prévoir supervision, redémarrage automatique et sauvegardes indépendantes.

## 4. Flux réseau — e-mails uniquement

`API à domicile → SMTP submission authentifiée + STARTTLS (TCP 587) → relais Oracle → serveurs MX destinataires (TCP 25)`

1. Le serveur Amethys génère le message et le place dans son outbox PostgreSQL chiffrée.
2. Il se connecte en sortie au relais Oracle sur le port de soumission 587 avec STARTTLS et authentification SMTP.
3. Le relais Oracle transmet le message au serveur MX destinataire via SMTP sortant TCP 25.
4. Le relais retourne l'état de soumission ; l'outbox à domicile gère les reprises, délais et échecs définitifs.

**Seul le flux SMTP entre le serveur domestique et Oracle passe par la VM.** Les appels API, les connexions des launchers, les requêtes PostgreSQL et les sessions de jeu ne passent jamais par Oracle.

La configuration Docker de l'account-server utilise un réseau de sortie dédié et les variables `SMTP_RELAY_HOST`, `SMTP_RELAY_PORT`, `SMTP_RELAY_USERNAME` et `SMTP_RELAY_PASSWORD`. Le port 587 est le défaut. Le port 25 n'est pas utilisé par le serveur domestique : il est réservé à la livraison SMTP sortante depuis Oracle vers les MX destinataires.

La connexion au relais est chiffrée et authentifiée. Un VPN WireGuard entre domicile et Oracle peut être ajouté plus tard pour restreindre encore l'accès, mais il n'est pas nécessaire au fonctionnement SMTP si STARTTLS, l'authentification et les règles de pare-feu sont correctement configurés.

Ne jamais exposer un relais ouvert. Le relais doit refuser toute soumission anonyme, exiger STARTTLS et une authentification dédiée, appliquer des limites de débit et journaliser les événements sans enregistrer le contenu des messages ni les jetons.

## 5. Restriction Oracle sur le port 25

Oracle Cloud peut restreindre le trafic SMTP sortant TCP 25 depuis les instances Compute. **Ne pas présumer que le port 25 sortant est disponible sur une VM Free Tier.** Vérifier la politique applicable à la région et au compte, puis suivre la procédure officielle Oracle pour demander la levée de restriction si elle est proposée et nécessaire.

La VM ne pourra jouer le rôle de relais Internet direct que lorsque la connectivité TCP 25 sortante aura été effectivement autorisée et testée. Si Oracle ne l'autorise pas pour le compte, il faudra choisir un fournisseur de relais SMTP sortant compatible ; ne pas contourner les restrictions réseau.

## 6. DNS et authentification e-mail

Avant les envois de production :
- [ ] choisir le domaine ou sous-domaine d'envoi ;
- [ ] publier un SPF qui autorise précisément l'IP publique du relais Oracle (ou le mécanisme prévu) ;
- [ ] configurer DKIM sur le relais et publier la clé publique DNS ;
- [ ] publier une politique DMARC initiale adaptée, puis la renforcer après observation ;
- [ ] configurer un nom HELO/EHLO cohérent et le reverse DNS/PTR de l'IP publique si Oracle permet de le définir ;
- [ ] vérifier la réputation de l'IP et les exigences des principaux destinataires ;
- [ ] traiter les bounces et plaintes, et respecter désinscription/rétention selon la nature des e-mails.

L'IP publique d'une VM Free Tier n'est pas automatiquement une IP d'envoi e-mail de bonne réputation. La délivrabilité doit être mesurée ; une livraison SMTP acceptée ne garantit pas l'arrivée en boîte de réception.

## 7. Sécurité et exploitation

- [ ] aucun relais SMTP ouvert ni soumission anonyme ;
- [ ] STARTTLS obligatoire sur le port 587 et authentification SMTP dédiée ;
- [ ] pare-feu Oracle : ne pas exposer PostgreSQL, API ou SSH au public ; restreindre l'administration ;
- [ ] réseau Docker de sortie SMTP distinct des réseaux internes de base de données ;
- [ ] limiter au niveau du pare-feu hôte les destinations sortantes du conteneur account-server au relais SMTP et au port de soumission nécessaire ;
- [ ] secrets stockés dans un gestionnaire ou fichiers protégés, permissions minimales ;
- [ ] limites par compte, destinataire et période ; protection anti-abus ;
- [ ] file d'attente persistante limitée sur Oracle, avec politique de rétention ;
- [ ] logs sans corps de message, jetons de vérification ou données personnelles inutiles ;
- [ ] mises à jour de sécurité et redémarrage automatique ;
- [ ] alertes sur file bloquée, erreurs SMTP, quota disque et expiration TLS ;
- [ ] procédure de rotation des secrets et de révocation du relais.

Les messages de vérification et de récupération contiennent des liens ou codes sensibles. Le relais doit les transporter sans les exposer dans les journaux.

## 8. Validation bout en bout

### Connectivité API
- [ ] un PC externe accède à l'API domestique via HTTPS et le tunnel sortant ;
- [ ] aucun port de la box domestique n'est redirigé ;
- [ ] l'API et PostgreSQL ne sont pas directement exposés ;
- [ ] le site vitrine et l'API utilisent des hostnames distincts ;
- [ ] les parcours d'inscription, connexion, MFA et récupération fonctionnent depuis un PC externe.

### E-mail
- [ ] le serveur domestique crée un message de test dans son outbox ;
- [ ] la soumission SMTP authentifiée avec STARTTLS au relais Oracle fonctionne sur TCP 587 ;
- [ ] le relais peut joindre un MX distant sur TCP 25 après autorisation Oracle ;
- [ ] SPF, DKIM et DMARC passent les vérifications ;
- [ ] les erreurs temporaires sont reprises sans doublon et les erreurs définitives sont visibles ;
- [ ] les bounces et journaux ne divulguent pas de secrets ;
- [ ] un arrêt/redémarrage du relais ne perd pas les messages déjà acceptés dans sa file.

## 9. État de préparation

La configuration du dépôt est préparée avec des hostnames et identifiants fictifs. Aucun domaine, tunnel, VM, DNS, relais SMTP ou secret de production n'est configuré. Le déploiement réel attendra l'acquisition du domaine et la création de la VM.

La VM Oracle est considérée opérationnelle uniquement comme relais SMTP lorsque le test complet serveur domestique → SMTP submission TLS → relais Oracle → MX distant réussit, avec authentification et vérifications SPF/DKIM/DMARC.

Le service Amethys principal reste hébergé à domicile. Les launchers accèdent directement à ce serveur par son tunnel HTTPS ; seul le transport des e-mails passe par Oracle.
