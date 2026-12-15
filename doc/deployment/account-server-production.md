# Account Server production deployment runbook

Status: operational guidance for the current 0.4.0 account API. This is not a claim that a production deployment has been provisioned or independently audited.

## Planned hostnames and home-hosted ingress

The domain has not yet been acquired; these are planned names, not active DNS
records. The intended split is:
- `amethys-launcher.likounsee.com`: public presentation website.
- `amethys-launcher-api.likounsee.com`: account API and account verification/reset pages, hosted
  on the home server.
- Oracle Cloud is not in the API request path; it is reserved for outbound SMTP
  relay duty only.

The request path is desktop/browser HTTPS → Cloudflare edge/WAF → outbound
Cloudflare Tunnel initiated by the home server → `http://caddy:80` on the private
Docker tunnel network → local account API/PostgreSQL. No inbound port on the
home router is opened. TLS terminates at Cloudflare; the origin hop from
`cloudflared` to Caddy is private HTTP. Caddy's site addresses stay explicitly
`http://...` and distinguish the site hostname from the API hostname.

After purchasing the domain and configuring both Cloudflare Tunnel public
hostnames to target `http://caddy:80`, set these non-secret values in the
protected `.env`:

```dotenv
AMETHYS_SITE_DOMAIN=amethys-launcher.likounsee.com
AMETHYS_API_DOMAIN=api.likounsee.com
ACCOUNT_PUBLIC_BASE_URL=https://amethys-launcher-api.likounsee.com
WEBAUTHN_RP_ID=api.likounsee.com
WEBAUTHN_RP_ORIGIN=https://amethys-launcher-api.likounsee.com
```

Keep the presentation site, account API and payment origins separate. Configure
the WebAuthn RP ID before the first passkey enrollment; changing it later requires
a planned credential migration.

## Deployment boundary

- Put the service behind a maintained HTTPS ingress/reverse proxy. Terminate public TLS there and restrict the application listener to loopback or a private network; never expose the raw service port to the public internet.
- Configure `ACCOUNT_SERVER_BIND` to a private interface reachable only by the ingress. Do not bind to `0.0.0.0` unless network policy/firewall rules make the listener private.
- The ingress must strip client-supplied forwarding headers and set its own trusted client-address metadata. The application currently uses the TCP peer address and deliberately does not trust arbitrary `X-Forwarded-For`; when a proxy is used, the application therefore cannot identify individual client IPs.
- Apply distributed rate limits at the ingress/WAF before traffic reaches the service. At minimum cover registration, verification resend, password-reset request/confirmation, password login, TOTP verification and factor enrollment/revocation, refresh, and session-management routes. Password-login attempts are limited in shared PostgreSQL state (defaults: 8 per normalized email and 60 per TCP peer IP per 15 minutes). In a reverse-proxy deployment, set `ACCOUNT_LOGIN_IP_LIMIT=0` unless trusted client-IP extraction is explicitly configured; otherwise the shared proxy address would become one global bucket and could throttle unrelated users. With the IP dimension disabled, the ingress/WAF must enforce per-client IP and route limits. Only versioned HMAC-SHA256 digests are persisted. Configure `ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID` and `ACCOUNT_LOGIN_RATE_LIMIT_KEYS` on every instance; the latter is a semicolon-separated list of `key-id=64-hex-characters`. Keep old and new keys configured together on every instance for at least the 15-minute window during rotation, then remove the old key. Roll out the overlapping key ring to all instances before changing the active key; do not run old-key-only and new-key-only instances concurrently. At most three key versions may overlap. The database allows at most 10,000 active pseudonymous subject keys; capacity exhaustion fails closed. Each login request opportunistically removes up to 1,000 expired attempts and keys. `ACCOUNT_LOGIN_EMAIL_LIMIT` must be positive; `ACCOUNT_LOGIN_IP_LIMIT` may be zero to disable the app-level peer-IP dimension, or positive to enforce a TCP-peer threshold. The password-login route fails closed with HTTP 503 if the shared store or key ring is unavailable. The limiter uses the TCP peer address; arbitrary `X-Forwarded-For` values are ignored. TOTP login-challenge issuance separately remains capped at 8 per account per 15 minutes using a PostgreSQL transaction and account-row lock.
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
- `MFA_TOTP_KEYS`: semicolon-separated `version=64_hex_characters` entries for the environment provider, or `version=vault:vN:...` wrapped DEKs when `ACCOUNT_KEY_PROVIDER=vault-transit` is enabled (32-byte plaintext per key).
- `MFA_TOTP_ACTIVE_KEY_VERSION`: the version used to encrypt newly enrolled TOTP seeds and short-lived refresh receipts. Retain every previous key version while any TOTP ciphertext or unexpired refresh receipt still depends on it; refresh receipts remain decryptable for 24 hours.
- `ACCOUNT_SMTP_HOST`, `ACCOUNT_SMTP_PORT`, `ACCOUNT_SMTP_USERNAME`, `ACCOUNT_SMTP_PASSWORD`, `ACCOUNT_SMTP_FROM`, and `ACCOUNT_PUBLIC_BASE_URL`. In the home-hosted Compose deployment, these are supplied through `SMTP_RELAY_HOST`, `SMTP_RELAY_PORT` (587), `SMTP_RELAY_USERNAME`, and `SMTP_RELAY_PASSWORD`. The home server submits only email over outbound STARTTLS to the Oracle relay; Oracle alone makes outbound TCP 25 connections to recipient MX servers. API, database and launcher traffic never pass through Oracle.
- `ACCOUNT_MAIL_ENCRYPTION_KEYS` and `ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION`: an independent 32-byte, versioned mail key ring for encrypting queued email payloads and computing keyed HMAC digests for six-digit verification codes. Never reuse `MFA_TOTP_KEYS`; retain old versions while any pending/leased outbox rows depend on them. Entries may be raw hex with the environment provider or Vault Transit ciphertext with the Vault provider.

