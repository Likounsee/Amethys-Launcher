# Profile-assets backup operations

The account server stores avatar and banner files in the persistent host directory
`/ServerData/amethys/user-data/profile-assets`. PostgreSQL stores the asset keys and
profile metadata. Both parts must be backed up together: a database-only backup
cannot restore the referenced image files.

## Automated encrypted backup

The Compose service `profile-assets-backup` reads the profile-assets directory
read-only and writes age-encrypted archives to
`/ServerData/amethys/backups/profile-assets`. It runs once per day by default and
retains 30 days of archives. Configure only the public `BACKUP_AGE_RECIPIENT` in
the environment. The private age identity must remain offline or in a separate
secret manager and must never be placed on the backup container.

The backup process runs as UID/GID 10001, matching the account server's profile
asset owner. The source mount is read-only, the backup directory is private, and
archive files are created with mode 0600. The worker has no network interface.

Prepare the host destination before starting the service:

```sh
sudo install -d -o 10001 -g 10001 -m 0700 /ServerData/amethys/backups/profile-assets
```

Check recent backups without printing secrets:

```sh
sudo find /ServerData/amethys/backups/profile-assets -maxdepth 1 -type f \
  -name 'amethys-profile-assets-*.tar.gz.age' -printf '%TY-%Tm-%Td %TH:%TM %s bytes %f\\n' \
  | sort
sudo docker compose --env-file .env logs --tail=50 profile-assets-backup
```

Database and profile-assets archives must both be copied off-host to encrypted
storage. The local HDD is not a disaster-recovery copy. Keep the age identity and
historical application encryption keys separately from the encrypted archives.

## Restore procedure

Never restore over the live profile-assets directory. Decrypt and extract to a
new, empty directory on the same filesystem, inspect the files, then coordinate
the database restore and application cutover. The existing
`scripts/restore-profile-assets.sh` refuses to overwrite an existing destination
and rejects unsafe archive paths. Restore numeric ownership and permissions;
the account server expects the restored directory tree to be accessible to UID
10001.

A restore is accepted only after:
- the matching PostgreSQL backup has been restored into an isolated database;
- all profile asset keys referenced by that database resolve to files;
- the account API can read the restored assets under its runtime UID;
- a synthetic authenticated profile read succeeds.

The automated worker does not upload archives off-host and does not replace
periodic isolated restore drills.
