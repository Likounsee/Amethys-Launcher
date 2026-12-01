# Amethys Launcher documentation

This directory contains the project's documentation. Start with the root [README](../README.md) for the project overview and [LICENSE](../LICENSE) for usage and ownership terms.

## Latest downloadable release — 0.2.0

- [Amethys Launcher 0.2.0 release notes](releases/0.2.0-release-notes.md) — published downloads, installation, SHA-256 hashes, features, validation evidence and limitations.
- [Builds and releases](technical/RELEASES.md) — release history, package contents, first-run guidance and release pipeline.
- [Desktop preview 0.2](technical/DESKTOP-PREVIEW.md) — desktop architecture, capabilities, source build, validation and packaging details.

- [Current desktop application and GhostEngine 2D V1 integration](technical/DESKTOP-APPLICATION.md) — real page rendering, host integration, pinned engine revision and validation.

## Development roadmap — 0.3 / 0.3.5

- [0.3 development roadmap](../ROADMAP-0.3.md) — scope and acceptance criteria for the 0.3.0 milestone.
- [0.3.5 development roadmap](../ROADMAP-0.3.5.md) — functional settings and repository cleanup before 0.4.
- [Repository cleanup audit](technical/REPOSITORY-CLEANUP.md) — repository structure, confirmed redundant files removed and hygiene rules.
- [Settings audit for 0.3.5](technical/SETTINGS-AUDIT-0.3.5.md) — existing preferences, inactive categories and implementation constraints.
- [0.3.0 pre-release checklist](releases/0.3.0-pre-release-checklist.md) — original checklist; final validation evidence and the release decision are recorded in [0.3 release readiness](technical/0.3-RELEASE-READINESS.md).
- [Catalogue integration](technical/MASTER-CATALOG-INTEGRATION.md) — implementation réelle du catalogue maître, synchronisation, cache hors ligne, IPC et CLI.
- [Référence CLI](technical/CLI-REFERENCE.md) — commandes de bibliothèque, recherche catalogue, rapports JSON versionnés et limites de sécurité.
- [Catalogue technique — Lot 2](technical/LOT-2-CATALOG.md) — modèle, validation, sources et cache catalogue.
- [Audit historique Lot 0](technical/LOT-0-AUDIT-0.3.md) — document ancien, conservé pour référence ; ne définit plus le périmètre actuel.
- [Architecture historique 0.3](technical/ARCHITECTURE-0.3.md) — proposition antérieure, explicitement remplacée par la roadmap actuelle.

## Previous release — 0.1.0

- [0.1.0 first public release notes](releases/0.1.0-pre-release-notes.md) — original experimental CLI milestone, included foundations and limitations.

## Product and technical documentation

- [Product roadmap](../ROADMAP-0.2.md) — delivered 0.2 scope, remaining work and future directions.
- [Master game catalogue integration](technical/MASTER-CATALOG-INTEGRATION.md) — remote index, verified cache, detail shards, Core IPC and CLI.
- [IPC protocol and transport](technical/IPC.md) — message format, commands, endpoints and security considerations.
- [Game discovery](technical/game-discovery.md) — supported launchers, detection methods, identifier rules and current limitations.
- [Launcher discovery coverage](discovery/LAUNCHER-COVERAGE.md) — evidence and real-install validation status for each adapter.
- [Game compatibility](technical/GAME-COMPATIBILITY.md) — long-term compatibility architecture and security boundaries.
- [0.2 compatibility and validation report](technical/COMPATIBILITY-REPORT-0.2.md) — evidence levels, real-install limitations, anti-cheat boundaries and publisher-collaboration needs.

## Community

- [Community recognition](community/CONTRIBUTORS.md) — people recognised for useful Issues, technical investigations, proposals and validation help.
- [Contribution policy](../.github/CONTRIBUTING.md) — community participation through Issues only.
- [Security policy](../.github/SECURITY.md) — private vulnerability reporting.

## Assets

- `asset/` — project logos, visual assets and preserved desktop UI previews (`asset/desktop-previews/`).

## CI and release automation

GitHub Actions workflows must remain in `.github/workflows/` for GitHub to discover and execute them. Cross-platform checks are defined in [ci.yml](../.github/workflows/ci.yml); release packaging and publication are defined in [release.yml](../.github/workflows/release.yml).