The public base URL must be HTTPS outside localhost development. SMTP uses implicit TLS on port 465 and mandatory STARTTLS on other ports.

### External key provider: HashiCorp Vault Transit

The account server includes a Vault Transit adapter for unwrapping versioned application DEKs at startup.

- Set `ACCOUNT_KEY_PROVIDER=vault-transit`, `VAULT_ADDR=https://vault.example.com`, `VAULT_TRANSIT_KEY=amethys-account-dek` and inject a short-lived `VAULT_TOKEN` from Vault Agent auto-auth or an equivalent workload-identity flow. `VAULT_NAMESPACE` is optional.
- Install the Vault CA in the host trust store. The client uses TLS/system roots, rejects remote HTTP, disables redirects, enforces bounded timeouts and never logs the Vault token or plaintext.
- Grant the account workload only `update` on `transit/decrypt/amethys-account-dek`. It does not need Transit encrypt, rotate or key-management permissions. Operators create/wrap 32-byte DEKs through the controlled Vault process and inject the resulting `vault:vN:...` values through the secret manager.
- The provider is used for both TOTP/refresh-receipt keys and the independent mail-outbox key ring. The legacy environment-hex provider remains available for development.
- Vault Transit master-key rotation and application DEK rotation are separate. Vault can decrypt old Transit ciphertext versions; application DEK rotation is performed by the account server's bounded database re-encryption worker.

Do not store Vault tokens in source control, deployment images, command-line arguments or long-lived static manifests. Use a provider account restricted to transactional mail and monitor delivery failures without logging message bodies, bearer proofs, credentials, or remote SMTP diagnostics.

### TOTP key rotation

The same versioned key ring encrypts refresh-rotation receipts. Keep old key versions available on every server instance for at least 24 hours after the last receipt encrypted with them; a rolling deployment must not leave instances unable to decrypt receipts produced by another instance.


