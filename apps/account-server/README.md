# Amethys Account Server

Initial 0.4.0 backend foundation. This service is separate from the launcher's local Core and SQLite library.

## Requirements

- Rust stable (the repository toolchain file selects the current stable channel).
- PostgreSQL.
- Two PostgreSQL connection strings with different roles:
  - `MIGRATOR_DATABASE_URL`: schema owner/migration role, used only by the migration command.
  - `DATABASE_URL`: restricted runtime role, used by the HTTP service.

Do not use the schema-owner credential as the runtime database credential.

## Apply migrations

Run from the repository root:

```powershell
$env:MIGRATOR_DATABASE_URL = "postgres://migration_user:password@localhost/amethys"
cargo run -p amethys-account-server --bin amethys-account-migrate
```

The migration command is explicit and separate from server startup. Production migrations must run in a controlled deployment step.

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

## Health endpoints

- `GET /health/live`: process liveness; does not depend on PostgreSQL.
- `GET /health/ready`: checks the PostgreSQL connection.

The service currently exposes only liveness/readiness endpoints. The account domain now contains a pure RFC 6238 TOTP core with RFC test vectors; enrollment, secret generation/encryption, replay-safe persistence, HTTP MFA endpoints and WebAuthn remain unimplemented.
