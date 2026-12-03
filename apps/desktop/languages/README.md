# Langues d'Amethys

Les traductions et les régions disponibles sont configurées dans ces fichiers JSON. Elles ne sont pas codées dans Rust.

## Fichiers

- `locales.json` : langues/régions et règles de formatage de l'interface. Sa devise sert de valeur par défaut et à migrer les anciennes préférences.
- `currencies.json` : choix de devise indépendants, codes ISO-4217, noms et symboles d'affichage.
- `fr.json`, `en.json`, `es.json`, `de.json`, `it.json`, `pt.json` : traductions de l'interface.

## Modifier une traduction

Chaque fichier de langue contient un objet `translations`. La clé doit correspondre exactement au texte source français utilisé par l'interface.

```json
{
  "schema": 1,
  "language": "en",
  "translations": {
    "Bibliothèque": "Library",
    "Paramètres": "Settings"
  }
}
```

Ajoute ou modifie une entrée sans changer sa clé source. Une clé absente ou une valeur invalide retombe sur le texte source français. Les noms de jeux, de plateformes, les chemins et les métadonnées fournies par les boutiques ne sont pas traduits automatiquement.

## Ajouter une langue ou une région

1. Crée un fichier `<code>.json` dans ce dossier, par exemple `nl.json`, avec `schema: 1`, `language: "nl"` et son objet `translations`.
2. Ajoute une entrée dans `locales.json` avec un tag BCP-47, un libellé, une devise ISO-4217 et les règles de formatage.
3. Place l'entrée par défaut en première position dans `locales.json`.

Plusieurs régions peuvent partager le même fichier de langue (par exemple `en-US` et `en-GB` utilisent `en.json`). La liste des langues du menu est dédupliquée par code de langue ; la liste des devises est dédupliquée par code ISO-4217. Changer la devise préférée ne change jamais la langue de l'interface.

## Ajouter une devise

Ajoute une entrée dans `currencies.json` avec un code ISO-4217 majuscule, un nom et un symbole non ambigu. Les devises sont indépendantes des langues et des régions de l'interface. Aucun taux de change n'est appliqué.

## Emplacement et rechargement

Le launcher recherche les fichiers dans cet ordre : le dossier défini par `AMETHYS_LANGUAGE_DIR`, le dossier `languages/` à côté de l'exécutable, puis le dossier source `apps/desktop/languages/` utilisé pendant le développement.

Les changements de traductions sont rechargés lorsque la langue est sélectionnée dans les paramètres. Les changements de `locales.json` et `currencies.json` sont pris en compte au prochain démarrage.
