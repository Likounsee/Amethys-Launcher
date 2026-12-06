# Intégration — passes 1 à 3 (non validées sur l'application complète)

Base : dépôt Likounsee/Amethys-Launcher cloné le 2026-12-06. Vérifié : `cargo clippy --lib --tests -- -D warnings` propre,
`cargo test --lib --no-default-features` : 103 tests OK. L'exécutable (feature `window`) n'a pas été lancé.

## Fichiers à remplacer
- desktop/gfx.rs     -> apps/desktop/src/gfx.rs
- desktop/pages.rs   -> apps/desktop/src/pages.rs
- desktop/locale.rs  -> apps/desktop/src/locale.rs
- languages/{en,es,de,it,pt}.json -> apps/desktop/languages/ (fr.json inchangé)

## Changements
- gfx.rs : Icon::Refresh redessinée ; Icon::Bell redessinée ; variantes User/Shield/Database supprimées (aucune référence).
- locale.rs : currency_display n'affiche plus un symbole hors police (ex. AED en arabe) ; le code ISO seul est affiché.
- pages.rs :
  - Paramètres : 3 catégories (Général, Apparence et langue, Jeux & bibliothèque), onglet « Mises à jour » supprimé,
    carte de mise à jour dans Général (fonction update_card), notifications déplacées dans Général.
  - Apparence : couleurs prédéfinies, sélecteur à coins carrés, hex + « Enregistrer », couleurs enregistrées.
    Les boutons H/S/V/R/G/B (Action::AdjustAccentComponent) ne sont plus affichés ; l'action reste gérée dans app.rs.
  - Menus Langue/Devise : listes flottantes (ne font plus grandir la page) ; la devise est une grille de 5 colonnes
    qui s'ouvre vers le haut quand elle dépasserait le bas de la fenêtre (settings_card reçoit la hauteur de fenêtre).
  - Sélecteur de couleur : plan et barre de teinte aux coins arrondis (round_corners).
  - Barre latérale : boîte « Core connecté » supprimée ; « Paramètres » collé en bas (y = hauteur - 68). Pied de page des Paramètres supprimé.
  - Cartes de bibliothèque : pastille du numéro catalogue (#…) supprimée.
- Traductions : nouvelles clés en 5 langues (descriptions de catégories, « Apparence et langue », « MISES À JOUR »,
  « COULEURS PRÉDÉFINIES », « COULEUR PERSONNALISÉE »). Une clé de description antérieure a été remplacée.

## Contraintes
- Aucune modification de app.rs ; API publique de pages.rs inchangée (SettingsView, SidebarInfo, Action).
- La hit region d'un menu déroulant ouvert est enregistrée en dernier (GhostEngine : le dernier widget est au-dessus).
