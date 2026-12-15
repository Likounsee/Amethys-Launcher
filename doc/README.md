# Amethys Launcher — documentation

Start here:

- [Project overview, current release and build instructions](../README.md)
- [Documentation and architecture map](technical/ARCHITECTURE-0.3.md)
- [Latest technical audit and open release/security blockers (2026-12-14)](technical/2026-12-14-INITIAL-AUDIT.md)
- [Historical repository cleanup audit (2026-12-05)](technical/REPOSITORY-CLEANUP.md) — prior cleanup decisions, not a live checklist
- [Builds, packaging and releases](technical/RELEASES.md)
- [Desktop application and GhostEngine 2D integration](technical/DESKTOP-APPLICATION.md)

## Current release and roadmap

- [Latest published release: 0.3.0](https://github.com/Likounsee/Amethys-Launcher/releases/tag/v0.3.0) — Windows/Linux portable archives and checksums.
- [0.3 release readiness and validation evidence](technical/0.3-RELEASE-READINESS.md)
- [0.3.0 scope archive](releases/0.3.0-scope-archive.md)
- [0.3.5 validation checklist](releases/0.3.5-validation-checklist.md)
- [0.3.5 functional follow-up](technical/0.3.5-FUNCTIONAL-FOLLOWUP.md)
- [0.3.6 packaging scope](releases/0.3.6-scope.md)
- [0.3.7 updater scope](releases/0.3.7-scope.md)
- [0.4.0 scope](releases/0.4.0-scope.md)
- [0.4.0 implementation plan](releases/0.4.0-IMPLEMENTATION-PLAN.md)
- [0.2.0 release notes](releases/0.2.0-release-notes.md) — previous downloadable release.
- [0.1.0 release notes](releases/0.1.0-pre-release-notes.md) — first technical milestone.
- [0.1.0 release validation record](releases/0.1.0-pre-release-checklist.md) — publication/build evidence (historical, completed).

## Desktop, Core and catalogue

- [Desktop application and GhostEngine 2D](technical/DESKTOP-APPLICATION.md)
- [Desktop preview history](technical/DESKTOP-PREVIEW.md)
- [IPC protocol and transport](technical/IPC.md)
- [CLI reference](technical/CLI-REFERENCE.md)
- [Game discovery](technical/game-discovery.md)
- [Launcher discovery coverage](discovery/LAUNCHER-COVERAGE.md)
- [Game compatibility](technical/GAME-COMPATIBILITY.md)
- [Master game catalogue](technical/MASTER-GAME-CATALOG.md)
- [Master catalogue integration](technical/MASTER-CATALOG-INTEGRATION.md)
- [IGDB import and database](technical/IGDB-IMPORT.md) / [database notes](technical/IGDB-CATALOG-DB.md)
- [Platform identity, presence and achievements](technical/PLATFORM-IDENTITY-PRESENCE-ACHIEVEMENTS.md)
- [Price preview and provider architecture](technical/PRICE-PREVIEW-AND-PROVIDER-ARCHITECTURE.md)

## Account service (0.4.0)

The account backend is implemented with Rust/Axum and PostgreSQL migrations, authentication, MFA/TOTP, recovery codes, WebAuthn passkeys, sessions, profiles, friendships and encrypted email delivery. Production deployment and operations still require real environment provisioning and validation.

- [Account system overview](technical/ACCOUNT-SYSTEM-OVERVIEW.md)
- [Desktop/server integration audit](technical/AMETHYS-SERVER-CONNECTION-AUDIT.md)
- [Account server README](../apps/account-server/README.md)
- [Account API](technical/ACCOUNT-API.md) and [data model](technical/ACCOUNT-DATA-MODEL.md)
- [Security architecture](security/ACCOUNT-SECURITY-ARCHITECTURE.md) — primary account security design
- [MFA architecture](security/ACCOUNT-MFA-ARCHITECTURE.md)
- [Remaining security design](security/ACCOUNT-REMAINING-SECURITY-DESIGN.md) — follow-up gaps and decisions
- [Operations](technical/ACCOUNT-OPERATIONS.md)
- [Production deployment runbook](deployment/account-server-production.md)
- [Single-host Compose deployment](deployment/server-compose.md)
- [Email and partnerships](technical/ACCOUNT-EMAIL-AND-PARTNERSHIPS.md)
- [Rust toolchain policy](technical/RUST-TOOLCHAIN.md)

## Deployment, monitoring and backups

- [Local monitoring](deployment/local-monitoring.md)
- [Local HDD storage](deployment/local-hdd-storage.md)
- [Profile assets backup](deployment/profile-assets-backup.md)
- [Account database backup](../scripts/backup-account-db.sh) and verification scripts in `scripts/`

## Security and legal

- [Security reporting policy](../.github/SECURITY.md)
- [External security review (2026-12-04)](security/AIKIDO-SECURITY-REVIEW-2026-12-04.md) — dated audit evidence, not a live security status page
- [Legal dossier index](legal/README.md)

All legal documents are drafts. They must be checked against the deployed service, completed with required publisher/hosting information, and reviewed before publication or user acceptance. The public draft page is [website/legal.html](../website/legal.html), intentionally marked draft and noindex.

## CI and release automation

GitHub Actions workflows are in `.github/workflows/`. Cross-platform checks are defined in [ci.yml](../.github/workflows/ci.yml); release packaging is defined in [release.yml](../.github/workflows/release.yml). Desktop-specific packaging workflows and scripts are documented in the root README and release guide.

## Status and operational limitations

- Account API functionality is implemented and covered by unit and PostgreSQL integration tests; production has not yet been provisioned or validated.
- Compose is a single-host starting point, not high availability or production certification.
- Hosting, DNS/domain, SMTP, secret management, off-host backups and monitoring require operator configuration.
- Legal requirements need review for each launch market.
- Historical audits, release records and milestone scopes are retained as evidence; consult the release/status sections above for current project state.
