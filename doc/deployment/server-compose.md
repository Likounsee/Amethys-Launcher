# Single-host account-server deployment

This is a Docker Compose deployment baseline for a **single Linux host**. It is not a managed/high-availability topology. PostgreSQL has no published host port; only Caddy publishes HTTP/HTTPS. For multi-host deployments, use managed PostgreSQL with certificate-verified TLS, a trusted ingress/WAF, an external secret manager and off-host encrypted backups.

## Requirements

- A supported Linux host with Docker Engine and the Docker Compose v2 plugin.
- A DNS A/AAAA record for the account API hostname pointing to this host.
- Inbound TCP 80/443 (and optionally UDP 443 for HTTP/3); SSH should be restricted separately.
- An SMTP account that supports STARTTLS (587) or implicit TLS (465).
- A persistent disk with monitored capacity for PostgreSQL, profile assets and Caddy state.

## First-time setup

From the repository root:

```sh
cp .env.example .env
chmod 600 .env
```

Generate each placeholder independently. Do not reuse the same random value across database passwords, HMAC keys, TOTP encryption and mail-outbox encryption:

```sh
openssl rand -hex 32
```

Replace every `REPLACE_...` value and the example domain, ACME email and SMTP settings in `.env`. The three application key rings require exactly 32 random bytes (64 hexadecimal characters) per key. Keep the key IDs stable and unique. Do not paste production secrets into issue trackers, CI logs or chat.

Set `AMETHYS_DOMAIN`, `ACCOUNT_PUBLIC_BASE_URL`, `WEBAUTHN_RP_ID` and `WEBAUTHN_RP_ORIGIN` to the real, stable hostname before the first passkey is enrolled. The RP ID is a credential namespace and should not be casually changed later.

Start the stack:

```sh
docker compose --env-file .env config --quiet
docker compose --env-file .env up --build --detach
docker compose --env-file .env ps
docker compose --env-file .env logs --tail=100 account-server caddy migrate
```

The first start initializes PostgreSQL roles, builds both Rust binaries, applies SQLx migrations with `account_migrator`, then starts the HTTP service with the restricted `account_runtime` role. Caddy obtains and renews the HTTPS certificate automatically after DNS and firewall prerequisites are correct.

The PostgreSQL init script runs **only when the data volume is empty**. Changing passwords in `.env` does not rotate existing PostgreSQL role passwords. Use a controlled SQL credential-rotation procedure for an initialized database; never delete the data volume to apply credential changes.

## Network and security boundaries

- PostgreSQL is attached only to the private Compose network and has no `ports:` mapping.
- The account service is attached only to the Compose network; it has no published host port. Caddy is the only public HTTP entry point.
- The application binds to port 8081 inside the container. It runs as UID/GID 10001, with a read-only root filesystem, all Linux capabilities dropped, and a dedicated persistent profile-assets volume.
- `ACCOUNT_LOGIN_IP_LIMIT=0` is intentional: the account server sees the Caddy container as its TCP peer. Apply distributed per-client and per-route abuse controls at the trusted edge/WAF before exposing this service to the public. Caddy's forwarding headers do not change the application's TCP peer identity.
- This single-host Compose profile uses an isolated Docker bridge for PostgreSQL traffic. For a multi-host database, require PostgreSQL TLS with certificate verification (for example `sslmode=verify-full`) and private network policy.
- Caddy stores ACME account and certificate state in the `caddy-data` volume. Back it up or be prepared for certificate re-issuance after loss.

## Operations

```sh
# Follow service logs without printing .env
docker compose --env-file .env logs --follow account-server caddy

# Check service health
docker compose --env-file .env ps
curl --fail --silent https://"$AMETHYS_DOMAIN"/health/live
curl --fail --silent https://"$AMETHYS_DOMAIN"/health/ready

# Pull and rebuild after reviewing a release
docker compose --env-file .env build --pull account-server
docker compose --env-file .env up --detach --no-deps account-server
```

Do not use `docker compose down --volumes` on a live installation: it destroys PostgreSQL and profile-asset data. Routine stop/start commands should omit `--volumes`.

## Backups and recovery

The Compose file persists PostgreSQL, profile assets and Caddy state in named volumes, but **does not itself provide off-host backups**. Before real users are onboarded, configure encrypted, off-host PostgreSQL backups and regularly restore them into an isolated environment. Keep the corresponding historical TOTP and mail-outbox encryption keys under separate access controls: a database backup without its key versions cannot decrypt protected records. Back up profile assets separately and test a full restore. Monitor disk space, PostgreSQL health, service readiness, SMTP delivery failures, HTTP 5xx/429 rates and certificate renewal.

## Current limitations

This is a deployable single-host starting point, not production certification. It does not provision a VM, DNS, a domain, SMTP, a secret manager, an edge WAF, off-site backup storage, alerting or an incident-response rotation. The Compose database is intentionally not exposed publicly; for stronger isolation and availability, move it to managed PostgreSQL with TLS and tested backups. Complete the go-live acceptance checklist in [the production runbook](account-server-production.md) before public launch.
