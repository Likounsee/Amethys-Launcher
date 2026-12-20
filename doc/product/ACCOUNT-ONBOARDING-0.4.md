# Amethys 0.4 — inscription, identifiants et authentification native

**Statut :** spécification produit et sécurité en cours d'implémentation. Ce document ne signifie pas que les parcours décrits sont déjà livrés.

## 1. Parcours d'inscription cible

L'inscription est une suite d'écrans courts. L'adresse e-mail est saisie en premier, puis le mot de passe et sa confirmation, puis l'identité publique, puis les informations personnelles.

1. **E-mail** : une adresse obligatoire. Le serveur normalise l'adresse et répond sans révéler si elle appartient déjà à un compte.
2. **Mot de passe** : deux champs (mot de passe et confirmation). La progression est bloquée tant que les valeurs diffèrent.
3. **Identité publique** : pseudo affiché et identifiant de compte sur le même écran.
   - Le pseudo affiché n'est pas unique.
   - L'identifiant est unique, normalisé et réservé atomiquement côté serveur.
   - À la première saisie du pseudo, l'identifiant est prérempli à partir de celui-ci, mais l'utilisateur peut le modifier.
   - La disponibilité est vérifiée côté serveur. Les suggestions sont uniquement des propositions ; chaque proposition doit être revalidée côté serveur avant réservation.
   - L'identifiant peut être changé, mais avec une période de refroidissement et une limite de fréquence définies côté serveur. Une contrainte d'unicité en base reste obligatoire.
4. **Informations personnelles** : prénom, nom et tranche d'âge. Ne collecter que les informations nécessaires et expliquer pourquoi elles sont demandées.

Chaque étape conserve temporairement son état dans le processus du launcher. Les secrets ne sont pas écrits dans les préférences, les journaux ou les fichiers de diagnostic. Les mots de passe et codes doivent être effacés de la mémoire dès qu'ils ne sont plus nécessaires.

## 2. Politique de mot de passe

La validation est faite dans l'interface pour donner un retour immédiat, puis obligatoirement répétée par le serveur avant le hachage ou l'enregistrement.

Règles :
- 8 caractères minimum ;
- au moins une majuscule ;
- au moins une minuscule ;
- au moins un chiffre ;
- au moins un caractère spécial (la simple présence d'un espace ne suffit pas) ;
- limite maximale et limite en octets conservées côté serveur pour éviter les entrées démesurées.

Le mot de passe est stocké uniquement sous forme de hachage Argon2id avec sel aléatoire. Aucun chiffrement réversible ni stockage en clair.

## 3. Identifiants

Les deux valeurs ne doivent pas être confondues dans le modèle de données :
- `display_name` : valeur publique non unique ;
- `account_handle` : identifiant public unique, sans le caractère `@` en base ; l'interface l'affiche sous la forme `@identifiant`.

La réservation et le changement de handle doivent être transactionnels. Les contrôles de disponibilité ne remplacent jamais la contrainte UNIQUE PostgreSQL. Les suggestions doivent être déterministes, limitées en nombre et ne jamais divulguer les adresses e-mail ou autres données privées.

## 4. Authentification native Windows et Linux

La cible initiale est Windows et Linux. macOS, Android et iOS ne font pas partie de cette livraison.

- Windows : intégrer l'API native Windows WebAuthn afin de permettre l'utilisation des authentificateurs de plateforme compatibles (notamment Windows Hello) et des clés FIDO2.
- Linux : étudier une intégration FIDO2 native (libfido2 et/ou une bibliothèque Rust maintenue), en distinguant clairement les authentificateurs USB/NFC/BLE réellement disponibles des mécanismes de déverrouillage de session Linux.
- Le serveur conserve les clés publiques et les métadonnées nécessaires à la vérification, jamais la clé privée du passkey.
- Les défis sont aléatoires, à usage unique, à durée courte, liés à la session et consommés atomiquement.
- Vérifier strictement RP ID, origine, type de cérémonie, signature, présence et vérification utilisateur, compteur lorsque pertinent et correspondance du compte.
- Ne pas afficher l'URL technique du service dans l'interface. La masquer ne constitue pas un contrôle de sécurité.
- Le service ne doit pas être directement exposé sur le réseau public sans protections : listener privé derrière un ingress contrôlé, TLS, pare-feu, WAF/rate limits distribués, limites de corps, journaux expurgés et supervision. Si l'accès doit être strictement privé, les clients distants auront besoin d'un réseau privé/VPN ; un domaine DNS non publié ou « caché » n'est pas un mécanisme d'authentification.

Le mot de passe reste un moyen de secours pendant la transition. Après une connexion réussie par mot de passe, proposer l'enregistrement d'un passkey. La récupération de compte doit être conçue avant de rendre le passkey obligatoire : appareil de secours, codes de récupération ou procédure de récupération vérifiée, avec notifications et révocation des anciennes sessions.

## 5. Connexion

Le parcours cible commence par l'adresse e-mail. Le serveur renvoie une réponse générique et une indication d'options disponibles sans divulguer l'existence d'un compte à un tiers. Si un passkey est disponible, le client lance la cérémonie native. Le mot de passe est proposé en solution alternative. Aucun code e-mail ne doit être exigé à chaque connexion.

## 6. Comptes parent/enfant — périmètre 0.4

Le rattachement familial nécessite une validation d'âge adaptée au marché, une authentification du parent, un consentement explicite et une preuve vérifiable du lien. Le rattachement ne doit jamais être automatique sur la seule déclaration de l'enfant. Les politiques de temps d'écran et les restrictions doivent être appliquées côté serveur, pas seulement masquées dans l'interface.

Les données d'âge doivent être minimisées : préférer une tranche d'âge ou un état de majorité lorsque la date de naissance exacte n'est pas nécessaire. Les règles légales et le parcours de consentement devront être revus avant activation en production.

## 7. Critères d'acceptation

- La politique de mot de passe est identique côté client et serveur ; les tests serveur couvrent chaque règle et leurs combinaisons.
- Le pseudo affiché accepte les doublons ; deux comptes ne peuvent jamais réserver le même handle.
- Les suggestions de handle sont revalidées au moment de la réservation.
- Les demandes d'authentification sont chiffrées en transit et protégées contre le rejeu ; aucun secret privé n'est retourné au client.
- Les tests négatifs couvrent les défis expirés/rejoués, les signatures invalides, les origines/RP ID incorrects et les comptes croisés.
- La matrice de validation inclut des essais réels Windows Hello et Linux avec les authentificateurs effectivement supportés. Ne pas annoncer une compatibilité non testée.
- Les parcours mineur/parent sont testés avec consentement, refus, révocation et perte d'accès.
- Les tests Windows et Linux, le lint et l'ensemble des suites existantes doivent passer avant de déclarer la fonctionnalité terminée.

## 8. Référence de performance

Le nouveau launcher Epic Games est une référence d'expérience utilisateur à mesurer (temps de démarrage à froid/chaud, fluidité, mémoire, CPU au repos et latence de navigation). Ne pas attribuer une technologie ou un résultat à Epic sans mesure ou confirmation publique. Amethys doit établir ses propres benchmarks reproductibles avant/après chaque optimisation.