- Create a new random 32-byte key in the secret manager and assign a new, unique version.
- Deploy a key ring containing the new key and every previous key still needed to decrypt existing TOTP credentials; set the new version as active.
- Verify new enrollments and logins before proceeding.
- A bounded online worker re-encrypts TOTP credentials and pending mail-outbox payloads to the active application key in batches of 100 using row locks and `SKIP LOCKED`. Keep old versions configured on every instance until the worker reports no remaining ciphertext for that version, refresh receipts have expired (24 hours), and backup retention no longer requires the key. Unknown/failed key versions are left intact; do not remove a retiring key based only on a successful deployment.
- Keep encrypted database backups and the corresponding historical key versions under separate access controls. A database restore without its required key versions cannot decrypt TOTP credentials.

Rotate SMTP and database credentials through the secret manager using an overlap window where supported. Verify service readiness and a synthetic non-production authentication flow after rotation. Never reuse TOTP encryption keys as database, SMTP, signing, or application secrets.

## Durable mail outbox operations

- Monitor the age/count of pending and processing rows, lease expirations, retry attempts and dead-letter volume. The worker logs only aggregate batch failures/counts; never log recipients, tokens, ciphertext or SMTP message bodies.
- Delivery is at-least-once. A message accepted by SMTP immediately before a worker crash may be sent again after lease expiry; email proof consumption remains one-time.
- The worker leases rows for 90 seconds, processes batches of at most 20, retries transient failures with bounded exponential backoff (maximum 12 attempts), and dead-letters permanent failures or proofs that expire before delivery. Delivered and dead-letter rows have encrypted payloads erased and metadata purged after 30 days.
- Keep every old `ACCOUNT_MAIL_ENCRYPTION_KEYS` version available to every instance until no pending/processing outbox row references it. Rotate by deploying overlapping old/new keys everywhere, switching the active version, observing outbox references, and only then removing the old key.
- Alert on dead-letter growth and oldest pending-message age. A dead-letter row contains only bounded metadata and no encrypted token payload; manual redrive requires issuing a new proof rather than replaying an expired one.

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

The password-login limiter is shared through PostgreSQL, but does not replace distributed edge controls or route-specific protections on registration, email verification, MFA verification, refresh, and session-management endpoints. Vault Transit startup unwrapping and bounded application-key rotation are implemented; AWS KMS/Azure Key Vault adapters and automated DEK provisioning/secret-manager publication remain unimplemented. Email proofs are durably queued in PostgreSQL and encrypted with a dedicated application key ring; SMTP delivery is at-least-once, with leases, bounded retries and dead-letter handling. A crash after SMTP acceptance but before acknowledgement may cause duplicate mail. The HTTP end-to-end suite uses a capture-only mail adapter and does not validate delivery through a real SMTP provider. Recovery-code login (`POST /api/v1/auth/mfa/recovery/verify`) and authenticated recovery-code regeneration (`POST /api/v1/auth/mfa/recovery-codes`) are exposed; regeneration requires recent MFA and returns the replacement codes once. WebAuthn passkey enrollment/list/revocation and password-plus-passkey second-factor login are exposed when RP settings are configured; TOTP remains the required fallback. Profile and email-change routes are also exposed. Account deletion remains unsupported until the retention and legal-hold policy is approved.


## Go-live acceptance checklist

Complete this checklist against the exact release candidate and the real staging topology. Record the deployment revision, ingress/WAF policy revision, test date, operator and evidence in the deployment record. A green CI run alone does not satisfy these checks.

### 1. Network and proxy boundary

- [ ] The account service binds to loopback or a private interface; the public internet cannot route to its TCP port.
- [ ] Only the ingress/security gateway can reach the service listener. Verify from a separate network segment that a direct connection to the service address and port fails.
- [ ] Public traffic uses HTTPS with a valid certificate; HTTP is redirected or rejected according to the platform's standard policy.
- [ ] The ingress removes client-supplied `Forwarded`, `X-Forwarded-For`, `X-Real-IP`, and vendor-specific client-IP headers, then writes its own trusted metadata.
- [ ] Confirm the application still sees the ingress as its TCP peer. Do not assume the app-level IP limiter sees the original client address: it does not parse forwarded headers.
- [ ] Ingress/WAF applies distributed controls using its trusted client identity, independently of the PostgreSQL password-login limiter.

