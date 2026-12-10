

## Encrypted backups

Install Docker Compose and the `age` utility on the trusted operator host. Create an age recipient key pair and keep the private identity offline or in a separate secret manager. Set only the public recipient on the backup host:

```sh
export BACKUP_AGE_RECIPIENT='age1...'
./scripts/backup-account-db.sh /srv/backups/amethys
```

The script creates encrypted PostgreSQL custom-format and profile-assets archives, uses restrictive file permissions, checks that the persistent volumes exist, and refuses to silently back up missing volumes. It does not upload files off-host or delete older backups. Copy the resulting files to encrypted off-site/object storage with restricted access and a retention policy. The age private identity and historical application encryption keys must be stored separately from the backup host.

A backup is not validated until both archives have been decrypted and restored into an isolated environment, the database migrations and application-level checks pass, and profile assets are verified. Never test restore against the live database. The script does not back up Caddy certificates; Caddy can re-issue them after a host rebuild, provided DNS and ports are correct.


The Compose Caddy service also mounts the existing `website/` directory read-only and serves it as static content. It routes only `/api/*` and `/health/*` to the Rust service. This is required because verification and password-reset emails link to `verify-email.html` and `reset-password.html`, whose browser code then calls the same-origin `/api/v1/*` endpoints. The proof pages receive `Cache-Control: no-store`. Keep `ACCOUNT_PUBLIC_BASE_URL` equal to the HTTPS site origin served by Caddy.
