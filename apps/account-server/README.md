# Amethys Account Server

Initial 0.4.0 backend foundation. This service is separate from the launcher's local Core and SQLite library.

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
- `RUST_LOG` controls tracing; it defaults to `info`.
- `MFA_TOTP_KEYS` (optional): semicolon-separated `version=64_hex_characters` entries. Each key is exactly 32 bytes.
- `MFA_TOTP_ACTIVE_KEY_VERSION` (required when `MFA_TOTP_KEYS` is set): version used to encrypt new TOTP secrets. All previous versions still needed for decryption must remain in the key ring.

Example format (replace placeholders using a secret manager; never commit real keys):

```powershell
$env:MFA_TOTP_ACTIVE_KEY_VERSION = "key-2026-01"
$env:MFA_TOTP_KEYS = "key-2026-01=<64 hex characters>;key-2025-12=<64 hex characters>"
```

The key ring is optional while the service exposes only health endpoints. If configured, it is parsed at startup and retained in memory; malformed or incomplete configuration aborts startup. Supply values through deployment secret injection, never source control or logs. Re-encryption of existing rows and external KMS/secret-manager adapters are not yet implemented.

## Validate the account server

Run unit tests and strict Clippy checks from the repository root:

```powershell
cargo test -p amethys-account-server --lib
cargo clippy -p amethys-account-server --all-targets -- -D warnings
```

The PostgreSQL integration suite requires a migrated test database:

```powershell
$env:TEST_DATABASE_URL = "postgres://postgres:password@localhost/amethys_test"
cargo test -p amethys-account-server --test totp_enrollment -- --ignored
```

The integration suite verifies encrypted TOTP seed persistence, five-minute expiry and cleanup, recent reauthentication, concurrent activation, active-factor replay prevention, account isolation, last-factor revocation protection, secret erasure after revocation, Argon2id recovery-code storage, concurrent one-time consumption, atomic regeneration, and security audit events. Use an isolated disposable database; the tests create and delete their own accounts.

## Health endpoints

- `GET /health/live`: process liveness; does not depend on PostgreSQL.
- `GET /health/ready`: checks the PostgreSQL connection.

The service currently exposes only liveness/readiness endpoints; authenticated HTTP middleware and account routes are intentionally not exposed yet. The account domain contains RFC 6238 TOTP generation/verification, operating-system CSPRNG secret generation, Base32 provisioning material, RFC-compatible otpauth URI generation with label escaping, XChaCha20-Poly1305 authenticated encryption bound to credential IDs, a versioned in-memory key ring, environment-injected key loading, and PostgreSQL operations that serialize TOTP consumption against credential revocation and prevent replay. The domain services now require a recent MFA reauthentication timestamp from trusted session state for enrollment and revocation; create encrypted pending TOTP factors; return a one-time otpauth URI; enforce a five-minute enrollment expiry; confirm the first code; activate factors atomically; verify active factors with replay prevention; and revoke factors without allowing removal of the last active MFA factor. Enrollment, activation, revocation, recovery-code regeneration, and successful recovery-code consumption are recorded in the security audit table without plaintext secrets. Recovery codes contain 128 bits of randomness, are returned once, and are stored as versioned salt-plus-Argon2id hashes. Regeneration requires recent MFA reauthentication and atomically invalidates the previous set; each code can be consumed only once. PostgreSQL integration tests cover expiry, encrypted persistence, stale reauthentication rejection, cleanup, concurrent confirmation and recovery-code consumption, TOTP replay rejection, recovery-code replacement, and last-factor protection. These operations are not exposed over HTTP because authenticated session middleware does not exist yet. QR rendering/delivery, re-encryption of existing TOTP rows, external KMS/secret-manager adapters, WebAuthn, authenticated session middleware, HTTP factor routes, and rate limiting remain unimplemented.
