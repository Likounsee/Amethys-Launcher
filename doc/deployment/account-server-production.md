# Account Server production deployment runbook

Status: operational guidance for the current 0.4.0 account API. This is not a claim that a production deployment has been provisioned or independently audited.

## Deployment boundary

- Put the service behind a maintained HTTPS ingress/reverse proxy. Terminate public TLS there and restrict the application listener to loopback or a private network; never expose the raw service port to the public internet.
- Configure `ACCOUNT_SERVER_BIND` to a private interface reachable only by the ingress. Do not bind to `0.0.0.0` unless network policy/firewall rules make the listener private.
- The ingress must strip client-supplied forwarding headers and set its own trusted client-address metadata. The application currently uses the TCP peer address and deliberately does not trust arbitrary `X-Forwarded-For`; when a proxy is used, the in-process IP limiter therefore sees the proxy address.
- Apply distributed rate limits at the ingress/WAF before traffic reaches the service. At minimum cover registration, verification resend, password login, TOTP verification, refresh, and session-management routes. Password-login attempts are limited in shared PostgreSQL state (defaults: 8 per normalized email and 60 per TCP peer IP per 15 minutes). Only versioned HMAC-SHA256 digests are persisted. Configure `ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID` and `ACCOUNT_LOGIN_RATE_LIMIT_KEYS` on every instance; the latter is a semicolon-separated list of `key-id=64-hex-characters`. Keep old and new keys configured together on every instance for at least the 15-minute window during rotation, then remove the old key. Roll out the overlapping key ring to all instances before changing the active key; do not run old-key-only and new-key-only instances concurrently. At most three key versions may overlap. The database allows at most 10,000 active pseudonymous subject keys; capacity exhaustion fails closed. Each login request opportunistically removes up to 1,000 expired attempts and keys. Optional positive `ACCOUNT_LOGIN_EMAIL_LIMIT` and `ACCOUNT_LOGIN_IP_LIMIT` values override defaults. The password-login route fails closed with HTTP 503 if the shared store or key ring is unavailable. The limiter uses the TCP peer address; arbitrary `X-Forwarded-For` values are ignored. TOTP login-challenge issuance separately remains capped at 8 per account per 15 minutes using a PostgreSQL transaction and account-row lock.
- Enforce request-body limits at the ingress as well as the application's 16 KiB limit. Set connection, header, idle and upstream timeouts; reject malformed requests and unexpected methods.
- Use `/health/live` for liveness and `/health/ready` for readiness. Readiness verifies PostgreSQL connectivity; it does not prove SMTP delivery or key-ring correctness.

## PostgreSQL

1. Provision a dedicated database and two distinct roles: a schema-owner/migrator role and the restricted `account_runtime` role.
2. Run migrations as a controlled release/deployment step using `MIGRATOR_DATABASE_URL`. Never give the migrator credential to the long-running service.
3. Run the server with `DATABASE_URL` using only the runtime role. The runtime role must not own the schema or have DDL privileges.
4. Require encrypted database transport with certificate verification (for example PostgreSQL `sslmode=verify-full`) and restrict database network access to application and migration hosts.
5. Keep connection limits conservative and account for replicas: the sum of each instance's `ACCOUNT_DATABASE_MAX_CONNECTIONS` must stay below the database connection budget with operational headroom.
6. Back up the database on a documented schedule, encrypt backups, restrict restore permissions, and regularly perform a restore test into an isolated environment. A backup is not considered verified until restore and application-level checks succeed.

Example migration/runtime separation (replace placeholders; do not put real values in source control or shell history):

```sh
export MIGRATOR_DATABASE_URL='postgres://<migrator>:<secret>@<db-host>/<database>?sslmode=verify-full'
cargo run --locked -p amethys-account-server --bin amethys-account-migrate

export DATABASE_URL='postgres://<runtime>:<secret>@<db-host>/<database>?sslmode=verify-full'
export ACCOUNT_SERVER_BIND='127.0.0.1:8081'
export ACCOUNT_DATABASE_MAX_CONNECTIONS='10'
```

## Secrets and cryptographic keys

