# Amethys Launcher documentation

This directory contains the project's documentation. Start with the root [README](../README.md) for the project overview and [LICENSE](../LICENSE) for usage and ownership terms.

## Legal documents — French drafts

- [Legal dossier index](legal/README.md) — project facts, document status and publication blockers.
- [Legal notices](legal/MENTIONS-LEGALES.md)
- [Terms of use](legal/CGU.md)
- [Privacy policy](legal/POLITIQUE-CONFIDENTIALITE.md)
- [Minors and family protection](legal/PROTECTION-MINEURS.md)
- [Retention and deletion policy](legal/CONSERVATION-DONNEES.md)
- [Cookies and trackers](legal/COOKIES.md)
- [Internal processing register](legal/REGISTRE-TRAITEMENTS.md)

All legal texts are **drafts only**. They must be checked against the actual deployed service, completed with the legally required publisher/hosting information, and reviewed before publication or user acceptance. The public-facing draft page is [website/legal.html](../website/legal.html); it is intentionally marked as a draft and noindex.

## Latest release — 0.3.0

- [Amethys Launcher 0.3.0 release](https://github.com/Likounsee/Amethys-Launcher/releases/tag/v0.3.0) — Windows/Linux portable archives and SHA-256 checksums.
- [0.3 release readiness](technical/0.3-RELEASE-READINESS.md) — final Windows/Linux validation record and release evidence.
- [0.3.0 scope archive](releases/0.3.0-scope-archive.md) — historical scope and acceptance criteria.

## Previous downloadable release — 0.2.0

- [Amethys Launcher 0.2.0 release notes](releases/0.2.0-release-notes.md) — published downloads, installation and validation evidence.
- [Builds and releases](technical/RELEASES.md) — release history and packaging.
- [Desktop preview 0.2](technical/DESKTOP-PREVIEW.md) — desktop architecture and validation.
- [Desktop application and GhostEngine 2D](technical/DESKTOP-APPLICATION.md) — page rendering and host integration.

## Product milestones

- [Amethys Launcher 0.3.6 scope](releases/0.3.6-scope.md)
- [Amethys Launcher 0.3.7 scope](releases/0.3.7-scope.md)
- [Amethys Launcher 0.4.0 scope](releases/0.4.0-scope.md)
- [0.4.0 implementation plan](releases/0.4.0-IMPLEMENTATION-PLAN.md)
- [Website screenshot capture guide](website/SCREENSHOT-CAPTURE-GUIDE.md)

## Amethys account system — 0.4.0

The account backend is implemented in Rust/Axum with PostgreSQL migrations, authentication, MFA/TOTP, recovery codes, WebAuthn passkeys, sessions, profiles, friendships and durable encrypted email delivery. Remaining work includes deployment and production operations, not rebuilding the service skeleton.

- [Account system overview](technical/ACCOUNT-SYSTEM-OVERVIEW.md)
- [Desktop ↔ server connection audit and remaining work](technical/AMETHYS-SERVER-CONNECTION-AUDIT.md)
- [Account server](../apps/account-server/README.md)
- [Account data model](technical/ACCOUNT-DATA-MODEL.md)
- [Account API contract](technical/ACCOUNT-API.md)
- [Account security architecture](security/ACCOUNT-SECURITY-ARCHITECTURE.md)
- [MFA architecture](security/ACCOUNT-MFA-ARCHITECTURE.md)
- [Account operations and infrastructure](technical/ACCOUNT-OPERATIONS.md)
- [Production deployment runbook](deployment/account-server-production.md)
- [Single-host Docker Compose deployment](deployment/server-compose.md)
- [Remaining account security design](security/ACCOUNT-REMAINING-SECURITY-DESIGN.md)
- [Transactional e-mail and partner funding](technical/ACCOUNT-EMAIL-AND-PARTNERSHIPS.md)
- [Rust toolchain policy](technical/RUST-TOOLCHAIN.md)

## Product and technical documentation

- [Master game catalogue integration](technical/MASTER-CATALOG-INTEGRATION.md)
- [IPC protocol and transport](technical/IPC.md)
- [Game discovery](technical/game-discovery.md)
- [Launcher discovery coverage](discovery/LAUNCHER-COVERAGE.md)
- [Game compatibility](technical/GAME-COMPATIBILITY.md)

## Security

- [Security policy](../.github/SECURITY.md)
- [Aikido security review](security/AIKIDO-SECURITY-REVIEW-2026-12-04.md)
- [Account security architecture](security/ACCOUNT-SECURITY-ARCHITECTURE.md)
- [MFA architecture](security/ACCOUNT-MFA-ARCHITECTURE.md)

## CI and release automation

GitHub Actions workflows live in `.github/workflows/`. Cross-platform checks are defined in [ci.yml](../.github/workflows/ci.yml); release packaging is defined in [release.yml](../.github/workflows/release.yml).

## Documentation status

- Account API functionality is implemented and covered by unit and PostgreSQL integration tests; the production environment has not yet been provisioned or validated.
- The Compose deployment is a single-host starting point, not high availability or production certification.
- Hosting provider, DNS/domain, SMTP account, secret manager, off-host backups and monitoring still require real operator configuration.
- Legal requirements must be reviewed for each launch market.
