# Politique de version Rust

## Canal de compilation

Le dépôt utilise `rust-toolchain.toml` avec `channel = "stable"`. Rustup sélectionne donc automatiquement la dernière version stable disponible sur chaque machine et runner CI. Le projet ne doit pas basculer sur `beta` ou `nightly` pour ses builds de production.

Au 7 décembre 2026, la dernière version stable publiée est Rust **1.100.1**. Le canal `stable` continuera à suivre les prochaines versions stables sans devoir modifier le fichier à chaque publication.

## MSRV et version installée

Les manifests déclarent `rust-version = "1.100"`. Cette valeur est la version minimale compatible annoncée (MSRV), pas un verrouillage du compilateur. Le compilateur réellement utilisé est déterminé par `rust-toolchain.toml`.

Lorsqu'une dépendance ou une fonctionnalité exige une version minimale plus récente, mettre à jour le MSRV de façon cohérente dans les manifests Core et Desktop, puis vérifier les workflows Windows et Linux avant de fusionner.

## Éditions Rust

Le workspace Core utilise l'édition 2024. Le workspace Desktop est indépendant et reste actuellement en édition 2021. L'édition du langage et la version du compilateur sont deux paramètres distincts : l'édition Desktop ne sera migrée qu'après audit de compatibilité et validation de ses builds, sans confondre cela avec l'utilisation du dernier compilateur stable.

## Validation obligatoire

Chaque changement de toolchain doit conserver :
- `cargo fmt --all -- --check` ;
- `cargo clippy --workspace --all-targets -- -D warnings` ;
- `cargo test --workspace --all-targets` ;
- builds Desktop Windows et Linux ;
- le workflow d'intégration PostgreSQL du serveur de comptes.

Les workflows CI installent le canal `stable` et enregistrent la version de `rustc` et de `cargo` pour rendre les exécutions traçables.

## Référence officielle

- [Annonce officielle Rust 1.100.1](https://blog.rust-lang.org/2026/11/27/Rust-1.100.1/)
- [Historique officiel des versions stables](https://blog.rust-lang.org/releases/)
