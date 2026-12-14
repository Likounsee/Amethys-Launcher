# Architecture distante — serveur Amethys à domicile et relais e-mail Oracle

Ce document décrit l'architecture cible décidée : **le serveur hébergé chez l'opérateur reste le cerveau et la source de vérité d'Amethys**. La VM Oracle Cloud Free Tier n'héberge ni l'API principale, ni PostgreSQL, ni les comptes, ni les profils, ni les sessions de jeu. Elle sert uniquement de relais SMTP sortant.

Aucun port entrant de la box domestique ne doit être ouvert.

## 1. Répartition des responsabilités

### Serveur à domicile — cœur Amethys

Il conserve :
- API account-server et services métier ;
- PostgreSQL et toutes les données persistantes ;
- création des comptes, profils, sessions et événements ;
- génération du contenu des e-mails (vérification, récupération, alertes, etc.) ;
- outbox e-mail durable, suivi des tentatives et traitement des erreurs ;
- secrets applicatifs et clés de chiffrement, stockés localement de manière sécurisée.

Le serveur à domicile reste la source de vérité. La VM Oracle ne doit recevoir que les messages nécessaires à leur transport SMTP, pas les données métier complètes.

### VM Oracle Cloud Free Tier — transport e-mail uniquement

Elle conserve uniquement :
- un service relais SMTP ;
- une file d'attente SMTP temporaire pour les messages en attente de livraison ;
- les journaux techniques de transport avec rétention minimale et sans contenu sensible inutile ;
- les certificats et secrets strictement nécessaires à l'authentification du serveur Amethys.

Elle ne doit pas héberger PostgreSQL, l'API Amethys, les comptes utilisateurs, les profils, les sessions de jeu ou les sauvegardes métier.

## 2. Domaines

- `likounsee.com` : domaine principal.
- `amethys-launcher.likounsee.com` : site vitrine et présentation du launcher.
- `api.likounsee.com` : nom envisagé pour l'API Amethys à domicile, à confirmer. Ce nom ne doit pas pointer vers la VM SMTP Oracle.
- Domaine d'envoi e-mail : à définir selon la stratégie DNS e-mail (par exemple `likounsee.com` ou un sous-domaine dédié).

Les enregistrements DNS du site, de l'API et du courrier sont indépendants. Prévoir SPF, DKIM et DMARC pour le domaine d'envoi avant les envois réels.

## 3. Flux réseau cible

### Accès au serveur Amethys à domicile

`PC launcher → HTTPS public → tunnel sortant initié depuis le domicile → reverse proxy local → API Amethys → PostgreSQL local`

Utiliser un tunnel sortant (par exemple Cloudflare Tunnel) ou une solution VPN/relais adaptée. Le serveur domestique établit lui-même la connexion sortante ; aucune redirection de port sur la box n'est requise. Le hostname `api.likounsee.com`, s'il est retenu, doit aboutir à ce tunnel et au serveur domestique, jamais à la VM Oracle SMTP.

La disponibilité de l'API dépendra de l'alimentation, de la connexion Internet et de la disponibilité du serveur domestique. Prévoir supervision, redémarrage automatique et sauvegardes indépendantes.

### Transport des e-mails

`API à domicile → soumission SMTP authentifiée via VPN privé → relais SMTP Oracle → serveurs MX destinataires (TCP 25)`

1. Le serveur Amethys génère le message et le place dans son outbox locale durable.
2. Il soumet le message au relais Oracle sur le réseau privé, de préférence SMTP submission avec STARTTLS (587) ou SMTPS (465), avec authentification dédiée.
3. Le relais Oracle transmet le message au serveur MX destinataire via SMTP sortant TCP 25.
4. Le relais retourne l'état de soumission ; l'outbox à domicile gère les reprises, délais et échecs définitifs.

Ne pas exposer un relais SMTP ouvert. Le relais doit accepter les soumissions uniquement depuis l'interface VPN et/ou une liste d'adresses autorisées, avec authentification, TLS, limites de débit et restrictions de destinataires si possible. Le port SMTP 25 entrant sur Internet n'est pas nécessaire pour ce scénario d'envoi sortant.

## 4. Réseau privé entre domicile et Oracle

Une option adaptée est un VPN WireGuard :
- la VM Oracle possède une interface WireGuard ;
- le serveur domestique initie le tunnel vers Oracle ;
- le pare-feu Oracle n'autorise sur le port UDP WireGuard que ce qui est nécessaire ;
- le relais SMTP écoute uniquement sur l'adresse VPN privée ;
- le serveur domestique soumet les e-mails au relais sur le VPN.

Cela ne nécessite pas d'ouverture de port sur la box si le pair domestique initie la connexion sortante. Protéger les clés WireGuard et les identifiants SMTP ; ne jamais les placer dans Git ou dans le launcher.

Un tunnel applicatif privé équivalent peut être retenu si sa gestion est plus simple, à condition de chiffrer et authentifier le transport.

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

## 7. Sécurité et exploitation du relais

- [ ] aucun relais SMTP ouvert ni soumission anonyme ;
- [ ] authentification forte entre le serveur domestique et le relais ;
- [ ] STARTTLS/SMTPS et VPN privé ;
- [ ] secrets stockés dans un gestionnaire ou fichiers protégés, permissions minimales ;
- [ ] limites par compte, destinataire et période ; protection anti-abus ;
- [ ] file d'attente persistante limitée, avec politique de rétention ;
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
- [ ] les parcours d'inscription, connexion, MFA et récupération fonctionnent depuis un PC externe.

### E-mail
- [ ] le serveur domestique crée un message de test dans son outbox ;
- [ ] la soumission authentifiée au relais Oracle fonctionne sur le VPN ;
- [ ] le relais peut joindre un MX distant sur TCP 25 après autorisation Oracle ;
- [ ] SPF, DKIM et DMARC passent les vérifications ;
- [ ] les erreurs temporaires sont reprises sans doublon et les erreurs définitives sont visibles ;
- [ ] les bounces et journaux ne divulguent pas de secrets ;
- [ ] un arrêt/redémarrage du relais ne perd pas les messages déjà acceptés dans sa file.

## 9. Critères de clôture

La VM Oracle est considérée opérationnelle uniquement comme relais SMTP lorsque le test complet serveur domestique → VPN → relais Oracle → MX distant réussit, avec authentification et vérifications SPF/DKIM/DMARC.

Le service Amethys principal reste hébergé à domicile. La connexion distante des launchers est un flux séparé, assuré par un tunnel HTTPS sortant depuis le domicile. Les deux flux doivent être testés indépendamment.
