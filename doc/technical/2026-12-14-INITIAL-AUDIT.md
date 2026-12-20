# Amethys Launcher — audit technique initial

> **Audit daté, photographie historique de l'état examiné le 14 décembre 2026.** Les statuts « fixed on this branch » et « open » ci-dessous sont ceux de la révision étudiée ; ils ne décrivent pas automatiquement le HEAD actuel. Pour le statut présent, vérifier les commits récents, la CI, les scopes de release et les preuves de validation. Ce rapport reste une trace d'audit, pas une certification.

**Date:** 14 December 2026  
**Revision reviewed:** `e875475ff77d9685437c28feac1e05c3743fd723`  
**Working branch at review time:** `codex/security-updater-redirect-validation`

## Scope and confidence

This is an evidence-based static review of the current repository sources, architecture notes, security review, release scope and latest GitHub Actions results. It is not a claim that every source line, dependency, packaged binary or production deployment has been independently tested. The repository is large; a complete certification requires full platform CI, manual Windows/Linux installation tests, a fresh external security scan and production-environment checks.

## Findings

### Fixed on this branch — updater followed redirects before validating the destination

**Severity: Medium (network-origin validation / SSRF hardening).**

The updater's HTTP agent previously enabled automatic redirects. The client therefore issued requests to redirect destinations before the application checked the final URL. The final host check happened after the redirect had already been followed; the manifest/signature readers also consumed the response body before checking the final origin.

The updater now disables automatic redirects and follows them explicitly. Each destination is parsed relative to the preceding URL and validated *before* another request is sent. Only HTTPS URLs on the operation-specific allowlist are accepted; user information, non-default ports and fragments are rejected. The GitHub release API is restricted to `api.github.com`; release assets may redirect only to the configured GitHub asset hosts. The same validated flow is used for the installer download.

Regression tests cover foreign hosts, HTTP, user information, non-default ports and fragments, while preserving signed CDN query strings.

### Fixed on this branch — desktop pull requests did not trigger the main CI workflow

**Severity: Medium (regression-prevention / validation coverage).**

The `push` path filter in `.github/workflows/ci.yml` included `apps/desktop/**`, but the `pull_request` path filter omitted it. A PR that changed only desktop application code could therefore skip the Core/desktop quality workflow. The path has been added to the pull-request filter so desktop changes are covered before merge.

### Fixed on this branch — updater used PATH to launch the Linux package handler

**Severity: Low/Medium (local executable resolution).**

The Linux updater previously invoked `xdg-open` by bare command name, allowing executable selection through the inherited `PATH`. It now resolves `xdg-open` (or the `gio` fallback) beneath the canonical `/usr/bin` root using the same system-executable validation as the Core client, and gives the child a sanitized system `PATH`.

### Open — external security scan is stale

**Severity: Depends on the scanner's current traces; several prior findings were Critical/High.**

The repository's 4 December security review records earlier path traversal and command-injection alerts, mitigations and a requirement for a fresh scan. The latest source changes after that review cannot be considered externally cleared without a new scan. Do not mark the findings closed based only on code changes or a green CI run.

### Open — production web security headers require hosting support

**Severity: High for a public account/website deployment.**

The 4 December review records that GitHub Pages does not provide the response-header controls needed for HTTP CSP, HSTS and anti-clickjacking headers. A CSP meta element is not equivalent to an HTTP CSP header, and cannot replace HSTS or `X-Frame-Options` / CSP `frame-ancestors`. Use a controlled reverse proxy or hosting platform that can emit and verify these headers before public launch.

### Open — catalogue authenticity is intentionally deferred

**Severity: Low for the documented development catalogue; release-blocking if promoted to a production trust source.**

The security review explicitly states that the current SHA-256 checks provide integrity relative to the downloaded manifest, not publisher authenticity. The development catalogue must remain clearly scoped as non-production until signed metadata is implemented and verified, or remote synchronization is disabled.

### Open — account server is not yet a publicly reachable production service

**Severity: Release/operations blocker for public account onboarding.**

The server-connection audit states that public ingress, DNS, tunnel/proxy, TLS, SMTP and production account-origin configuration remain to be completed and tested from a remote client. The desktop client intentionally has no hard-coded production API hostname. Do not advertise public account availability until the external readiness and full account flows pass.

### Open — 0.3.6 distribution acceptance remains unchecked

**Severity: Release blocker for 0.3.6 publication.**

The 0.3.6 scope still lists Windows per-user installation/uninstallation, Debian package installation/removal, portable archive checks, artifact checksums and tagged release publication as acceptance criteria. The current source version and roadmap are not proof that the installers have passed those checks. Keep the release marked in development until the checklist and release workflow are backed by current evidence.

## Positive controls observed

- Rust Core workspace forbids `unsafe`; the desktop keeps its documented platform-specific exception isolated.
- Core/Desktop responsibilities are separated, with a versioned local IPC protocol.
- IPC framing has a bounded payload, request identity, timeout/concurrency limits and OS-specific local endpoint permissions.
- Game launch resolves the configured executable and constrains it to a registered installation root; the agent launches without shell interpolation.
- Account client disables HTTP redirects, applies request/response size limits and keeps token material out of ordinary preferences/logs; sensitive values use zeroization and the OS credential vault.
- Update manifests are authenticated with an embedded Minisign public key and downloaded artifacts are checked against the signed SHA-256 and exact size.
- The latest recorded push workflow for the reviewed `main` commit `e875475` reported successful CI and native credential-vault jobs.

## Validation still required

1. Run formatting, Clippy and all desktop/Core tests on the updater change; require Windows and Linux CI success.
2. Exercise redirects against a local test server: valid GitHub-to-CDN redirect, foreign-host redirect, downgrade-to-HTTP, redirect loop, missing Location, and excessive redirects. Assert that no request is sent to a rejected destination.
3. Re-run the external security scanner and triage exact current file/line traces.
4. Run real Windows per-user installer upgrade/uninstall tests and Linux package install/upgrade/remove tests, including user-data preservation.
5. Test account readiness, registration, email verification, MFA/passkey, refresh rotation, logout and recovery from an external client against the configured HTTPS ingress.
6. Verify production response headers, backups/restoration, monitoring, rate limits and secrets rotation before public account launch.

## Branch change

The working branch hardens updater redirect handling, adds regression tests, and restores desktop pull-request CI coverage. No production deployment, release publication, merge to `main`, or physical Windows/Linux test is claimed by this audit.
