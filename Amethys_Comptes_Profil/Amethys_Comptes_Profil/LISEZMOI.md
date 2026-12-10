# Amethys — comptes et profil alignés sur le serveur

Ce correctif adapte l'interface du launcher aux routes réelles de `apps/account-server`.
Il ne touche que `apps/desktop/src/` (4 fichiers) et ne change ni le serveur ni `account_client.rs`.
Vérifié : `cargo check --lib` passe. Les tests n'ont pas pu être lancés (OpenSSL absent de l'environnement de travail) et l'interface n'a pas été exécutée à l'écran.

## Appliquer

    git apply --check amethys-comptes-profil.patch
    git apply amethys-comptes-profil.patch

Ou copier les fichiers du dossier `files/` à la racine du dépôt (ils remplacent les originaux).

## Parcours de compte

Inscription : e-mail + mot de passe → lien reçu par e-mail → QR code → code à 6 chiffres → connexion → **codes de secours** → pseudo.

- **Codes de secours (nouveau)** : à la première connexion qui suit l'activation, le launcher appelle `POST /auth/mfa/recovery-codes` et affiche les codes une seule fois (copier, puis « J'ai sauvegardé mes codes »). Si l'appel échoue, un message l'indique et la connexion continue.
- **Connexion par code de secours (nouveau)** : sur l'écran du code à 6 chiffres, le bouton « Utiliser un code de secours » apparaît seulement si le serveur renvoie `recovery_challenge`. Il appelle `POST /auth/mfa/recovery/verify`.
- **Mot de passe oublié (nouveau)** : lien sur l'écran de connexion → envoi du lien (`/accounts/password/reset/request`) → collage du lien ou du jeton + nouveau mot de passe de 12 à 128 caractères (`/accounts/password/reset/confirm`).

## Profil

- **Ton profil** : temps de jeu, jeux joués avec Amethys et succès débloqués viennent de `GET /profiles/{pseudo}/gaming`, chargé après la connexion et à chaque ouverture de la page. Activité récente, succès récents et amis s'affichent. Avant le chargement, les chiffres restent « — ». Les mentions « (bientôt) » sont supprimées.
- **Profil d'un autre compte (nouveau, `Page::ProfileOther`)** : ouvert en cliquant un ami, ou depuis Paramètres → Compte → « Voir son profil » (pseudo saisi dans le champ d'ajout d'ami).
  - Visible : nom, @pseudo, bio, statistiques, activité et succès, boutons « Ajouter en ami » ou « Retirer l'ami ».
  - Activité non partagée (le serveur répond 404 sur `/gaming`) : message « Activité de jeu non partagée ».
  - Non visible (le serveur répond 401, sans nom ni avatar) : le @pseudo saisi, « Profil indisponible » et « Envoyer une demande d'ami ». Le serveur ne distingue pas privé, réservé aux amis et inexistant ; l'écran non plus.
- **Absents volontairement**, car aucune route ne les fournit : liste d'amis ou amis en commun d'un autre compte, messages, présence en ligne, jeux possédés d'un autre compte.

## Fichiers modifiés

- `gfx.rs` : `Page::ProfileOther` et 12 nouvelles actions.
- `pages.rs` : quatre écrans de compte (`LoginRecovery`, `RecoveryCodes`, `ForgotPassword`, `ResetPassword`), lien « Mot de passe oublié ? », bouton « Voir son profil ».
- `pages/account_ui.rs` : statistiques et listes réelles, page du profil d'un autre compte.
- `app.rs` : nouvelles tâches de compte (codes de secours, réinitialisation, profil public, activité), état et gestion du clavier.

## À vérifier à la main

- Le format d'affichage des codes de secours : le serveur en génère 10 de 26 caractères, ils sont affichés tels que reçus sur deux colonnes.
- Après la confirmation TOTP, le launcher revient à l'écran de connexion (comportement existant) ; les codes de secours s'affichent après cette première connexion.
- La hauteur des cartes de Paramètres → Compte (+60 px à la connexion, 1050 px une fois connecté) est estimée, pas mesurée à l'écran.
