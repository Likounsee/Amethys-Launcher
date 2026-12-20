# Amethys Account System — security architecture

> Security baseline and navigation for the account service. This document describes intended controls and their implementation status; it is not a certification or guarantee of security.

## Security goals

- Protect account credentials, MFA factors, sessions, personal data, recovery flows, administrator access, infrastructure keys and backups.
- Defend against brute force, credential stuffing, phishing, device theft, account takeover, database or CI compromise, privilege escalation, internal abuse and denial of service.
- Keep the launcher a local-first client: local libraries, installation paths and game files are not uploaded by default.
- Minimize data collection, access privileges and retention. Never sell personal data or share account profiles for advertising.
- Use maintained cryptographic libraries and protocols; do not implement cryptographic primitives or WebAuthn verification from scratch.

## Canonical detailed documents

- [MFA architecture](ACCOUNT-MFA-ARCHITECTURE.md) — TOTP, WebAuthn/passkeys, recovery codes, factor enrollment/revocation, challenges, key rotation and provider independence.
- [Remaining account security work](ACCOUNT-REMAINING-SECURITY-DESIGN.md) — transactional email outbox, passkey validation, account deletion/retention, operational gaps and deferred capabilities.
- [Account implementation and status](../releases/0.4.0-IMPLEMENTATION-PLAN.md) — feature-by-feature implementation state, tests, validation evidence and blockers before release.
- [Account scope and product requirements](../releases/0.4.0-scope.md) — product policy, identity, age/family rules, social features and planned boundaries.
- [Account operations](../technical/ACCOUNT-OPERATIONS.md) — deployment, keys, monitoring, recovery and operational procedures.
- [Account API](../technical/ACCOUNT-API.md) and [data model](../technical/ACCOUNT-DATA-MODEL.md) — routes, entities and persistence.
- [Production deployment runbook](../deployment/account-server-production.md) — production setup and validation.

## Baseline controls

### Authentication and sessions

- Password hashes use Argon2id with parameters calibrated to the deployment.
- MFA is required for account activation. Supported factors and their recovery rules are defined in the MFA architecture.
- Access tokens are short-lived. Refresh tokens are opaque, stored hashed server-side, rotated atomically and revoked on reuse detection.
- Client secrets belong in the operating-system credential store, never ordinary configuration files, logs or the launcher database.
- Sensitive account and factor changes require recent authentication and generate security events.

### Authorization and administration

- Enforce authorization server-side on every resource; never trust a client-supplied account or ownership identifier.
- Use least-privilege roles, separate administrative duties, strong admin MFA, justified and protected audit records, and tightly controlled break-glass access.
- Support staff may initiate approved recovery actions but must never read or set user passwords or authentication secrets.
- Do not expose hidden account data through profiles, search, errors, logs or moderation tools.

### Infrastructure and data

- Use TLS for remote traffic, encrypted storage/backups and managed or securely injected keys.
- Keep secrets out of Git, container images, CI logs, crash reports and telemetry. Separate environments and credentials.
- Apply bounded request sizes, rate limits, concurrency limits and abuse controls without imposing arbitrary product caps on normal factor or device use.
- Define retention and deletion before production; legal documents and service behavior must match the deployed implementation.

## Required verification before public release

The implementation plan is the source of truth for release readiness. At minimum, verify:

- brute force, credential stuffing, enumeration and rate-limit behavior;
- MFA/WebAuthn challenge replay, refresh-token rotation races and session revocation;
- IDOR/BOLA, cross-account isolation, privilege escalation and family-policy bypass;
- recovery and account deletion/retention paths;
- secret leakage in logs, traces, crash reports, CI and backups;
- real authenticator/browser compatibility, SMTP delivery, key rotation, restore drills and deployment from a clean environment.

**Status:** controls described here are a security baseline, not proof that every control is implemented or production-validated. Consult the implementation plan and dated review evidence for current gaps.