### 2. Route protections

Apply edge limits and abuse monitoring to each route family. Choose thresholds from expected traffic and abuse modelling; do not copy the password-login defaults to unrelated endpoints.

| Route family | Required edge controls |
| --- | --- |
| `POST /api/v1/accounts` | Per-IP and global registration limits; bot/abuse detection; alert on bursts |
| `POST /api/v1/accounts/email/resend` | Per-IP and per-destination limits; cooldown; protect SMTP spend |
| `POST /api/v1/accounts/email/verify` | Per-IP limits at ingress plus the app's per-normalized-email attempt bucket (8 attempts / 15 min); reject malformed/oversized requests |
| `POST /api/v1/accounts/mfa/totp/bootstrap`, `/begin`, `/confirm` | Per-IP limits and strict body limits; alert on repeated failures |
| `POST /api/v1/auth/login` | Edge per-client limit plus application PostgreSQL limits (default 8/email and 60/TCP-peer-IP per 15 min) |
| `POST /api/v1/auth/mfa/totp/verify`, `/recovery/verify` | Per-client and per-challenge limits; alert on repeated invalid proofs |
| `POST /api/v1/auth/refresh` | Per-client limits; detect refresh-token replay and unusual bursts |
| `POST /api/v1/auth/logout`, `/mfa/totp/reauthenticate`, `/mfa/recovery-codes` | Per-client limits; stricter monitoring for security-sensitive actions |
| `GET /api/v1/auth/mfa/factors`, `GET /api/v1/sessions`, `DELETE /api/v1/sessions/{session_id}`, `POST /api/v1/sessions/revoke-others` | Authenticated-route limits; monitor enumeration and repeated revocation attempts |

- [ ] The edge enforces request-body limits no larger than the application's 16 KiB limit for JSON API requests, unless a route-specific reviewed exception is introduced.
- [ ] Configure connection, header, idle and upstream timeouts, concurrent request limits, and allowed HTTP methods.
- [ ] Ensure rate-limit responses do not disclose whether an account/email exists. Do not log request bodies, authorization headers, tokens, MFA codes or email proofs.

### 3. Secrets and database

- [ ] `DATABASE_URL` uses the restricted `account_runtime` role; `MIGRATOR_DATABASE_URL` is available only to the controlled migration job.
- [ ] PostgreSQL TLS certificate verification is enabled; database network access is restricted to the service and migration hosts.
- [ ] All replicas receive the same active `ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID` and overlapping `ACCOUNT_LOGIN_RATE_LIMIT_KEYS`. Verify values are injected from the secret manager without printing them.
- [ ] HMAC rotation is rehearsed: deploy old+new key versions to every replica first, wait at least the 15-minute rate-limit window, then switch the active key and only later remove the old key. Never run old-only and new-only replicas concurrently.
- [ ] `MFA_TOTP_KEYS` retains every historical key needed to decrypt existing TOTP rows. Do not remove a TOTP key until a separately tested re-encryption/retirement migration proves no rows or retained backups need it.
- [ ] SMTP credentials and `ACCOUNT_PUBLIC_BASE_URL` are configured; public URL is HTTPS and SMTP uses TLS/STARTTLS as documented.
- [ ] `WEBAUTHN_RP_ID`, `WEBAUTHN_RP_ORIGIN` and `WEBAUTHN_RP_NAME` are configured together. The RP ID is fixed before first enrollment, the origin is HTTPS, and staging uses the exact production hostname/origin policy.
- [ ] Vault Transit unwrap is tested in staging with the actual workload token/policy and trusted CA; confirm the runtime identity has decrypt-only access.
- [ ] Both old/new application DEKs are configured on every replica during rotation; the online worker completes migration before any old key is removed.
- [ ] Passkey registration and assertion are tested with Windows Hello, a roaming security key and a synced passkey provider; confirm UV, replay rejection, credential revocation and TOTP fallback.
- [ ] Database connection budget includes all replicas and operational headroom.
- [ ] A backup has been restored into an isolated environment and application-level checks have passed.

