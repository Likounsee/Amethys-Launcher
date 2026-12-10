# Identité plateformes, trophées et présence unifiés

> Spécification d'architecture cible. Elle ne signifie pas que les connecteurs Steam/Epic/Xbox ou la présence temps réel sont déjà implémentés.

## 1. Objectif

L'utilisateur possède un compte Amethys et consulte une représentation cohérente de ses jeux, trophées et de sa présence, quelle que soit la boutique utilisée pour obtenir ou lancer un jeu.

Amethys fournit une API canonique qui agrège et normalise les informations des fournisseurs. Le client desktop ne doit pas intégrer une logique différente par plateforme pour afficher le profil, les trophées ou la présence.

Exemple : un jeu installé via Steam apparaît une seule fois dans la bibliothèque Amethys. Ses succès Steam alimentent sa fiche de trophées Amethys avec leur provenance Steam. Les afficher dans Amethys ne prétend pas qu'ils ont été débloqués par Amethys et ne provoque aucune écriture vers Steam.

## 2. Principes non négociables

1. **Amethys est l'API unifiée, pas un usurpateur de plateforme.** Les données importées restent attribuées à leur source réelle.
2. **Une identité canonique par jeu.** Utiliser l'Amethys ID du catalogue maître. Ne jamais rapprocher des jeux sur le seul titre, l'image ou le nom de l'exécutable.
3. **Provenance conservée.** Chaque connexion, statut, session et trophée conserve le fournisseur, son identifiant externe et l'heure de dernière synchronisation.
4. **Pas de faux statut.** Un compte lié n'est pas nécessairement connecté. Une présence inconnue ne devient jamais « hors ligne » ou « en ligne » par supposition.
5. **Pas de scraping de secrets.** Ne jamais demander le mot de passe Steam/Epic/Xbox, copier des cookies ou contourner une authentification, un DRM ou une restriction d'API.
6. **Respect des permissions et des scopes.** N'utiliser que les APIs officielles, OAuth, SDK ou mécanismes de partenariat autorisés par le fournisseur. Si un accès n'est pas disponible, afficher une fonctionnalité indisponible plutôt que simuler des données.
7. **La bibliothèque locale reste utilisable hors ligne.** Les intégrations distantes sont facultatives et leur panne ne bloque pas le launcher.
8. **La confidentialité est appliquée côté serveur.** Les DTO de profil sont filtrés avant sérialisation ; les caches sont privés ou désactivés pour les données personnelles.

## 3. Architecture logique

```text
Steam / Epic / Xbox / GOG / autres
              |
      Connecteurs autorisés
      OAuth / SDK / API
              |
     Synchronisation + outbox
              |
     Normalisation / identité
              |
       Amethys Account API
       /        |          \
  Trophées   Présence    Activité
       \        |          /
       Profil Amethys unifié
              |
        Desktop / amis
```

Le backend reste un monolithe modulaire Rust au départ. Les connecteurs sont des adapters isolés derrière des contrats communs ; un fournisseur ne doit pas contaminer le modèle de domaine des autres.

Modules cibles :
- `platforms` : connexion, scopes, état, révocation et jetons chiffrés ;
- `catalog_identity` : résolution des identités externes vers l'Amethys ID ;
- `achievement_sync` : import, normalisation, déduplication et progression ;
- `presence` : états normalisés, sources, fraîcheur et agrégation ;
- `game_sessions` : sessions observées localement et sessions importées ;
- `profile_privacy` : filtrage par propriétaire, amis, public et préférences.

## 4. Identité d'un jeu

Clé canonique : `amethys_game_id` provenant du dépôt Amethys-Catalog.

Les correspondances externes sont des identifiants opaques :
- `platform_id` : `steam`, `epic`, `xbox`, `gog`, etc. ;
- `external_game_id` : App ID, Product ID ou identifiant propre au fournisseur ;
- `amethys_game_id` : identité du jeu dans Amethys.

Une installation Steam et une installation Epic du même jeu peuvent être reliées à une seule fiche Amethys si le catalogue confirme leur identité. Les éditions, remakes et DLC restent distincts lorsque le catalogue les distingue. Une correspondance incertaine doit rester non résolue et être corrigée par le catalogue, pas par une heuristique silencieuse.

## 5. Trophées : modèle unifié avec provenance

Séparer trois concepts :

- **Définition Amethys** : trophée canonique, éventuellement associé à une définition d'un ou plusieurs fournisseurs lorsque leur équivalence est vérifiée.
- **État du joueur** : verrouillé, débloqué, progression, date connue, dernière synchronisation.
- **Observation fournisseur** : identifiant externe, source, données normalisées minimales, date de lecture et état de synchronisation.

