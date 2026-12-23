# Amethys Account Server

0.4.0 account backend foundation. This service is separate from the launcher's local Core and SQLite library.

## Requirements

- Rust stable (the repository toolchain file selects the current stable channel).
- PostgreSQL.
- Two PostgreSQL connection strings with different roles:
  - `MIGRATOR_DATABASE_URL`: schema owner/migration role, used only by the migration command.
  - `DATABASE_URL`: restricted `account_runtime` role, used by the HTTP service.

Do not use the schema-owner credential as the runtime database credential.

## Apply migrations

Run from the repository root:

```powershell
$env:MIGRATOR_DATABASE_URL = "postgres://migration_user:password@localhost/amethys"
cargo run -p amethys-account-server --bin amethys-account-migrate
```

The migration command is explicit and separate from server startup. Create the `account_runtime` PostgreSQL role before applying migrations; migration `0004` grants it only application-table SELECT/INSERT/UPDATE/DELETE and schema USAGE, while preserving the absence of DDL privileges. Production migrations must run in a controlled deployment step.

## Run the server

```powershell
$env:DATABASE_URL = "postgres://account_runtime:password@localhost/amethys"
$env:ACCOUNT_SERVER_BIND = "127.0.0.1:8081"
$env:ACCOUNT_DATABASE_MAX_CONNECTIONS = "10"
cargo run -p amethys-account-server
```

Configuration:
- `DATABASE_URL` is required.
- `ACCOUNT_SERVER_BIND` defaults to `127.0.0.1:8081`.
- `ACCOUNT_DATABASE_MAX_CONNECTIONS` defaults to `10` and must be positive.
- `ACCOUNT_PROFILE_ASSET_DIR` defaults to `./data/profile-assets`; it must point to persistent server storage mounted across restarts and included in backups.
- `RUST_LOG` controls tracing; it defaults to `info`.
- `ACCOUNT_KEY_PROVIDER` (optional): `environment` by default, or `vault-transit` to unwrap app DEKs from Vault at startup. `MFA_TOTP_KEYS` (optional): semicolon-separated `version=64_hex_characters` entries with the environment provider, or `version=vault:vN:...` wrapped keys with Vault Transit. Each unwrapped key is exactly 32 bytes.
- `MFA_TOTP_ACTIVE_KEY_VERSION` (required when `MFA_TOTP_KEYS` is set): version used to encrypt new TOTP secrets and short-lived refresh receipts. Retain every previous key version while any TOTP ciphertext or unexpired refresh receipt still depends on it; refresh receipts remain decryptable for 24 hours.
- `ACCOUNT_MAIL_ENCRYPTION_KEYS` and `ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION` (required when SMTP is configured): a separate versioned 256-bit key ring used to encrypt queued email payloads and compute keyed HMAC digests for six-digit verification codes. Entries use raw 64-character hex with the environment provider or Vault Transit ciphertext with the Vault provider. Keep every old key version until all pending/leased outbox messages using it have been delivered or dead-lettered; never reuse the MFA key ring.
**Verification-code key rotation:** email-code HMACs use the active mail key version, while the proof table does not record a key version. Rotating `ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION` therefore invalidates any still-live verification codes created with the previous active key. Rotate only with a planned expiry/re-send window (codes expire after 30 minutes), or introduce a stored proof-key version before requiring seamless rotation. Keep the old key for decrypting queued outbox payloads as documented below.

- Account email delivery is enabled only when all of `ACCOUNT_SMTP_HOST`, `ACCOUNT_SMTP_PORT`, `ACCOUNT_SMTP_USERNAME`, `ACCOUNT_SMTP_PASSWORD`, `ACCOUNT_SMTP_FROM`, and `ACCOUNT_PUBLIC_BASE_URL` are configured. SMTP transport requires TLS (implicit TLS on port 465, mandatory STARTTLS on other ports); public base URL must use HTTPS except localhost development. Secrets must be injected by a secret manager and never committed. Email delivery additionally requires the independent `ACCOUNT_MAIL_ENCRYPTION_KEYS` and `ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION` ring; registration also requires `MFA_TOTP_KEYS` and `MFA_TOTP_ACTIVE_KEY_VERSION`. If SMTP or the mail encryption ring is missing, public email endpoints return service unavailable. Port 465 uses implicit TLS; other configured ports use mandatory STARTTLS.

