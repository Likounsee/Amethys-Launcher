# Amethys Launcher — badge de compte, pop-up de connexion, profil

Testé sur la branche main (commit 6e920ab). Compile et les 163 tests du launcher passent
(`cargo check --all-targets` et `cargo test --lib`, avec `--ignore-rust-version` car mon
environnement a rustc 1.97 alors que le projet demande 1.100).

## Appliquer
Depuis la racine du dépôt : `git apply amethys-account-ui.patch`
Ou copier le contenu de `files/` par-dessus le dépôt (mêmes chemins).

| Fichier | Rôle |
|---|---|
| `apps/desktop/src/pages/account_ui.rs` (nouveau) | badge rond, menu déroulant, pop-up de connexion, page Profil |
| `apps/desktop/src/pages.rs` | déclare le module, ajoute `Active::Account` |
| `apps/desktop/src/gfx.rs` | `Page::Profile`, 8 nouvelles `Action`, `fb_box_blur` (vrai flou) |
| `apps/desktop/src/app.rs` | état, actions, peinture, snooze persisté (réglages schema 10), Échap, overlay du badge |

## Ce qui est déjà branché (code réel, pas de fausses données)
- Badge fixe en haut à droite, masqué sur la page Profil (dessiné à chaque frame par-dessus la page, ne défile pas). Initiales du compte, silhouette si déconnecté.
- Menu : Mon profil, Compte et sécurité (ouvre Paramètres > Compte), Se déconnecter (`Action::AccountLogout` existant). Déconnecté : Se connecter, Créer un compte.
- Pop-up au démarrage, centré sur toute la fenêtre, après la restauration de session (`AccountTaskResult::Restored`), seulement si pas de session et pause expirée. Fond réellement flouté. Case + sélecteur 7 / 14 / 30 jours / Toujours, enregistrés dans `login_prompt_snooze_until` (fichier de réglages, schema 10). Échap = « Plus tard ».
- Page Profil : nom, @pseudo, bio (`SocialProfile`), nombre de jeux de la bibliothèque, amis réels (`account_friends`). « Modifier le profil » renvoie vers Paramètres > Compte (où sont déjà l'envoi d'avatar et de bannière).
- Les boutons Se connecter / Créer un compte ouvrent les écrans existants (`AccountStage::Login` / `Register`) dans Paramètres > Compte. Les étapes e-mail, TOTP, codes de secours y sont déjà gérées.

## À faire côté launcher pour brancher le reste
1. Avatar et bannière : afficher les images. Le serveur sert `GET /api/v1/profiles/{handle}/assets/{kind}` ; il manque une fonction cliente qui télécharge, décode (feature `image-decoding` déjà activée) et met en cache. Aujourd'hui avatar = initiales, bannière = dégradé.
2. Trophées et temps de jeu : le serveur a `GET /api/v1/profiles/{handle}/gaming` (activité + succès, filtré par confidentialité) et `GET /api/v1/account/game-activity`. Le client n'a pas encore de méthode pour les appeler. Ajouter dans `account_client.rs`, puis remplacer les deux cartes « (bientôt) » de `account_ui::profile`.
3. Vérifier que le launcher envoie bien les sessions de jeu (`POST /api/v1/account/game-activity/sessions`) quand un jeu se lance, sinon il n'y aura rien à afficher.
4. Profil d'un autre compte : ajouter `Page::ProfileOf(handle)`. Routes déjà prêtes : `GET /profiles/{handle}` (401 si privé / non-ami), `/gaming`, demande d'ami `POST /account/friends/{handle}`, retirer `DELETE` du même chemin.
5. Écrans de connexion dans le pop-up lui-même (au lieu de renvoyer vers Paramètres) : réutiliser `account_input` / `account_button` de `pages.rs` et les `AccountStage` existants.
6. Passkeys : le serveur (`/auth/mfa/webauthn/*`) et le client (`passkey_available`) existent, aucun écran n'est dessiné.

## À faire côté serveur (account-server)
- Liste d'amis publique par pseudo (`GET /profiles/{handle}/friends`), filtrée par `profile_visibility`, sur le modèle de `get_public_social_profile` (http.rs).
- Jeux possédés d'un compte : la bibliothèque est locale, rien n'est synchronisé. Choisir entre synchroniser une liste (nouvelle table + `PUT /account/library`, `GET /profiles/{handle}/library`) ou utiliser `game_activity` comme équivalent de « joué ».
- Présence en ligne : `show_presence` existe comme réglage, vérifier qu'une source d'état en ligne existe avant d'afficher le point vert.
- Message entre amis : aucune route trouvée.

## Limites de ce que j'ai vérifié
- J'ai compilé, lancé les tests et contrôlé le dessin par captures d'image (profil, menu, pop-up). Je n'ai pas ouvert la vraie fenêtre : le badge fixe superposé au scroll, la priorité des clics quand le menu est ouvert et le flou à la taille réelle restent à essayer à la main (`cargo run` sous Windows).
- La page Profil est volontairement sobre : les stats Trophées et Temps de jeu affichent « — » tant que le client ne lit pas ces routes.

## Contenu du zip
- `amethys-account-ui.patch` et `files/` : le code (deux façons d'appliquer la même chose)
- `maquettes/connexion-inscription.html` : les 12 étapes connexion, inscription, A2F, mot de passe oublié (ouvrir dans un navigateur)
- `maquettes/projet-claude-design/` : le projet des maquettes (bibliothèque, profils, pop-up), à servir avec `python3 -m http.server`
- `captures/` : rendus réels du code Rust (profil + menu, pop-up flouté)