Chaque trophée importé conserve au minimum :
- `amethys_game_id` ;
- `platform_id` et `external_achievement_id` ;
- `amethys_achievement_id` lorsqu'une correspondance canonique existe ;
- titre/description snapshot et clé d'icône validée ;
- progression courante/cible si la plateforme l'expose ;
- état débloqué et date fournie par la source si disponible ;
- `source_updated_at`, `synced_at` et statut de fraîcheur.

### Règles d'affichage

- La page du jeu présente une seule liste unifiée de trophées Amethys.
- Les trophées importés portent une indication de provenance, par exemple « Débloqué sur Steam ».
- Les trophées natifs Amethys portent « Débloqué sur Amethys ».
- Deux succès ne sont fusionnés que si le catalogue ou une table de correspondance validée confirme qu'ils représentent le même succès. Même titre ou même icône ne suffit pas.
- Si deux plateformes ont des définitions différentes, elles restent deux entrées distinctes sous la même fiche de jeu.
- Un succès importé ne doit jamais être envoyé en écriture au fournisseur.
- Une synchronisation répétée est idempotente : même compte + fournisseur + jeu + identifiant de succès = même observation logique.
- Une donnée absente de l'API source ne doit pas être interprétée comme une révocation du succès.
- La progression inconnue reste inconnue ; ne pas inventer 0 %, 100 % ou une date.

Les trophées Amethys natifs sont attribués par des règles serveur versionnées et vérifiables. Un client ne peut pas s'octroyer lui-même un trophée en envoyant simplement un événement « achievement unlocked ».

## 6. Présence unifiée

Le backend stocke une observation de présence par compte et source, puis calcule un état Amethys agrégé.

États normalisés :
- `offline` : hors ligne confirmé par une source fraîche ;
- `online` : connecté sans activité particulière ;
- `away` : absent ;
- `busy` : occupé / ne pas déranger ;
- `in_game` : jeu actif identifié ;
- `invisible` : mode invisible confirmé par la source ;
- `unknown` : information non accessible, périmée ou non autorisée.

Une observation contient `source`, `state`, `amethys_game_id` facultatif, `external_game_id` facultatif, `observed_at`, `expires_at` et un niveau de confiance.

### Résolution multi-plateforme

- Un statut en jeu frais et autorisé est prioritaire pour décrire l'activité en cours.
- Si plusieurs plateformes signalent un jeu actif, afficher le jeu et les plateformes confirmées, sans choisir arbitrairement une seule source.
- Si aucune source ne signale un jeu actif, agréger les états online/away/busy/invisible selon une politique documentée et stable.
- Une observation expirée devient `unknown`, jamais une présence positive.
- Si une source est hors ligne mais qu'une autre est en ligne, le compte Amethys reste en ligne avec la source active indiquée.
- Les préférences Amethys (masquer la présence, apparaître hors ligne, partager le jeu en cours) s'appliquent avant la publication du statut aux amis.
- Ne pas exposer l'identifiant externe d'un compte de plateforme aux visiteurs du profil.

### Détection locale

Le client Amethys peut détecter les jeux qu'il lance ou observe localement. Il publie une session authentifiée, avec heartbeat et arrêt idempotent. Cette détection permet de connaître « en jeu via Amethys » même si le fournisseur ne propose aucune API de présence.

La détection locale ne permet pas de prétendre que l'utilisateur est connecté à Steam/Epic. Le statut de plateforme doit provenir d'une source autorisée distincte.

## 7. Synchronisation et résilience

- Synchronisation initiale à la connexion du fournisseur, puis synchronisations incrémentales selon les capacités et limites officielles.
- Respect des quotas, scopes, conditions d'utilisation et exigences de partenariat.
- Jobs idempotents, retries avec backoff, jitter et limites ; état d'erreur visible après échec durable.
- Enregistrer `last_attempt_at`, `last_success_at`, `next_sync_at`, `last_error_code` non sensible et `sync_cursor` lorsqu'autorisé.
- Les tokens de fournisseur sont chiffrés côté serveur avec une clé externe à PostgreSQL, jamais journalisés, jamais renvoyés au client.
- Révocation/déconnexion : arrêter les synchronisations, révoquer le token lorsque possible, supprimer le secret côté serveur et appliquer la politique de conservation/suppression annoncée.
- Les événements de synchronisation alimentent une outbox transactionnelle ; un événement répété ne crée pas de doublon.
- Les pannes de fournisseur ne doivent pas effacer les dernières données valides ; leur fraîcheur est affichée.

## 8. Confidentialité et profil social

Les préférences sont séparées :
- visibilité du profil ;
- partage de la bibliothèque ;
- partage des trophées ;
- partage du temps de jeu ;
- partage de la présence ;
- partage du jeu actuellement joué.

Valeurs de visibilité : `private`, `friends`, `public`, plus un booléen explicite de partage lorsque la catégorie peut être désactivée indépendamment.