### Vault Transit key provider

For deployments using HashiCorp Vault Transit, set `ACCOUNT_KEY_PROVIDER=vault-transit`, `VAULT_ADDR` (HTTPS), `VAULT_TOKEN` (short-lived token injected by Vault Agent), `VAULT_TRANSIT_KEY`, and optionally `VAULT_NAMESPACE`. Configure each app-key ring as `version=vault:vN:...` rather than raw hex. The service calls only the Transit decrypt endpoint at startup, uses TLS/system trust roots, rejects remote HTTP, disables redirects, bounds response sizes/timeouts and zeroizes token/plaintext buffers. Grant the runtime identity only `update` on `transit/decrypt/<key>`; it does not need Transit encrypt or key-management permissions. The raw-hex environment provider remains the default for development and backward compatibility.

Operators wrap 32-byte DEKs through Vault Transit and inject the returned ciphertext through the deployment secret manager. To rotate an app DEK, add a new wrapped version to every replica, set the active version, wait for the bounded online rotation worker to migrate TOTP/mail ciphertext and for refresh receipts/backups to age out, then remove the retiring app key. Keep old Vault Transit master-key versions available until all wrapped DEKs and backups no longer require them. Vault Transit master-key rotation is separate from application DEK rotation.

Example format (replace placeholders using a secret manager; never commit real keys):

```powershell
$env:MFA_TOTP_ACTIVE_KEY_VERSION = "key-2026-01"
$env:MFA_TOTP_KEYS = "key-2026-01=<64 hex characters>;key-2025-12=<64 hex characters>"
$env:ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION = "mail-2026-01"
$env:ACCOUNT_MAIL_ENCRYPTION_KEYS = "mail-2026-01=<64 hex characters>;mail-2025-12=<64 hex characters>"
```

The TOTP key ring is optional for health checks and password-challenge creation, but required to verify a TOTP login. If configured, it is parsed at startup and retained in memory; malformed or incomplete configuration aborts startup. Supply values through deployment secret injection, never source control or logs. A bounded online rotation worker re-encrypts TOTP credentials and queued email proofs to the active version in batches of 100 using row locks and `SKIP LOCKED`. Refresh receipts are short-lived (24 hours) and expire naturally. Vault Transit unwrap support is available through `ACCOUNT_KEY_PROVIDER=vault-transit`; AWS KMS/Azure Key Vault adapters and automated DEK provisioning/secret-manager publication remain unimplemented.

## Durable email delivery

Email proofs are encrypted with XChaCha20-Poly1305 using a dedicated mail key ring and an outbox-row-specific associated-data context. Proof creation and outbox insertion commit or roll back together. The worker claims batches of at most 20 messages with `FOR UPDATE SKIP LOCKED`, uses a 90-second lease for crash recovery, retries transient SMTP failures with bounded exponential backoff, dead-letters after 12 attempts or proof expiry, and erases encrypted payloads after delivery or terminal failure. Delivered/dead metadata is purged in bounded batches after 30 days. Delivery is at-least-once: a crash after the SMTP server accepts a message but before the database acknowledgement can cause a duplicate. The worker runs continuously in the server and each request also kicks a bounded batch so test and low-traffic deployments are serviced promptly. A bounded background rotation worker re-encrypts pending/processing proofs to the active mail key; never remove an old mail key until rotation has completed and no queued rows reference it.

## HTTP API currently exposed

The complete versioned HTTP contract is maintained in [OpenAPI 3.1](../../doc/api/account-openapi.yaml). It documents request/response schemas, bearer authorization, sensitive no-store responses and stable error envelopes.

All API routes are under `/api/v1`. The service currently exposes:

