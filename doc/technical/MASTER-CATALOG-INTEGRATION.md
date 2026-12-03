# Intégration du catalogue maître dans Amethys Core

## Architecture

Le crate `amethys-catalog` expose maintenant `remote::CatalogProvider`, un contrat de fournisseur basé sur une URL HTTPS. `StaticCatalogProvider` est l'adaptateur de fichiers statiques ; son alias initial `GitHubPagesCatalogProvider` conserve le point d'entrée GitHub Pages sans l'imposer aux consommateurs.

Le client `RemoteCatalogClient` :
- télécharge et valide le manifeste courant (manifest schema 3, catalogue schema jusqu'à 4) ;
- télécharge uniquement l'index compact Zstandard ;
- vérifie taille et SHA-256 avant décompression ;
- borne les tailles compressées et décompressées ;
- valide les IDs uniques et triés ;
- met en cache l'index JSON pour la recherche hors ligne ;
- télécharge les fragments de détails à la demande et les met en cache par bucket et checksum.

Le client ne télécharge jamais la base SQLite temporaire du pipeline. Le cache catalogue est distinct des tables de bibliothèque locale et ne crée aucune preuve de possession ou de licence. Les détails n'exigent pas d'identifiant IGDB : celui-ci est une provenance optionnelle, jamais une clé canonique. Les fiches exposent aussi `source_ids`, une liste générique de couples espace de noms / identifiant externe (IGDB, boutiques ou futurs fournisseurs autorisés). Le manifeste compte ces identités séparément des identités de boutique. Les jeux sans offre de boutique restent valides dans le catalogue maître.

Les fiches détaillées peuvent fournir le titre, le résumé, les genres, le développeur, l'éditeur, la date de sortie, les références de médias et les identités externes. Développeur et éditeur sont facultatifs : leur absence dans la source reste une absence, jamais une valeur inventée.

Le schéma catalogue 4 ajoute les crédits développeur/éditeur de façon additive. Le client accepte les versions catalogue 1 à 4 ; les champs développeur/éditeur sont facultatifs et les anciennes fiches restent désérialisables. Les versions futures non prises en charge sont refusées explicitement afin d'éviter une interprétation silencieusement incorrecte du contrat.

Les prix régionaux vérifiés sont distribués dans un sidecar immuable optionnel `regional-prices-index.json.zst`, référencé par `regional_prices_index` dans le manifeste. Le search index principal conserve son format historique à six champs, afin que les anciennes versions du Launcher continuent à fonctionner et ignorent ce champ de manifeste supplémentaire. Le nouveau Core télécharge et vérifie le sidecar, valide l'association exacte boutique/ID/URL, puis fusionne les prix dans le cache de recherche. Le Core transmet ensuite ces prix par IPC ; la grille Boutique et le héros utilisent le pays/devise sélectionnés. Les prix de plus de 48 heures ou futurs sont retirés des résultats visibles à chaque lecture, y compris hors ligne.

## IPC et CLI

Le Core expose :
- `SyncMasterCatalog` : synchronise le manifeste et l'index ;
- `SearchMasterCatalog` : recherche dans l'index local déjà synchronisé.
- `GetMasterCatalogGame` : récupère la fiche complète d'un jeu par son ID Amethys et ne télécharge que le shard concerné.

Commandes :
```sh
amethysctl catalog sync
amethysctl catalog search "hollow knight"
amethysctl catalog show 12345
amethysctl catalog promotions
amethysctl catalog promotions 100
```

La commande `catalog promotions` utilise le même filtre de fraîcheur que le Store : les offres doivent être dans leur période de validité et leur vérification doit dater de 48 heures au maximum. La limite facultative accepte une valeur de 1 à 500. Chaque résultat CLI affiche la boutique, les deux prix dans leur devise d'origine, la date de fin, la date de vérification et l'URL source officielle. Aucun taux de change ni prix absent n'est déduit.

La recherche est hors ligne. La première synchronisation nécessite une connexion HTTPS. Le cache est conservé dans `<AMETHYS_DATA_DIR>/catalog-cache` ou dans le dossier de données Amethys standard.

## Configuration

L'URL par défaut est :

`https://likounsee.github.io/Amethys-Catalog/`

Pour tester un autre hébergement statique compatible, définir `AMETHYS_CATALOG_URL` dans l'environnement du processus Core. L'URL doit être HTTPS et le serveur doit publier le même contrat de manifeste et de fichiers. Aucun identifiant GitHub ou secret IGDB n'est nécessaire côté client.

## Diagnostic de compatibilité du Core

Le manifeste actuellement publié utilise le schéma de manifeste 3 et le schéma catalogue 6. Le client Rust doit accepter ces versions explicitement ; une réponse « unsupported catalogue manifest/schema version » indique généralement qu'un ancien processus `amethys-agent` est encore actif ou qu'un ancien exécutable Core a été réutilisé.

En développement, le Launcher reconstruit désormais `amethys-agent` depuis le workspace racine avant de le démarrer, plutôt que de préférer un exécutable éventuellement copié dans le répertoire de build desktop. Si un ancien Core est déjà actif, il doit être arrêté une fois avant le prochain lancement afin que le nouveau processus puisse prendre le relais. Ne supprimez pas la base de bibliothèque locale pour résoudre ce problème : le cache du catalogue et les données de jeux sont distincts.

Sous PowerShell, après avoir fermé le Launcher, arrêter uniquement le processus Core Amethys restant si nécessaire :

```powershell
Get-Process amethys-agent -ErrorAction SilentlyContinue | Stop-Process
cargo build --release --package amethys-agent
cargo run --release --manifest-path apps/desktop/Cargo.toml --bin amethys-launcher
```

## Enrichissement de la bibliothèque locale

La synchronisation des métadonnées locales s'exécute en arrière-plan au démarrage, puis périodiquement et après les imports/détections concernés.

- Si un identifiant externe de plateforme est présent, le Core ne lie le jeu qu'après vérification exacte de cet identifiant dans la fiche détaillée. Il enregistre alors l'identité catalogue et les métadonnées disponibles (genres, développeur, éditeur, date de sortie et résumé).
- Sans identifiant externe, le Core peut enrichir les genres uniquement si le titre normalisé correspond exactement à une seule entrée du catalogue et si la fiche confirme encore ce titre. Cette voie ne crée ni lien canonique ni identité de boutique.
- Les genres déjà renseignés localement sont préservés ; une correspondance ambiguë, approximative ou indisponible est ignorée.
- Les jaquettes ne sont pas utilisées comme signal de recommandation et ne font pas partie de cette attribution de genres.

Les genres des jeux locaux sont transmis au profil « Pour vous ». Le moteur fusionne les signaux locaux et catalogue sans compter deux fois un même jeu, puis exclut les jeux déjà possédés des résultats.

## Limites actuelles

- Les parcours automatisés de validation et de packaging Windows/Linux sont exécutés par GitHub Actions ; une validation manuelle sur des machines physiques et avec plusieurs bibliothèques de launchers reste nécessaire avant publication.
- La correspondance par titre enrichit uniquement les genres : elle ne prouve ni l'identité d'une boutique ni la possession d'une licence.
- Une entrée du catalogue n'implique ni achat, ni propriété, ni installation, ni autorisation de téléchargement. L'absence d'offre connue ne supprime pas la fiche du catalogue.