Le propriétaire voit ses données. Les autres visiteurs passent par une politique d'autorisation serveur. Les amis acceptés ne voient que les catégories configurées. Les non-amis ne voient que les catégories explicitement publiques. Un blocage révoque immédiatement l'accès aux catégories réservées aux amis. Les réponses privées utilisent `Cache-Control: no-store` et ne contiennent jamais des champs masqués.

## 9. Contrat API cible

Les routes sont versionnées sous `/api/v1`. Les noms sont indicatifs et devront être harmonisés avec les routes existantes avant implémentation.

- `GET /account/platforms` : connexions de l'utilisateur courant, scopes non secrets et état de synchronisation.
- `POST /account/platforms/{platform}/connect` : démarrer un flux officiel OAuth/SDK.
- `DELETE /account/platforms/{platform}` : déconnecter et révoquer.
- `POST /account/platforms/{platform}/sync` : demander une synchronisation, sous rate limit.
- `GET /account/achievements` : trophées agrégés du propriétaire.
- `GET /profiles/{handle}/gaming` : jeux, trophées et activité filtrés par confidentialité.
- `GET /account/presence` : état agrégé du propriétaire et état par source, réservé au propriétaire.
- `PUT /account/presence/preferences` : préférences de présence.
- `POST /account/presence/heartbeat` : session locale observée par le client, authentifiée et idempotente.
- `GET /friends/presence` : présence des amis filtrée selon leurs préférences et la politique de visibilité.

Les callbacks OAuth doivent valider state/nonce, audience, issuer, expiration, scopes et protection CSRF. Les routes de synchronisation sont authentifiées, autorisées, limitées et idempotentes. Aucune route n'accepte un statut de plateforme arbitraire envoyé par le client.

## 10. Tests d'acceptation obligatoires

### Trophées
- Importer un jeu Steam et plusieurs succès ; vérifier la fiche unique et les identifiants source conservés.
- Répéter la synchronisation ; aucun doublon.
- Importer le même jeu depuis une seconde plateforme ; résoudre via Amethys ID sans fusionner les succès non équivalents.
- Vérifier progression inconnue, succès caché, date absente, pagination et rate limit.
- Révoquer la connexion ; aucun nouveau job fournisseur ne doit être lancé.
- Un client ne peut pas s'attribuer un trophée natif.

### Présence
- Compte lié mais hors ligne : ne pas afficher « en ligne ».
- Présence Steam fraîche + Epic absent : afficher en ligne sur Steam.
- Steam en jeu + Epic en ligne : afficher le jeu Steam et la plateforme source.
- Deux jeux actifs sur deux plateformes : état multi-source explicite, sans écrasement silencieux.
- Heartbeat local expiré : présence locale inconnue/expirée.
- Fournisseur inaccessible : conserver la dernière observation avec indicateur périmé, sans prétendre qu'elle est actuelle.
- Mode invisible / partage désactivé : ne pas exposer la présence aux amis.
- Blocage ou suppression d'amitié : révoquer immédiatement l'accès.

### Sécurité et exploitation
- Tests inter-comptes, scopes insuffisants, CSRF OAuth, rejeu callback, tokens expirés/révoqués, quotas et injection.
- Aucun token externe dans logs, réponses API, dumps de test ou analytics.
- Tests PostgreSQL réels, migrations depuis base vide et depuis la version précédente, retries/outbox et reprise après redémarrage.

## 11. Ordre d'implémentation recommandé

1. Stabiliser les contrats canoniques jeu/trophée/présence et les politiques de visibilité.
2. Implémenter les repositories et migrations nécessaires sans casser les tables existantes.
3. Construire un connecteur fournisseur derrière une interface commune, en commençant par Steam uniquement si les accès officiels requis sont disponibles.
4. Implémenter la synchronisation idempotente des succès et les tests PostgreSQL.
5. Ajouter la présence Steam seulement via une API/SDK autorisée ; ajouter simultanément la présence locale Amethys.
6. Brancher l'API desktop et le profil social.
7. Ajouter les autres plateformes une par une en réutilisant le même contrat, jamais en multipliant les modèles spécifiques dans l'interface.

## 12. État de réalisation

Déjà présent dans le dépôt :
- catalogue maître avec Amethys IDs et identités de boutiques ;
- tables de connexions de plateformes ;
- tables de temps de jeu et de succès ;
- API de sessions de jeu Amethys et agrégation de temps ;
- API de profil avec filtrage de visibilité et endpoint de profil gaming ajouté récemment.

Non démontré / restant :
- OAuth et stockage/rotation des tokens de fournisseurs ;
- connecteurs de synchronisation Steam/Epic/Xbox/GOG ;
- mapping complet des définitions de succès vers les trophées canoniques ;
- présence distante par fournisseur ;
- agrégateur de présence et préférences dédiées ;
- heartbeat de jeu automatique complet dans le desktop ;
- tests E2E multi-fournisseurs sur des comptes de test autorisés.