- `POST /accounts`: creates a pending account and queues a one-time email verification message in the same PostgreSQL transaction. Invalid email syntax returns `400 ACCOUNT_REGISTRATION_INVALID`; duplicate, unknown, and otherwise ineligible addresses receive the same generic registration response to avoid revealing account existence.
- `POST /accounts/email/resend`: rotates the pending account email proof and queues a replacement message, with the same generic response for unknown, verified, or eligible addresses.
- `POST /accounts/email/verify`: accepts `{ email, code }`, validates the six-digit one-time email code, and returns a short-lived onboarding token. The code is generated by the home-hosted account service, stored as a keyed HMAC digest, rate-limited per email address, and encrypted in the durable outbox until SMTP delivery.
- `POST /accounts/mfa/totp/bootstrap`: re-issues an expired or lost onboarding token after verifying the password of the email-verified pending account; previous bootstrap tokens are invalidated.
- `POST /accounts/mfa/totp/begin`: creates the first pending TOTP factor using only that onboarding token and returns a sensitive `otpauth://` URI with `Cache-Control: no-store`.
- `POST /accounts/mfa/totp/confirm`: validates the first TOTP code and atomically activates the factor and account.
- `POST /auth/login`: verifies the password and creates five-minute TOTP and, when codes exist, recovery pre-authentication challenges.
- `POST /auth/mfa/totp/verify`: consumes the challenge and a valid TOTP step, then creates the authenticated session.
- `POST /auth/mfa/recovery/verify`: consumes a one-time recovery code and its matching login challenge in the same transaction that creates the session.
- `POST /auth/mfa/recovery-codes`: replaces the ten recovery codes after a fresh MFA step-up; returns plaintext codes once with `Cache-Control: no-store`.
- `POST /auth/password/change`: changes the password after verifying the current password and a fresh TOTP step-up; atomically revokes every other active session.
- `POST /auth/email/change/request`: starts an email change after recent MFA and queues a one-time proof to the new address. It always returns the same accepted response for available and unavailable addresses; the existing address remains active until confirmation.
- `POST /auth/email/change/confirm`: consumes the email-change proof after another recent-MFA check; retains the current session and revokes every other active session.
- `GET /account/profile`: returns the authenticated account email, optional display name and creation time with no-store caching.
- `PATCH /account/profile`: updates the account display name (1–80 printable characters).
- `GET /account/social-profile`: returns the authenticated Amethys-native social profile, privacy settings and avatar/banner asset keys.
- `PUT /account/social-profile`: updates the social handle, biography, profile/activity visibility and presence/activity switches. Handle changes are limited to one every 30 days and unique case-insensitively.
- `GET /profiles/{handle}`: reads a public profile or a friends-only profile for an accepted Amethys friend; private profiles remain owner-only.
- `GET /account/friends`: lists accepted Amethys friendships.
- `GET /account/friend-requests`: lists incoming and outgoing pending requests.
- `POST /account/friends/{handle}`: sends a request or accepts a reciprocal pending request.
- `POST /account/friends/{handle}/accept` and `/decline`: accept or decline an incoming request.
- `DELETE /account/friends/{handle}`: removes an accepted friend or cancels an outgoing request.
- `POST /account/friends/{handle}/block` and `/unblock`: manage caller-owned blocks. Friend mutations are throttled.
- `GET /auth/mfa/factors`: lists the authenticated account's active TOTP factor metadata with `Cache-Control: no-store`.
- `POST /auth/mfa/totp/reauthenticate`: verifies a fresh TOTP step for the current session, enabling sensitive session operations; the response uses `Cache-Control: no-store`.
- `POST /auth/refresh`: requires a UUID `Idempotency-Key` header and atomically rotates a refresh token. The same old token plus the same key returns the exact same encrypted, 24-hour receipt after an ambiguous response loss, including the server-issued ID for the next rotation. The client must persist that next ID alongside the successor refresh token; a different key remains a replay and revokes the session.
- `POST /auth/logout`: revokes the current bearer session, including when recent MFA has expired.
- `GET /sessions`: lists active sessions for the authenticated account with `Cache-Control: no-store`.
- `DELETE /sessions/{session_id}`: revokes a session after recent MFA reauthentication.
- `POST /sessions/revoke-others`: revokes other sessions after recent MFA reauthentication and returns its result with `Cache-Control: no-store`.
- `GET /security/events`: returns a bounded, account-scoped timeline of account and session security events; supports `limit` (1–100) and `before_unix` pagination, and always uses `Cache-Control: no-store`.

