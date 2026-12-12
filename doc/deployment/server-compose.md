

## Encrypted backups

Install Docker Compose and the `age` utility on the trusted operator host. Create an age recipient key pair and keep the private identity offline or in a separate secret manager. Set only the public recipient on the backup host:

```sh
export BACKUP_AGE_RECIPIENT='age1...'
./scripts/backup-account-db.sh /srv/backups/amethys
```

The script creates encrypted PostgreSQL custom-format and profile-assets archives, uses restrictive file permissions, checks that the persistent volumes exist, and refuses to silently back up missing volumes. It does not upload files off-host or delete older backups. Copy the resulting files to encrypted off-site/object storage with restricted access and a retention policy. The age private identity and historical application encryption keys must be stored separately from the backup host.

A backup is not validated until both archives have been decrypted and restored into an isolated environment, the database migrations and application-level checks pass, and profile assets are verified. Never test restore against the live database. The script does not back up Caddy certificates; Caddy can re-issue them after a host rebuild, provided DNS and ports are correct.

The Compose stack also runs a dedicated `profile-assets-backup` worker. It creates daily age-encrypted archives from the persistent `/ServerData/amethys/user-data/profile-assets` bind mount, retaining 30 days locally by default. Prepare `/ServerData/amethys/backups/profile-assets` as UID/GID 10001 before starting it. See [Profile-assets backup operations](profile-assets-backup.md) for permissions, off-host copies and restore validation. The older `scripts/backup-account-db.sh` helper now reads this bind mount directly rather than expecting a named Docker volume.


The Compose Caddy service also mounts the existing `website/` directory read-only and serves it as static content. It routes only `/api/*` and `/health/*` to the Rust service. This is required because verification and password-reset emails link to `verify-email.html` and `reset-password.html`, whose browser code then calls the same-origin `/api/v1/*` endpoints. The proof pages receive `Cache-Control: no-store`. Keep `ACCOUNT_PUBLIC_BASE_URL` equal to the HTTPS site origin served by Caddy.


## Relation to the existing Render + Neon free-tier plan

This Compose stack is the portable **self-hosted** deployment path; it is not a Render Blueprint and does not replace the previously documented Render Free + Neon Free demo/beta target. The two targets have different operational constraints.

Before deploying this exact server to Render Free, resolve these blockers:

- Render Free web services do not support persistent disks, one-off jobs or pre-deploy commands. The profile asset store currently writes to local filesystem storage, so uploaded avatars/banners would be lost across instance replacement unless moved to persistent object storage or disabled for that environment.
- Render Free blocks outbound SMTP on ports 25, 465 and 587. The current mail adapter is SMTP-based; use an HTTPS mail-provider adapter or a provider/port explicitly confirmed to work on the chosen plan.
- SQL migrations need a separate controlled operator/CI step because Render's pre-deploy command is not available on the Free plan.
- Free web services can spin down after inactivity and can be restarted by the platform; this is suitable only for development, demos or a clearly limited beta, not a production availability promise.

See the [Render Free limitations](https://render.com/docs/free), [Render Blueprint specification](https://render.com/docs/blueprint-spec), and [Render SMTP restrictions](https://render.com/articles/can-i-send-email-over-smtp-from-render). Do not create a Render deployment from this Compose file until storage, email delivery and migration execution have been adapted and tested.
