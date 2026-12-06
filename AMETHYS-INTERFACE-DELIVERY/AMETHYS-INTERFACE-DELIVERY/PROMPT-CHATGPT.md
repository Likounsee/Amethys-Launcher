Tu es chargé d'intégrer des modifications d'interface dans le dépôt GitHub Likounsee/Amethys-Launcher (application desktop Rust rendue par GhostEngine 2D V1, dossier apps/desktop). Je te fournis un dossier AMETHYS-INTERFACE-DELIVERY avec les fichiers déjà modifiés et un fichier changes.patch (diff par rapport à la branche principale clonée le 2026-12-06). Lis d'abord INTEGRATION.md.

Mission :
1. Crée une branche (ex. ui/settings-refresh) depuis la branche principale à jour.
2. Applique les changements : soit `git apply changes.patch`, soit copie les fichiers :
   - desktop/pages.rs  -> apps/desktop/src/pages.rs
   - desktop/gfx.rs    -> apps/desktop/src/gfx.rs
   - desktop/locale.rs -> apps/desktop/src/locale.rs
   - languages/{en,es,de,it,pt}.json -> apps/desktop/languages/
   Si la branche principale a divergé depuis, fusionne à la main en conservant mes changements et ceux de la branche.
3. Ne change pas l'architecture : pas d'egui, pas de second moteur de rendu, pas de modification de app.rs sauf si le build l'exige. Les textes visibles passent par translate() avec des clés françaises ; fr.json reste vide.
4. Vérifie : `cargo clippy --locked --manifest-path apps/desktop/Cargo.toml --all-targets -- -D warnings` puis `cargo test --locked --manifest-path apps/desktop/Cargo.toml --all-targets`. Corrige uniquement ce qui est lié à ces changements. Précision : ces vérifications n'ont été faites que sur la bibliothèque (`--lib`, 103 tests OK) ; l'exécutable complet n'a pas été lancé.
5. Lance l'application et contrôle à la main : Paramètres (3 catégories, carte de mise à jour dans Général, menus Langue/Devise flottants, sélecteur de couleur), barre latérale (Paramètres en bas, plus de boîte « Core connecté »), cartes de la bibliothèque (plus de numéro #… sur les cartes), icônes Actualiser et cloche.
6. Si tout est bon, commit en français, pousse la branche et ouvre une Pull Request décrivant les changements ; n'écris pas de fausses affirmations de test.

Résumé des changements :
- Paramètres : onglet « Mises à jour » supprimé, 3 catégories (Général, Apparence et langue, Jeux & bibliothèque), carte de mise à jour refaite dans Général, notifications dans Général.
- Page Apparence : couleurs prédéfinies, plan de couleur et barre de teinte à coins arrondis, champ hex + « Enregistrer », couleurs enregistrées ; boutons H/S/V/R/G/B retirés (l'action AdjustAccentComponent reste dans app.rs).
- Menus Langue et Devise : listes flottantes ; devise en grille, ouverte vers le haut si elle dépasse le bas de la fenêtre.
- Devise : le code ISO seul est affiché si le symbole n'est pas dessinable par la police (ex. AED).
- Barre latérale : « Paramètres » collé en bas, boîte « Core connecté » supprimée. Pied de page des Paramètres supprimé.
- Bibliothèque : pastille du numéro catalogue supprimée sur les cartes.
- Icônes : Refresh et Bell redessinées ; User, Shield et Database supprimées (inutilisées).
- Traductions en, es, de, it, pt pour les nouvelles clés.