Inject secrets from a secret manager at runtime. Never commit them, print them, include them in diagnostics, or pass them as command-line arguments.

Required for account registration and initial MFA setup:
- `MFA_TOTP_KEYS`: semicolon-separated `version=64_hex_characters` key entries (32 bytes per key).
- `MFA_TOTP_ACTIVE_KEY_VERSION`: the version used to encrypt newly enrolled TOTP seeds.
- `ACCOUNT_SMTP_HOST`, `ACCOUNT_SMTP_PORT`, `ACCOUNT_SMTP_USERNAME`, `ACCOUNT_SMTP_PASSWORD`, `ACCOUNT_SMTP_FROM`, and `ACCOUNT_PUBLIC_BASE_URL`.

The public base URL must be HTTPS outside localhost development. SMTP uses implicit TLS on port 465 and mandatory STARTTLS on other ports. Use a provider account restricted to transactional mail and monitor delivery failures without logging message bodies, bearer proofs, credentials, or remote SMTP diagnostics.

### TOTP key rotation

- Create a new random 32-byte key in the secret manager and assign a new, unique version.
- Deploy a key ring containing the new key and every previous key still needed to decrypt existing TOTP credentials; set the new version as active.
- Verify new enrollments and logins before proceeding.
- The current implementation does not provide an automated re-encryption/retirement workflow. Therefore **do not remove old key versions** while any database row may still be encrypted with them. Retiring a key requires a separately designed, tested migration that decrypts and re-encrypts all affected rows, handles rollback, and verifies counts before the old key is removed.
- Keep encrypted database backups and the corresponding historical key versions under separate access controls. A database restore without its required key versions cannot decrypt TOTP credentials.

Rotate SMTP and database credentials through the secret manager using an overlap window where supported. Verify service readiness and a synthetic non-production authentication flow after rotation. Never reuse TOTP encryption keys as database, SMTP, signing, or application secrets.

## Logging, monitoring and incident response

- Collect structured service logs centrally with access controls and retention limits. Treat logs as sensitive operational data.
- Never log passwords, access/refresh/pre-auth tokens, email-verification or onboarding proofs, TOTP seeds/codes, provisioning URIs, authorization headers, SMTP credentials, database URLs, or raw request bodies.
- Alert on repeated authentication failures, rate-limit responses, unexpected 5xx rates, database pool exhaustion, readiness failures, SMTP delivery failures, and unusual session revocation/refresh-replay activity.
- Keep request IDs for correlation, but do not correlate them by embedding account identifiers or secrets in log messages.
- Define an incident process to revoke affected sessions, rotate exposed credentials/keys where possible, preserve restricted forensic evidence, notify affected users when required, and assess legal notification obligations.

## Release procedure

1. Review the exact commit and migration diff. Confirm migrations are backward-compatible with the currently running version or schedule a coordinated maintenance window.
2. Run formatting, Clippy, unit tests, PostgreSQL integration tests, desktop tests, package builds, and CodeQL on the exact release commit.
3. Apply migrations with the migrator identity as a separate step; verify migration completion and runtime-role privileges.
4. Deploy the application with runtime-only credentials and private listener binding.
5. Wait for readiness, verify liveness/readiness through the ingress, then run a synthetic account flow in a non-production environment. Do not create real user accounts as a smoke test.
6. Monitor error rates, database connectivity, SMTP delivery, and authentication throttling during rollout. Keep a rollback plan that accounts for schema compatibility; do not blindly roll back destructive migrations.

## Current implementation limits

The password-login limiter is shared through PostgreSQL, but does not replace distributed edge controls or route-specific protections on registration, email verification, MFA verification, refresh, and session-management endpoints. External secret-manager/KMS integration, automated TOTP-key re-encryption, and a complete cross-process HTTP end-to-end account-flow test are not yet implemented. Recovery-code login (`POST /api/v1/auth/mfa/recovery/verify`) and authenticated recovery-code regeneration (`POST /api/v1/auth/mfa/recovery-codes`) are exposed; regeneration requires recent MFA and returns the replacement codes once. Password reset, WebAuthn, authenticated MFA factor enrollment/revocation, device management, and profile routes are not exposed by the current API. Do not advertise these as available.
