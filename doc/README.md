# Amethys Launcher documentation

This directory contains the project's documentation. Start with the root [README](../README.md) for the project overview and [LICENSE](../LICENSE) for usage and ownership terms.

## Latest release — 0.3.0

- [Amethys Launcher 0.3.0 release](https://github.com/Likounsee/Amethys-Launcher/releases/tag/v0.3.0) — Windows/Linux portable archives and SHA-256 checksums.
- [0.3 release readiness](technical/0.3-RELEASE-READINESS.md) — final Windows/Linux validation record and release evidence.
- [0.3.0 scope archive](releases/0.3.0-scope-archive.md) — historical scope and acceptance criteria.

## Previous downloadable release — 0.2.0

- [Amethys Launcher 0.2.0 release notes](releases/0.2.0-release-notes.md) — published downloads, installation, SHA-256 hashes, features, validation evidence and limitations.
- [Builds and releases](technical/RELEASES.md) — release history, package contents, first-run guidance and release pipeline.
- [Desktop preview 0.2](technical/DESKTOP-PREVIEW.md) — desktop architecture, capabilities, source build, validation and packaging details.
- [Current desktop application and GhostEngine 2D V1 integration](technical/DESKTOP-APPLICATION.md) — real page rendering, host integration, pinned engine revision and validation.

## Product milestones

- [Amethys Launcher 0.3.6 scope](releases/0.3.6-scope.md) — Windows/Linux installers, portable packages and release validation.
- [Amethys Launcher 0.3.7 scope](releases/0.3.7-scope.md) — planned secure in-app client updater for Windows and Linux.
- [Amethys Launcher 0.4.0 scope](releases/0.4.0-scope.md) — complete planned account system and release boundary.
- [0.4.0 implementation plan](releases/0.4.0-IMPLEMENTATION-PLAN.md) — internal development phases and acceptance gates.
- [Website screenshot capture guide](website/SCREENSHOT-CAPTURE-GUIDE.md) — exact real application screens requested for the website refresh.

## Amethys account system — 0.4.0 technical design

These documents define the service architecture and implementation status. The first Rust/Axum server skeleton and initial PostgreSQL MFA migration now exist; account and MFA business endpoints are still under development.

- [Account system overview](technical/ACCOUNT-SYSTEM-OVERVIEW.md) — server architecture, Rust modules, request flow, implementation status and boundaries.\n- [Account server](../apps/account-server/README.md) — local PostgreSQL setup, separate migration/runtime roles and health endpoints.
- [Account data model](technical/ACCOUNT-DATA-MODEL.md) — PostgreSQL entities, relationships, privacy boundaries and migration rules.
- [Account API contract](technical/ACCOUNT-API.md) — versioned REST route families, authentication and error conventions.
- [Account security architecture](security/ACCOUNT-SECURITY-ARCHITECTURE.md) — SQL injection prevention, authorization boundaries, MFA, sessions, administration and required security tests.
- [MFA architecture](security/ACCOUNT-MFA-ARCHITECTURE.md) — provider-independent TOTP/WebAuthn/recovery design, unlimited normal use, anti-abuse limits, lifecycle, storage and required tests.
- [Account operations and infrastructure](technical/ACCOUNT-OPERATIONS.md) — zero-cost starter hosting architecture: Render Free + Neon Free, e-mail, backups, deployment, monitoring and disaster recovery.
- [Remaining account security design](security/ACCOUNT-REMAINING-SECURITY-DESIGN.md) — durable email outbox, WebAuthn/passkeys, deletion retention and KMS/rotation requirements.
- [Transactional e-mail and partner funding](technical/ACCOUNT-EMAIL-AND-PARTNERSHIPS.md) — provider-independent e-mail delivery, free-tier quota strategy, Oracle/Render hosting evaluation and funding/hosting-support requests to Valve and cloud partners.

- [Rust toolchain policy](technical/RUST-TOOLCHAIN.md) — current stable channel, MSRV policy and cross-platform validation.

## Completed technical preparation

- [0.3.5 development roadmap](../ROADMAP-0.3.5.md) — completed functional settings and repository cleanup work before 0.3.6.
- [Repository cleanup audit](technical/REPOSITORY-CLEANUP.md) — repository structure, confirmed redundant files removed and hygiene rules.
- [Settings audit for 0.3.5](technical/SETTINGS-AUDIT-0.3.5.md) — existing preferences, inactive categories and implementation constraints.
- [0.3.5 functional follow-up](technical/0.3.5-FUNCTIONAL-FOLLOWUP.md) — simulated prices, catalogue coverage, SHA-256 integrity and Store eligibility; Promotions deferred.
- [Catalogue integration](technical/MASTER-CATALOG-INTEGRATION.md) — implementation réelle du catalogue maître, synchronisation, cache hors ligne, IPC et CLI.
- [Référence CLI](technical/CLI-REFERENCE.md) — commandes de bibliothèque, recherche catalogue, rapports JSON versionnés et limites de sécurité.
- [Historique du Lot 2 catalogue](technical/LOT-2-CATALOG.md) — première version du modèle local ; voir l'intégration actuelle du catalogue maître pour le contrat utilisé par le launcher.
- [Audit historique Lot 0](technical/LOT-0-AUDIT-0.3.md) — audit initial conservé comme trace historique, non normative.
- [Architecture historique 0.3](technical/ARCHITECTURE-0.3.md) — proposition antérieure conservée comme trace historique, non normative.

## Previous release — 0.1.0

- [0.1.0 first public release notes](releases/0.1.0-pre-release-notes.md) — original experimental CLI milestone, included foundations and limitations.

## Product and technical documentation

- [Master game catalogue integration](technical/MASTER-CATALOG-INTEGRATION.md) — remote index, verified cache, detail shards, Core IPC and CLI.
- [IPC protocol and transport](technical/IPC.md) — message format, commands, endpoints and security considerations.
- [Game discovery](technical/game-discovery.md) — supported launchers, detection methods, identifier rules and current limitations.
- [Launcher discovery coverage](discovery/LAUNCHER-COVERAGE.md) — evidence and real-install validation status for each adapter.
- [Game compatibility](technical/GAME-COMPATIBILITY.md) — long-term compatibility architecture and security boundaries.
- [0.2 compatibility and validation report](technical/COMPATIBILITY-REPORT-0.2.md) — evidence levels, real-install limitations, anti-cheat boundaries and publisher-collaboration needs.

## Security

- [Security policy](../.github/SECURITY.md) — private vulnerability reporting.
- [Aikido security review](security/AIKIDO-SECURITY-REVIEW-2026-12-04.md) — repository security finding triage.
- [Account security architecture](security/ACCOUNT-SECURITY-ARCHITECTURE.md) — planned account-service security controls.
- [MFA architecture](security/ACCOUNT-MFA-ARCHITECTURE.md) — detailed protocol-specific security and provider-independence requirements.

## Assets

- asset/ — project logos, visual assets and preserved desktop UI previews (asset/desktop-previews/).

## CI and release automation

GitHub Actions workflows must remain in .github/workflows/ for GitHub to discover and execute them. Cross-platform checks are defined in [ci.yml](../.github/workflows/ci.yml); release packaging and publication are defined in [release.yml](../.github/workflows/release.yml).

## Documentation status

- Account documents are design specifications.
- Account server bootstrap, initial account/MFA schema migration and the RFC 6238 TOTP cryptographic core with RFC test vectors are committed; account/MFA endpoints, secret generation and encryption, PostgreSQL replay protection, WebAuthn, full schema, OpenAPI, production e-mail, hosting and deployment remain implementation work.
- Render Free + Neon Free are the selected zero-cost starting point, not deployed services. Free-tier limits make them unsuitable for critical production availability.
- Legal requirements must be reviewed for each launch market before enabling relevant age, family, purchase and data-processing features.
- Keep this index synchronized when adding or moving documentation.
