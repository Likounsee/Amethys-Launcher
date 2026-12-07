# Amethys Launcher documentation

Start with the [project README](../README.md).

## Current release and roadmap

- [Latest release and project overview](../README.md)
- [0.3.6 scope](releases/0.3.6-scope.md)
- [0.3.7 scope](releases/0.3.7-scope.md)
- [0.4.0 scope — Amethys accounts](releases/0.4.0-scope.md)
- [0.4.0 implementation plan](releases/0.4.0-IMPLEMENTATION-PLAN.md)

## Amethys account system — 0.4.0

These documents define the approved product direction and proposed technical target. They do not claim that the backend has already been implemented.

- [Account system overview](technical/ACCOUNT-SYSTEM-OVERVIEW.md) — server architecture, Rust modules, request flow and boundaries.
- [Account data model](technical/ACCOUNT-DATA-MODEL.md) — PostgreSQL entities, relationships, privacy boundaries and migration rules.
- [Account API contract](technical/ACCOUNT-API.md) — versioned REST route families, authentication and error conventions.
- [Account security architecture](security/ACCOUNT-SECURITY-ARCHITECTURE.md) — threat model, MFA, sessions, devices, recovery, administration and tests.
- [Account operations and infrastructure](technical/ACCOUNT-OPERATIONS.md) — hosting criteria, e-mail, backups, deployment, monitoring and disaster recovery.

## Existing desktop and local Core

- [Current desktop application and GhostEngine integration](technical/DESKTOP-APPLICATION.md)
- [IPC protocol and transport](technical/IPC.md)
- [Master game catalogue integration](technical/MASTER-CATALOG-INTEGRATION.md)
- [Game discovery](technical/game-discovery.md)
- [Game compatibility](technical/GAME-COMPATIBILITY.md)
- [Builds and releases](technical/RELEASES.md)

## Security

- [Repository security policy](../.github/SECURITY.md)
- [Aikido security review](security/AIKIDO-SECURITY-REVIEW-2026-12-04.md)
- [Account security architecture](security/ACCOUNT-SECURITY-ARCHITECTURE.md)

## Historical and product documentation

- [0.3.0 scope archive](releases/0.3.0-scope-archive.md)
- [0.2.0 release notes](releases/0.2.0-release-notes.md)
- [0.1.0 release notes](releases/0.1.0-pre-release-notes.md)
- [Repository cleanup audit](technical/REPOSITORY-CLEANUP.md)
- [Settings audit](technical/SETTINGS-AUDIT-0.3.5.md)

## Documentation status

- Account documents are design specifications.
- Backend code, PostgreSQL schema, OpenAPI generation, hosting, production e-mail and deployment remain implementation work.
- Legal requirements must be reviewed for each launch market before enabling relevant age, family, purchase and data-processing features.
- Keep this index synchronized when adding or moving documentation.