Bearer identity is resolved only from the access token; clients cannot provide account IDs or MFA timestamps. Responses use stable error codes and opaque request IDs. Request bodies are capped at 16 KiB. Registration, email verification, MFA bootstrap/verification and sensitive account operations also have bounded per-subject in-process throttles; they intentionally do not use the TCP peer as a shared IP bucket because that peer is the reverse proxy in a proxied deployment. Apply distributed IP- and route-based limits at the trusted ingress/WAF for these endpoints; the local guards are defense-in-depth, not a cross-replica control. Password login uses a shared PostgreSQL rolling-window limiter (default: 8 attempts per normalized email and 60 per TCP peer IP per 15 minutes). Email and IP identifiers are stored only as versioned HMAC-SHA256 digests; raw identifiers are never persisted by the limiter. Requests are serialized by transaction-scoped advisory locks, and blocked attempts are recorded. If PostgreSQL or the HMAC key ring is unavailable, password login fails closed with `AUTH_RATE_LIMIT_UNAVAILABLE` (503), never falling back to a process-local counter. Configure `ACCOUNT_LOGIN_RATE_LIMIT_ACTIVE_KEY_ID` and `ACCOUNT_LOGIN_RATE_LIMIT_KEYS` (`key-id=64-hex-characters`, semicolon-separated); optionally override the email threshold with positive `ACCOUNT_LOGIN_EMAIL_LIMIT` and the peer-IP threshold with non-negative `ACCOUNT_LOGIN_IP_LIMIT`. Set `ACCOUNT_LOGIN_IP_LIMIT=0` behind a reverse proxy unless the application has a separately configured, trusted client-IP extraction mechanism; this disables only the app-level peer-IP dimension, so the ingress/WAF must enforce per-client IP limits. During HMAC rotation, deploy every active/previous key to every instance for at least 15 minutes before removing the previous key; mixed old/new instances continue sharing the old digest during this overlap. The key ring accepts at most three overlapping versions, and the database bounds active pseudonymous subject keys to 10,000; reaching that capacity fails closed with HTTP 503 rather than silently dropping protection. Each login transaction opportunistically deletes up to 1,000 expired attempt rows and 1,000 expired key rows. Non-sensitive debug events expose only whether the email/IP dimensions caused a block. The service uses the TCP peer address and does not trust arbitrary forwarded headers, so configure trusted-proxy IP controls at the ingress and keep edge/WAF protection enabled. Separately, TOTP login-challenge issuance is limited to 8 challenges per account in a 15-minute PostgreSQL window and is shared across instances.

WebAuthn passkeys are now supported as an additional password-login factor and can be enrolled, listed and revoked through authenticated HTTP routes. Ceremony state is persisted server-side in PostgreSQL for five minutes and consumed once; it is never returned to the client. Passkey assertions require user verification and update the stored credential counter/backup state. The RP configuration is optional and requires all of `WEBAUTHN_RP_ID`, `WEBAUTHN_RP_ORIGIN` and `WEBAUTHN_RP_NAME`; the RP ID is a permanent credential namespace and must be chosen before users enroll. Use an HTTPS origin (HTTP is permitted only for localhost development). Account deletion remains intentionally unimplemented until the product defines a retention schedule for security audit records, billing/transaction evidence (if introduced), abuse-prevention records and user-requested erasure. The current profile contains only the verified email address, an optional display name and the account creation timestamp. Email changes require recent MFA, verification at the new address and revoke all other sessions. Email verification uses a six-digit code whose keyed HMAC digest is stored; password-reset and email-change proofs remain 256-bit opaque values with SHA-256 digests. Email verification and password-reset proofs expire after 30 minutes and onboarding proofs after 15 minutes. Email verification and password-reset proofs are placed in URL fragments so they are not sent in HTTP requests or normal access logs; the verification page must read the fragment and POST it to the API. Onboarding tokens and TOTP provisioning responses are returned with no-store caching. If the first-MFA bootstrap proof expires or is lost, the user can request a replacement using the pending account password; this invalidates prior bootstrap proofs. SMTP delivery failure is intentionally not reflected in generic registration, resend, or password-reset responses to avoid address enumeration; users can request another message. Proof creation and outbox insertion are atomic in PostgreSQL. Delivery uses an encrypted, leased outbox with bounded retries and at-least-once semantics; a crash after SMTP acceptance but before acknowledgement may cause duplicate mail, while expired proofs are dead-lettered and erased rather than sent. The email-change proof is sent to the proposed new address and is never returned by the API.