### 4. Staging smoke and failure tests

Run only with synthetic accounts and a non-production mail sink/provider.

- [ ] Through the public staging ingress, verify liveness and readiness; confirm readiness fails when PostgreSQL is unavailable and recovers after service restoration.
- [ ] Complete registration, email verification, first TOTP enrollment, password login, TOTP login, recovery-code login, refresh rotation, logout and session revocation.
- [ ] Verify sensitive responses (onboarding token, TOTP provisioning URI and recovery codes) are not cached by browser, CDN or proxy.
- [ ] Verify malformed JSON, unsupported methods and bodies over 16 KiB are rejected at the edge/application boundary.
- [ ] From an untrusted client, spoof forwarding headers and verify they do not change the trusted edge identity or bypass edge limits.
- [ ] Exceed each configured edge threshold and verify throttling is consistent across at least two service replicas.
- [ ] Exhaust or disable PostgreSQL in staging and verify password login fails closed with the documented 503 behavior; no process-local fallback is accepted.
- [ ] Verify alerting for 429/503 bursts, readiness failures, DB pool exhaustion, SMTP delivery failures and refresh-token replay.
- [ ] Confirm logs contain request IDs and operational events but no credentials, tokens, raw email proofs, TOTP material or raw request bodies.

### 5. Release and rollback evidence

- [ ] Record the exact source commit, migration set, CI run URLs, ingress/WAF policy version, secret versions (IDs only, never values), database backup ID and operator.
- [ ] Apply migrations as a separate controlled step and verify the runtime role still has no DDL privileges.
- [ ] Deploy gradually; monitor 5xx/429 rates, latency, DB pool saturation, SMTP delivery and authentication failures.
- [ ] Document rollback criteria and rehearse rollback against the migration compatibility plan. Do not blindly roll back across destructive schema changes.
- [ ] Keep the issue open until every applicable checkbox has evidence attached.

**Release gate:** do not expose account routes to public users until sections 1–4 have passed in staging and the operational owner has accepted the rollback plan. This checklist is a deployment procedure, not evidence that any production infrastructure has already passed it.


## WebAuthn passkeys

- The service supports passkey enrollment and password-plus-passkey authentication only when all three RP settings are configured. Missing all three disables passkeys; partial/invalid configuration prevents startup.
- Treat `WEBAUTHN_RP_ID` as immutable once credentials exist. A domain migration needs a planned credential re-enrollment strategy.
- The `webauthn-rs` ceremony state is stored only server-side in PostgreSQL, bound to the account and a five-minute, one-use challenge. Do not export it to browser storage, cookies, logs or analytics.
- The desktop/web client must pass the browser's WebAuthn credential response through unchanged. It must not synthesize authenticator fields or reuse challenge responses.
- Staging must test Windows Hello, platform authenticators, roaming security keys and at least one synced passkey provider. Confirm user verification and backup/counter updates.
- The last active MFA factor cannot be revoked. Confirm a second active factor exists before passkey removal.

## Account email changes and profile

- The email-change request and confirmation endpoints require a fresh MFA timestamp from the authenticated server-side session (maximum age: five minutes); client-supplied timestamps are never accepted.
- The verification proof is delivered only to the proposed new address. The API does not return the proof. Only its SHA-256 digest is persisted, it expires after 30 minutes, and successful confirmation retains the current session while revoking all other sessions.
- Apply ingress/WAF IP and per-account rate limits to both email-change endpoints. The in-process subject limiter is defense-in-depth and is not shared across replicas.
- The profile currently stores only an optional display name alongside the verified email and account creation time. Do not add sensitive profile attributes without a documented purpose, retention period and export/deletion behavior.
- Account deletion is deliberately not exposed until a retention policy is approved. A production policy must specify the deletion grace period, treatment of security/audit events, backup expiration, abuse-prevention records, legal holds and any future payment records before implementing a purge worker.
