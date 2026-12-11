# Amethys — comptes et profil alignés sur le serveur

Ce correctif adapte l'interface du launcher aux routes réelles de `apps/account-server`.
Il ne touche que `apps/desktop/src/` (4 fichiers) et ne change ni le serveur ni `account_client.rs`.
Vérifié : `cargo check --lib` et `cargo clippy --lib` sans avertissement, et les 163 tests unitaires de la bibliothèque passent. L'interface a été dessinée hors écran pour contrôle visuel, mais pas utilisée dans une vraie fenêtre.

## Appliquer

    git apply --check amethys-comptes-profil.patch
    git apply amethys-comptes-profil.patch

Ou copier les fichiers du dossier `files/` à la racine du dépôt (ils remplacent les originaux).

## Le compte n'est plus dans les Paramètres

- La catégorie « Compte et sécurité » est **supprimée** des Paramètres (il reste Général, Apparence et langue, Jeux & bibliothèque).
- Le compte s'ouvre dans une **fenêtre plein écran** (`Page::Account`, sans barre latérale, bouton « Fermer » et touche Échap), comme la fenêtre de connexion du démarrage. Elle s'ouvre depuis le menu du compte (« Se connecter », « Créer un compte », « Mon compte »), depuis la fenêtre de connexion au démarrage et depuis « Modifier le profil ».
- La carte de la fenêtre **s'adapte à son contenu** (mesurée avant le dessin) et se centre dans la fenêtre, avec des coins arrondis plus marqués ; sa largeur dépend de l'étape (500 px, 560 px pour les codes de secours). Seule la vue « connecté », plus longue, démarre en haut et défile.

## Bouton de compte

L'ancienne pastille ronde fixée en haut à droite, qui recouvrait les en-têtes de la bibliothèque, de la boutique et des paramètres, est **supprimée**. Le compte est maintenant un bouton de la barre latérale, juste au-dessus de « Paramètres » : avatar (initiales) + nom + @pseudo, ou « Se connecter » quand on n'est pas connecté. Le menu s'ouvre au-dessus du bouton. Dans la barre réduite, seul l'avatar apparaît ; dans une fenêtre très basse, un petit avatar passe à côté du logo.
- Une fois connecté, cette même fenêtre contient la gestion du compte existante (sessions, mot de passe, profil, amis), pour ne rien perdre.

## Parcours de compte

Inscription : e-mail + mot de passe → lien reçu par e-mail → QR code → code à 6 chiffres → connexion → **codes de secours** → pseudo.

- **Codes de secours (nouveau)** : à la première connexion qui suit l'activation, le launcher appelle `POST /auth/mfa/recovery-codes` et affiche les codes une seule fois (copier, puis « J'ai sauvegardé mes codes »).
- **Connexion par code de secours (nouveau)** : le bouton « Utiliser un code de secours » apparaît seulement si le serveur renvoie `recovery_challenge`.
- **Mot de passe oublié (nouveau)** : lien sur l'écran de connexion → envoi du lien → collage du lien ou du jeton + nouveau mot de passe de 12 à 128 caractères.

## Profil

- **Ton profil** : temps de jeu, jeux joués et succès viennent de `GET /profiles/{pseudo}/gaming`, chargé après la connexion et à chaque ouverture. Activité récente, succès récents et amis s'affichent. Les mentions « (bientôt) » sont supprimées.
- **Profil d'un autre compte (nouveau, `Page::ProfileOther`)** : ouvert en cliquant un ami, ou depuis la fenêtre de compte → « Voir son profil » (pseudo saisi dans le champ d'ajout d'ami).
  - Visible : nom, @pseudo, bio, statistiques, activité et succès, « Ajouter en ami » ou « Retirer l'ami ».
  - Activité non partagée : « Activité de jeu non partagée ».
  - Non visible : le @pseudo saisi, « Profil indisponible » et « Envoyer une demande d'ami ». Le serveur ne distingue pas privé, réservé aux amis et inexistant ; l'écran non plus.
- **Absents volontairement**, car aucune route ne les fournit : liste d'amis, messages, présence en ligne, jeux possédés d'un autre compte.

## Fichiers modifiés

- `gfx.rs` : `Page::Account`, `Page::ProfileOther` et les nouvelles actions.
- `pages.rs` : catégorie « Compte » retirée des Paramètres, bouton de compte dans la barre latérale, `account_page` (fenêtre plein écran, carte mesurée et centrée), quatre écrans de compte, lien « Mot de passe oublié ? », bouton « Voir son profil », test mis à jour (3 catégories).
- `pages/account_ui.rs` : avatar rond, menu ancré à la barre latérale, statistiques et listes réelles, page du profil d'un autre compte, entrée de menu « Mon compte ».
- `app.rs` : ouverture/fermeture de la fenêtre de compte, suppression de l'ancienne pastille, nouvelles tâches de compte, état et clavier.

## À vérifier à la main

- Le format d'affichage des codes de secours (10 codes de 26 caractères, affichés tels que reçus).
- La fenêtre de compte connecté (sessions, amis) est longue : elle défile avec la page, à tester dans une vraie fenêtre.
