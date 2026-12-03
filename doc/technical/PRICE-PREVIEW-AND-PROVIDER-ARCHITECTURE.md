# Prix boutique : mode aperçu et intégrations partenaires

> Décision d'architecture — 3 décembre 2026. Ce document remplace, pour la stratégie d'accès aux prix, l'hypothèse d'un agrégateur tiers central ou d'un flux de prix statique obligatoire. Il ne modifie pas les règles de validation des prix réels.

## Décision

Amethys construit et maintient son propre pipeline de prix. Chaque boutique est une intégration indépendante, branchée sur un contrat commun. Les prix réels ne sont récupérés que par une interface publique officiellement documentée ou par une API/autorisation partenaire dont le périmètre a été confirmé.

Avant tout accord, le Launcher doit pouvoir démontrer l'expérience complète grâce à un **mode aperçu explicitement simulé**. Les données de démonstration sont des fixtures de test/présentation et ne sont jamais publiées comme données de production, synchronisées dans le catalogue public, ni présentées comme des prix vérifiés.

Aucun fournisseur payant ou agrégateur de prix tiers n'est une dépendance obligatoire.

## Modes d'exécution

### Production

- Seules les intégrations activées et autorisées peuvent produire des prix réels.
- Chaque observation conserve sa boutique, son identifiant produit externe, son pays, sa devise, son exposant monétaire, ses montants en unités mineures, sa date de vérification, son éventuelle échéance promotionnelle et sa provenance.
- Un prix est indisponible si la boutique ne fournit pas la donnée, si l'accès n'est pas autorisé, si la devise/precision est incohérente, si l'identité produit ne correspond pas ou si la donnée est périmée.
- Aucun montant ne doit être extrapolé depuis un autre pays ou converti avec un taux implicite.
- Une panne d'une boutique ne doit pas empêcher les autres intégrations de fonctionner.

### Aperçu / démonstration

- Activé explicitement par un réglage de développement ou un paramètre de lancement documenté ; désactivé par défaut dans les builds de production.
- Utilise des fixtures structurées et versionnées, chargées par le même contrat de données que les intégrations réelles. Aucun prix ne doit être écrit directement dans les composants UI.
- Chaque résultat porte une provenance distincte, par exemple `DemoFixture`, et un état visible « Simulation — prix fictifs ».
- Les fixtures couvrent des prix normaux, promotions, un jeu gratuit et plusieurs régions/devises : FR/EUR, US/USD, GB/GBP, JP/JPY et CL/CLP. Les couples région/devise non présents restent indisponibles.
- Le mode aperçu remplace entièrement les sources de prix pour la vue concernée : il ne mélange jamais une offre simulée et une offre réelle dans une comparaison.
- Les fixtures ne sont jamais acceptées par les validateurs du feed de production et ne peuvent pas satisfaire le contrôle de release des prix réels.

### Indisponible

Lorsque le mode aperçu est désactivé et qu'aucune source réelle autorisée ne répond, l'interface affiche un état vide clair. Aucun fallback vers un montant fictif, une estimation ou une source expérimentale.

## Architecture cible

```text
Store / Product UI
       |
       v
PriceService (contrat commun, sélection de mode)
       |
       +-- ProductionPriceRouter
       |      +-- Steam adapter (autorisé uniquement)
       |      +-- Epic adapter (autorisé uniquement)
       |      +-- EA adapter (autorisé uniquement)
       |      +-- Ubisoft adapter (autorisé uniquement)
       |
       +-- DemoPriceProvider (opt-in, fixtures isolées)
       |
       v
PriceQuote normalisé + provenance
       |
       v
Validation -> cache court -> sélection région/devise -> UI
```

Le catalogue maître reste responsable des métadonnées, identifiants canoniques, identités de boutiques et médias. Il ne devient pas un agrégateur de prix. Les prix live sont demandés au connecteur de la boutique concernée et peuvent être mis en cache localement pendant une durée courte et explicite. Le cache ne transforme jamais une observation expirée en prix actuel.

Le contrat commun doit contenir au minimum :

- `amethys_id`, identifiant de boutique et identifiant produit externe ;
- pays/région ISO et devise ISO-4217 ;
- prix courant et prix normal en unités mineures, avec exposant explicite ;
- disponibilité et éventuel état gratuit ;
- début/fin de promotion si connus ;
- `checked_at`, source/provenance et URL officielle du produit ;
- nature de la donnée : réelle autorisée ou simulation.

Le desktop ne doit pas contenir de clés privées de partenaire. Toute intégration nécessitant une clé publisher ou un secret doit passer par un composant serveur sécurisé, ou rester désactivée jusqu'à ce qu'un modèle d'accès soit approuvé.

## Règles d'intégration par boutique

