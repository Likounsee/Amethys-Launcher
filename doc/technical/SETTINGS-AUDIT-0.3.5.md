# Audit des paramètres — 0.3.5

Date : 3 décembre 2026  
Sources : `apps/desktop/src/pages.rs`, `apps/desktop/src/app.rs` et leurs tests sur `main`.

## État actuel

La page Paramètres contient six catégories actives. Les réglages de langue, de devise et de pays de tarification ont été ajoutés depuis le premier audit ; l'ancien bilan à quatre catégories n'est plus à jour.

| Catégorie | Réglage | État observé |
|---|---|---|
| Général | Page au démarrage (Bibliothèque / Boutique) | Fonctionnel, persisté |
| Général | Fermer Amethys après le lancement d'un jeu | Fonctionnel, persisté |
| Apparence | Couleur d'accentuation personnalisée | Fonctionnel, persisté |
| Apparence | Palette de couleurs personnalisées (8 emplacements) | Fonctionnelle, persistée ; sous-contrôle de l'accentuation |
| Apparence | Réduction des animations | Fonctionnelle, persistée |
| Jeux & bibliothèque | Tri par défaut (nom / plateforme) | Fonctionnel, persisté dans `launcher-preferences-v1` |
| Jeux & bibliothèque | Confirmation avant retrait | Fonctionnelle, persistée |
| Notifications | Notifications non critiques du launcher | Fonctionnelles, persistées ; les erreurs restent visibles |
| Langue et devise | Langue de l'interface | Fonctionnelle, persistée |
| Langue et devise | Devise préférée pour les prix | Fonctionnelle, persistée ; aucune conversion de devise n'est inventée |
| Région des prix | Pays utilisé pour sélectionner les prix régionaux | Fonctionnel, persisté ; aucun prix régional n'est affiché sans observation vérifiée pour ce pays |

Cela représente dix réglages principaux et un sous-contrôle de palette.

## Persistance et validation

- `launcher-settings-v1` utilise le schéma 8.
- `launcher-preferences-v1` conserve séparément les préférences de bibliothèque.
- La langue est normalisée vers une locale prise en charge.
- La devise est validée contre les devises proposées par l'application.
- Le pays est validé contre la liste des régions de tarification prises en charge ; le défaut est `FR`.
- Les anciens paramètres restent lisibles et les valeurs invalides reviennent à des valeurs sûres.
- Les écritures sont atomiques.
- Si la sauvegarde échoue, l'état en mémoire est restauré depuis la dernière configuration durable.

Le test `desktop_settings_round_trip_and_reject_invalid_values` couvre le chargement par défaut, la sauvegarde/restauration de la langue, de la devise et du pays, ainsi que le rejet de valeurs et de schémas invalides et la lecture d'une configuration historique.

## Catégories qui restent masquées

Les catégories vides Boutique, Comptes, Sécurité et Stockage ne doivent pas revenir comme des pages de réglages fictives. Les capacités suivantes restent à faire et ne sont pas promises comme actives :

- Général : démarrage avec Windows/Linux ; réduction dans la zone de notification et comportement de fermeture.
- Apparence : thèmes clair/sombre/système, densité et taille du texte.
- Jeux : détection automatique planifiée, dossiers et exclusions de détection, arguments par jeu.
- Boutique : boutiques préférées, filtres de découverte et préférences de genres.
- Comptes : connexions officielles, révocation, sessions et permissions.
- Notifications : fin de scan/synchronisation, promotions suivies et mises à jour.
- Sécurité : export de diagnostics expurgés et proxy si toutes les requêtes Core le prennent en charge.
- Stockage : emplacement des caches, purge contrôlée et gestion de l'espace.

## Critères de validation 0.3.5

1. Vérifier les six catégories et les dix réglages principaux sur Windows et Linux.
2. Modifier langue, devise et pays, redémarrer l'application et vérifier leur persistance.
3. Vérifier que le pays sélectionné pilote le prix régional et que la devise n'est utilisée que lorsqu'une offre exacte existe.
4. Vérifier qu'un prix absent, périmé ou non vérifié n'est pas remplacé par une conversion ou une estimation.
5. Vérifier les valeurs invalides, les anciennes configurations et le comportement lors d'un échec d'écriture.
6. Conserver les catégories sans dépendances hors de la navigation.

## Conclusion

Le périmètre des paramètres de la 0.3.5 comprend désormais six catégories actives, dont les sélecteurs de langue, de devise et de région. La persistance et la validation de ces choix sont présentes dans le code. Il reste à effectuer la validation interactive Windows/Linux sur la version candidate. La release 0.3.5 reste par ailleurs bloquée par la synchronisation effective des prix régionaux avec le Launcher ; ce verrou est distinct du chantier des paramètres.
