# Complete Amethys account backups

## What is backed up

The automated `account-backup` service creates **one encrypted archive per run**.
It contains both:

1. A PostgreSQL custom-format dump of the entire `amethys` database, including
   every schema/table and its data.
2. The complete persistent profile-assets directory, including avatars and
   banners.

The PostgreSQL dump is not limited to profile pictures or profile columns. It
includes account records and email addresses, password hashes, account status,
display names, social handles, biographies, profile and activity visibility,
presence/game-activity preferences, asset references, friends/relationships,
game activity, sessions, MFA/recovery data, email verification/change records,
password-reset records, security events, and the other data stored in the
database at backup time. The exact set evolves with database migrations; a
full-database dump includes new tables and columns without maintaining a
handwritten profile-field allowlist.

The files are stored separately by the application, so the archive also
contains the complete `profile-assets/` tree. A database-only restore would
otherwise leave avatar/banner references without their files.

## Automated encrypted backup

The Compose service `account-backup`:

- runs once per day by default;
- writes to `/ServerData/amethys/backups/full`;
- retains 30 days of full archives by default;
- encrypts the archive with age using `BACKUP_AGE_RECIPIENT`;
- runs as UID/GID 10001, with profile assets mounted read-only;
- has access only to the internal PostgreSQL network and no external network;
- writes archives with mode 0600 and publishes each archive atomically.

Prepare the host destination before starting the service:

```sh
sudo install -d -o 10001 -g 10001 -m 0700 /ServerData/amethys/backups/full
```

Check backup files and logs without printing environment variables or secrets:

```sh
sudo find /ServerData/amethys/backups/full -maxdepth 1 -type f \
  -name 'amethys-full-backup-*.tar.gz.age' -printf '%TY-%Tm-%Td %TH:%TM %s bytes %f\\n' \
  | sort
sudo docker compose --env-file .env logs --tail=50 account-backup
```

Each decrypted archive contains:

- `manifest.txt`: format, UTC timestamp, database name, dump checksum and
  profile asset count/size;
- `database.dump`: full PostgreSQL custom-format dump;
- `profile-assets/`: the profile asset directory, including avatar and banner
  subdirectories.

## Restore and validation

Never restore over the live database or live profile-assets directory.

1. Decrypt the archive using the offline age identity.
2. Extract into a new isolated directory and inspect `manifest.txt`.
3. Restore `database.dump` into a separate PostgreSQL database using
   `pg_restore`; do not overwrite production during a drill.
4. Restore `profile-assets/` into a separate empty directory, preserving
   numeric ownership and permissions.
5. Check that every non-null avatar/banner asset key in the restored database
   resolves to a file in the restored asset tree.
6. Run the account API against the isolated database and restored asset tree,
   then verify authenticated account-profile and social-profile reads.

The archive is a coordinated backup run, but PostgreSQL and the filesystem do
not share a cross-system transaction. The restore validation must therefore
check every referenced asset before accepting a backup as recoverable.

## Secrets required for a complete recovery

The database archive intentionally does not contain application secrets.
Keep these separately in an encrypted, access-controlled off-host location:

- the age private identity needed to decrypt archives;
- all current **and historical** MFA TOTP key versions;
- all current and historical mail-encryption key versions;
- login-rate-limit key material and the deployment configuration needed to
  recreate the service.

Do not put the age private identity or plaintext `.env` in the backup directory.
Losing historical application keys can make encrypted MFA or mail data in an
otherwise valid database backup unusable. Never rotate or discard an old key
until all data encrypted with it has been migrated or deliberately retired.

## Initial deployment storage policy

For the initial Amethys deployment, completed encrypted
`amethys-full-backup-*.tar.gz.age` archives remain on the dedicated local
`/ServerData` HDD. No Google Drive integration, cloud-storage credentials or
automatic remote upload is part of this setup. The worker has no external
network access and does not upload files off-host.

Keep the age private identity and application key material separately in a
controlled offline location; do not store them beside the encrypted archives.
The HDD remains a single failure domain, so this local setup protects against
many application/database failures but not theft, fire or physical disk loss.

Remote backup offload can be evaluated later as a separate infrastructure
experiment, with its own threat model and restore tests. It is not a launch
requirement.

A backup is considered validated only after decryption, isolated PostgreSQL
restore, asset-reference checks and an authenticated application-level test.