## WebAuthn passkeys

New email-verified accounts use passkeys as their first factor; TOTP is retained only for legacy accounts and optional compatibility. The verification page creates the first passkey in the browser, activates the account and returns exactly ten one-time recovery codes. Recovery codes are generated and persisted in the same transaction as account activation, stored as salted Argon2id hashes, and the plaintext is returned once only.

- `POST /api/v1/accounts/mfa/passkey/begin` accepts the one-time email-onboarding token and a display name; `/finish` validates the browser attestation, activates the account, consumes the token and creates the ten recovery codes atomically.
- The onboarding page must be served from the exact configured `WEBAUTHN_RP_ORIGIN`; do not infer this origin from the API hostname. The RP ID must be a registrable domain suffix of that origin.
- The desktop Launcher performs passkey login and enrollment in the system browser through `website/passkey-bridge.html`. Set `AMETHYS_PASSKEY_WEB_ORIGIN` in the desktop process to the exact `WEBAUTHN_RP_ORIGIN` when using a non-default origin. The bridge sends only the credential response and a one-time nonce to a loopback listener; account bearer tokens stay inside the Launcher.
- Multiple passkeys can be registered for one account. Existing authenticated enrollment, listing and individual revocation endpoints remain available; the final active factor cannot be revoked.
- Password login advertises `passkey_available`. `POST /api/v1/auth/mfa/webauthn/login/begin` starts a passkey assertion bound to the existing five-minute password challenge; `/login/finish` verifies it and atomically consumes the challenge before issuing a session. Recovery codes are an alternate one-time login factor.

Configure `WEBAUTHN_RP_ID`, `WEBAUTHN_RP_ORIGIN` and `WEBAUTHN_RP_NAME` together. The RP ID is the stable credential namespace (for example `accounts.example.com`) and must remain unchanged after first enrollment. The origin must be HTTPS in production; only localhost may use HTTP for development. Missing configuration disables passkey endpoints; partial or invalid configuration prevents startup.

- `POST /api/v1/auth/mfa/webauthn/enroll/begin` and `/enroll/finish` require a bearer session with MFA no older than five minutes.
- `GET /api/v1/auth/mfa/webauthn/factors` lists public metadata only.
- `DELETE /api/v1/auth/mfa/webauthn/factors/{credential_id}` requires recent MFA and protects the last active factor.
- Password login advertises `passkey_available`. `POST /api/v1/auth/mfa/webauthn/login/begin` starts a passkey assertion bound to the existing five-minute password challenge; `/login/finish` verifies it and atomically consumes the challenge before issuing a session.
- Registration and authentication state from `webauthn-rs` is serialized only into the private PostgreSQL challenge row, never into client storage. `webauthn-rs` is MPL-2.0; preserve its license notice in distributed dependency/source manifests. The database row is one-use and expires after five minutes. Do not expose `challenge_state` through any API or logs.
- The verifier requires user verification, applies credential counter/backup-state updates and rejects reused/expired challenges. Browser and authenticator compatibility still requires staging validation.

## Validate the account server

Run unit tests and strict Clippy checks from the repository root:

```powershell
cargo fmt --all -- --check
cargo test -p amethys-account-server --lib
cargo clippy -p amethys-account-server --all-targets -- -D warnings
```

