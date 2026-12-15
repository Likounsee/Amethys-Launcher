

## Encrypted backups

The Compose stack runs `account-backup`, which creates one age-encrypted archive
containing a full PostgreSQL dump of the `amethys` database **and** the complete
persistent profile-assets directory. This includes account email addresses,
authentication/account records, profile fields and preferences, relationships,
sessions, MFA/recovery records, and all other database-backed account data, as
well as avatar/banner files. It is not an image-only backup.

Prepare the destination as UID/GID 10001 before starting the service:

```sh
sudo install -d -o 10001 -g 10001 -m 0700 /ServerData/amethys/backups/full
```

The service runs daily by default, retains 30 days locally, reads profile assets
read-only and has no external network access. The archive is encrypted using
the public `BACKUP_AGE_RECIPIENT`; the private age identity must be kept
separately. See [Complete Amethys account backups](profile-assets-backup.md)
for archive contents, restore drills, off-site copies and required historical
application keys.

A full database dump does not contain the deployment's encryption keys. Keep
the age identity, all historical MFA TOTP keys, mail-encryption keys, login
rate-limit key material and deployment configuration in a separate encrypted
off-host secret store. Losing historical application keys can make encrypted
MFA or mail data unusable even if the database archive itself restores.

The initial Amethys deployment intentionally keeps backups local on the dedicated
`/ServerData` HDD. No Google Drive, cloud-storage account or automatic remote
upload is required or configured. Remote backup offload may be explored later as
an infrastructure experiment, but it is not part of the initial deployment.

The HDD is a single local failure domain, so it is not disaster-proof. Keep the
age identity and application keys in a separate, controlled offline location.
Periodically restore both database and profile-assets into an isolated
environment. Check all avatar/banner references and perform an authenticated
API test before considering a backup recoverable.


The Compose Caddy service mounts `website/` read-only and serves two distinct hostnames through the home-initiated Cloudflare Tunnel. `AMETHYS_SITE_DOMAIN` serves the presentation site; `AMETHYS_API_DOMAIN` is the single public origin for every Amethys Launcher API module and currently routes `/api/*` and `/health/*` to `account-server`. The planned production value is `amethys-launcher-api.likounsee.com`; it remains inactive until the domain is purchased and its DNS/Cloudflare Tunnel routes are configured. Keep all launcher API modules under versioned paths such as `/api/v1/auth/*`, `/api/v1/account/*`, `/api/v1/friends/*` and `/api/v1/games/*` on this same origin. The verification/reset browser pages are also served from this API origin, call same-origin `/api/v1/*` endpoints and receive `Cache-Control: no-store`. Keep `ACCOUNT_PUBLIC_BASE_URL`, `WEBAUTHN_RP_ID` and `WEBAUTHN_RP_ORIGIN` aligned with the API hostname. The local Docker mailserver has been removed: the account-server sends outbound STARTTLS SMTP submission to the separately hosted relay using `SMTP_RELAY_HOST`, `SMTP_RELAY_PORT`, `SMTP_RELAY_USERNAME` and `SMTP_RELAY_PASSWORD`. Only this SMTP flow goes to Oracle.


## Relation to the existing Render + Neon free-tier plan

This Compose stack is the portable **self-hosted** deployment path; it is not a Render Blueprint and does not replace the previously documented Render Free + Neon Free demo/beta target. The two targets have different operational constraints.

Before deploying this exact server to Render Free, resolve these blockers:

- Render Free web services do not support persistent disks, one-off jobs or pre-deploy commands. The profile asset store currently writes to local filesystem storage, so uploaded avatars/banners would be lost across instance replacement unless moved to persistent object storage or disabled for that environment.
- Render Free blocks outbound SMTP on ports 25, 465 and 587. The current mail adapter is SMTP-based; use an HTTPS mail-provider adapter or a provider/port explicitly confirmed to work on the chosen plan.
- SQL migrations need a separate controlled operator/CI step because Render's pre-deploy command is not available on the Free plan.
- Free web services can spin down after inactivity and can be restarted by the platform; this is suitable only for development, demos or a clearly limited beta, not a production availability promise.

See the [Render Free limitations](https://render.com/docs/free), [Render Blueprint specification](https://render.com/docs/blueprint-spec), and [Render SMTP restrictions](https://render.com/articles/can-i-send-email-over-smtp-from-render). Do not create a Render deployment from this Compose file until storage, email delivery and migration execution have been adapted and tested.
