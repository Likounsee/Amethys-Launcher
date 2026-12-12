# Local HDD storage for the single-host Compose deployment

This guide applies to the Amethys host where the ext4 data disk is mounted at
`/ServerData`. It assumes the mount is persistent and writable before Docker
starts. Do not format the disk as part of this procedure.

## Persistent profile assets

The account server runs as UID/GID `10001:10001`. Compose bind-mounts
`/ServerData/amethys/user-data/profile-assets` at
`/app/data/profile-assets`. The host directory must be owned by
`10001:10001` and mode `0700`. Its parent directories must grant execute
(traverse) permission to GID 10001 without granting directory listing or write
access to unrelated users.

Example host preparation (review the paths before running):

```sh
sudo chown root:root /ServerData
sudo chmod 0711 /ServerData
sudo chown root:10001 /ServerData/amethys /ServerData/amethys/user-data
sudo chmod 0710 /ServerData/amethys /ServerData/amethys/user-data
sudo install -d -o 10001 -g 10001 -m 0700 \
  /ServerData/amethys/user-data/profile-assets
```

The account server's read-only root filesystem remains enabled; only the
profile-assets bind mount is writable. Do not mount the entire HDD into the
application container.

## Encrypted PostgreSQL backups

Compose defines a separate `postgres-backup` service. It connects to PostgreSQL
using the dedicated `account_backup` role, streams a custom-format
`pg_dump` directly into `age`, and writes only the encrypted artifact to
`/ServerData/amethys/backups/postgresql`. It runs immediately after startup,
then repeats every 24 hours by default, retaining 30 days locally. Failed
backups do not replace or publish a partial final file.

The `account_backup` role receives PostgreSQL's `pg_read_all_data` role and
must be treated as highly sensitive. Its password is separate from the
migrator, runtime and PostgreSQL administrator passwords.

Generate an age key pair on a trusted offline machine. Keep the private
identity offline or in a separate secret manager; only the public recipient
(`age1...`) belongs in the host's protected `.env` file as
`BACKUP_AGE_RECIPIENT`. Never put the private identity on the same host as
the encrypted backups. Set `ACCOUNT_BACKUP_PASSWORD` to an independently
generated secret. Protect `.env` with mode `0600`.

For a new PostgreSQL data directory, the initialization script creates
`account_backup` automatically. If PostgreSQL was already initialized before
this role was added, create the role and grant `pg_read_all_data` through a
controlled PostgreSQL administrator session; init scripts are not rerun for
existing data directories.

The Compose backup service backs up PostgreSQL. Profile assets are backed up
separately from the host bind mount with `scripts/backup-profile-assets.sh`.
Run it as root so tar can preserve numeric ownership, modes, ACLs and extended
attributes. Export the public recipient from the protected `.env` without
printing it:

```sh
set -a
. ./.env
set +a
sudo env BACKUP_AGE_RECIPIENT="$BACKUP_AGE_RECIPIENT" ./scripts/backup-profile-assets.sh
unset BACKUP_AGE_RECIPIENT
```

The archive is encrypted before publication, written with mode `0600` in
`/ServerData/amethys/backups/profile-assets`, and never overwrites an existing
archive. Restore only to a new, non-existing destination; keep the private age
identity off-host:

```sh
sudo env AGE_IDENTITY_FILE=/secure/off-host/backup-identity.txt \
  ./scripts/restore-profile-assets.sh \
  /ServerData/amethys/backups/profile-assets/archive.tar.gz.age \
  /ServerData/amethys/restore-check/profile-assets
```

The restore script refuses an existing destination and rejects absolute or
parent-traversal archive paths. `scripts/test-profile-assets-backup.sh`
exercises encryption, decryption, nested paths, binary content and file modes
with generated test data. The live profile-assets directory may be empty; a
successful empty-directory backup is not proof of recovery of real uploads.
Local backups on the same physical HDD are not disaster recovery: copy
encrypted artifacts to independent off-host storage and regularly rehearse
restoration. Do not consider backups production-ready until database and real
profile-asset restoration have both been validated.

## Activation checks

Before starting Compose:

1. Confirm `findmnt /ServerData` reports the expected ext4 device with `rw`.
2. Confirm `/etc/fstab` has exactly one `/ServerData` entry and systemd has
   reloaded it.
3. Confirm `/ServerData/amethys/backups/postgresql` is writable by the
   container's postgres UID (999). Use `sudo chown 999:999` and `sudo chmod
   0700` for that directory.
4. Configure all required application, SMTP, Cloudflare and WebAuthn values
   in `.env`; the full stack must not be started with placeholders.
5. Generate `ACCOUNT_BACKUP_PASSWORD` and configure a real age public
   recipient before enabling the backup service.
6. Run `docker compose --env-file .env config --quiet` and inspect the
   resolved mounts without printing secret values.

The existing PostgreSQL named volume remains on the SSD. This is intentional
for database latency; the HDD holds persistent profile assets and encrypted
backup artifacts.