The PostgreSQL integration suite requires a migrated test database:

```powershell
$env:TEST_DATABASE_URL = "postgres://postgres:password@localhost/amethys_test"
cargo test -p amethys-account-server --test totp_enrollment -- --ignored
cargo test -p amethys-account-server --test registration -- --ignored
cargo fmt --manifest-path apps/desktop/Cargo.toml --all -- --check
cargo test --manifest-path apps/desktop/Cargo.toml --no-default-features --test account_http_e2e -- --ignored
```

The integration suite verifies encrypted TOTP seed persistence, five-minute expiry and cleanup, recent reauthentication, concurrent activation, active-factor replay prevention, account isolation, last-factor revocation protection, secret erasure after revocation, Argon2id recovery-code storage, concurrent one-time consumption, atomic regeneration, one-time password-reset proof rotation/expiry/consumption, and security audit events. Use an isolated disposable database; the tests create and delete their own accounts.

## Health endpoints

- `GET /health/live`: process liveness; does not depend on PostgreSQL.
- `GET /health/ready`: checks the PostgreSQL connection.

The account domain also contains RFC 6238 TOTP generation/verification, operating-system CSPRNG secret generation, Base32 provisioning material, RFC-compatible otpauth URI generation with label escaping, XChaCha20-Poly1305 authenticated encryption bound to credential IDs, a versioned in-memory key ring, Argon2id password credentials, opaque rotating sessions, and PostgreSQL operations that serialize TOTP consumption against credential revocation and prevent replay. Additional TOTP enrollment and factor revocation are exposed only behind bearer authentication and recent MFA reauthentication; revocation protects the last active factor. Recovery-code generation is exposed only behind recent session MFA; login recovery atomically consumes both the challenge and code before issuing a session.


## Production deployment

See the [Account Server production deployment runbook](../../doc/deployment/account-server-production.md) for network boundaries, PostgreSQL role separation, secret injection, TOTP key rotation, backups, monitoring and release procedures. The runbook also documents current deployment limitations that must be addressed before public production exposure.

The desktop HTTP end-to-end test starts the real Axum router on loopback, injects a capture-only mail delivery adapter, and drives registration, email verification, legacy first-factor TOTP activation, desktop-client login, factor/session listing, recovery-code regeneration and login, authenticated password change, email password recovery followed by a fresh MFA login, refresh rotation and logout against the migrated PostgreSQL test database. Passkey ceremonies are separately validated in browser staging with Windows Hello, a roaming security key and a synced passkey provider. It does not contact a real SMTP provider or require desktop OS-vault availability.

Password-reset proof rotation, expiry, one-time consumption, password replacement and revocation of active sessions are covered by the PostgreSQL domain integration suite. Authenticated additional-factor enrollment and revocation, including last-factor protection, are covered by the same domain suite; the HTTP handlers and typed desktop methods are exposed separately.

The native desktop vault round-trip test is run separately on Windows Credential Manager, macOS Keychain and Linux Secret Service by `.github/workflows/desktop-vault.yml`. It verifies save/load/delete through the same `account_store` functions used by the launcher; it does not substitute a mock backend for the operating-system store.


## Docker Compose deployment

For a single Linux host, the repository includes a multi-stage image, an isolated PostgreSQL/migration/runtime topology, and Caddy-managed HTTPS:

- Copy `.env.example` to `.env`, replace every placeholder with independently generated secrets and real domain/SMTP values, then set permissions to `0600`.
- Validate with `docker compose --env-file .env config --quiet`.
- Start with `docker compose --env-file .env up --build --detach`.
- Read [the single-host deployment guide](../../doc/deployment/server-compose.md) and complete [the production go-live checklist](../../doc/deployment/account-server-production.md) before onboarding real accounts.

PostgreSQL is not published to the host. The service is reachable only through Caddy, runs without Linux capabilities and uses a persistent profile-assets volume. This is a single-host baseline; it does not provision DNS, SMTP, a WAF, an external secret manager, off-host backups or high availability.