1. Vérifier la documentation officielle et les conditions applicables avant d'écrire l'adaptateur.
2. Distinguer les API de catalogue/identité des API qui retournent effectivement un montant.
3. Ne pas supposer qu'un endpoint observé sur le web est une API publique ou autorisée.
4. Ne pas scraper les pages de boutique ni contourner authentification, DRM, limitations ou protections.
5. Documenter les droits d'affichage, de cache, de redistribution, les territoires et les limites de débit.
6. Si aucune interface adaptée n'est autorisée, conserver le connecteur désactivé et afficher « prix indisponible ».

Le collecteur Steam Storefront expérimental et l'endpoint non documenté restent interdits en production. La présence d'un endpoint ou d'un signal de changement de prix ne constitue pas une autorisation d'en extraire et redistribuer des montants.

## Release et qualité

La release ne doit plus exiger que le catalogue statique public contienne des prix régionaux. Elle doit en revanche exiger :

- des tests de contrat du modèle commun et de validation monétaire ;
- des tests déterministes des adaptateurs avec fixtures ;
- des tests d'isolation des pannes, timeout, rate limit, cache, fraîcheur et absence de données ;
- un test UI démontrant le badge de simulation en mode aperçu ;
- un test confirmant qu'en mode production sans connecteur autorisé, aucun prix n'est affiché ;
- une validation qu'aucune fixture n'est publiée dans le catalogue de production.

La release peut être publiée sans prix live si les limites sont présentées honnêtement et si l'intégration live n'est pas annoncée comme disponible. Une intégration partenaire ne devient une condition de release que si la version annonce explicitement cette intégration comme fonctionnelle.

## Plan d'implémentation

1. Étendre le modèle de prix avec une provenance explicite et un type de donnée.
2. Implémenter le fournisseur de démonstration alimenté par des fixtures structurées, opt-in et séparées des données de production.
3. Faire passer les pages Boutique et fiches produit par le même contrat de prix ; afficher une indication visible pour les prix simulés.
4. Ajouter les tests couvrant mode aperçu, mode production, isolation et absence de mélange.
5. Réviser le workflow Release pour valider la qualité du système sans imposer un feed de prix statique non autorisé.
6. Ajouter les adaptateurs réels boutique par boutique, seulement après validation documentaire et contractuelle de leur accès.

## État actuel constaté

- `apps/desktop/src/prices.rs` expose déjà `PriceProvider`, mais le fournisseur actif est `NoPriceProvider`.
- Le modèle UI sait déjà représenter un prix indisponible, un prix gratuit et des montants avec précision monétaire explicite.
- Le dépôt `Amethys-Catalog` n'a actuellement aucune source de prix de production autorisée et son feed régional est vide.
- Le workflow Release du Launcher accepte désormais un catalogue sans prix live ; lorsqu'un feed réel existe, il conserve les contrôles de schéma, d'identité et de fraîcheur de 48 heures.
- Le fournisseur de démonstration lit `doc/fixtures/demo-prices-v1.json` et s'active uniquement avec `AMETHYS_PRICE_MODE=demo`.
- Les libellés de prix affichent explicitement `SIMULATION` et les sous-libellés de fiche précisent « Simulation — prix fictifs ».
- Les sélecteurs régionaux et par boutique passent par le fournisseur de démonstration en mode aperçu afin d'éviter le mélange avec les observations du catalogue.
- Aucune intégration live Steam/Epic/EA/Ubisoft n'est déclarée active.
- La CI déclenchée par le dernier commit est encore en attente ; les validations ne sont pas déclarées réussies.

Cette décision ne prétend donc pas qu'un connecteur partenaire existe déjà. Elle définit le chemin de développement démontrable sans inventer de prix ni contourner les règles des boutiques.


## Activation du mode aperçu en développement

Le mode aperçu est désactivé par défaut. Pour le lancer localement en **mode optimisé** (recommandé pour juger la fluidité du moteur) :

- PowerShell : `$env:AMETHYS_PRICE_MODE = "demo"; cargo run --release --manifest-path apps/desktop/Cargo.toml --bin amethys-launcher`
- Bash : `AMETHYS_PRICE_MODE=demo cargo run --release --manifest-path apps/desktop/Cargo.toml --bin amethys-launcher`

Ne mesurez pas les FPS avec `cargo run` sans `--release` : cela lance le profil Rust `dev` (optimisations désactivées). GhostEngine utilise actuellement un rasterizer CPU et une présentation logicielle ; le coût de chaque frame est donc particulièrement pénalisant en mode debug. Les performances doivent être évaluées sur le binaire `--release`.

Pour revenir au mode production, supprimer la variable d'environnement ou démarrer un nouveau terminal sans la définir. Les fixtures d'exemple couvrent FR/EUR, US/USD, GB/GBP, JP/JPY et CL/CLP avec des prix volontairement fictifs et génériques ; elles servent à vérifier le rendu, pas à représenter les tarifs d'un jeu ou d'une boutique réelle.
