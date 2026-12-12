#!/usr/bin/env bash
set -Eeuo pipefail

for binary in age age-keygen tar sha256sum; do
  command -v "$binary" >/dev/null 2>&1 || { echo "$binary is required" >&2; exit 1; }
done

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
worker="$repo_root/infra/account-backup/backup-loop.sh"
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT

age-keygen -o "$tmp/identity.txt" 2>/dev/null
recipient="$(age-keygen -y "$tmp/identity.txt")"
mkdir -p "$tmp/profile-assets/avatar" "$tmp/profile-assets/banner" "$tmp/backups" "$tmp/bin"
printf 'avatar image fixture\n' > "$tmp/profile-assets/avatar/avatar-1.png"
printf 'banner image fixture\n' > "$tmp/profile-assets/banner/banner-1.png"
printf 'full account database dump fixture\n' > "$tmp/database.dump"
cat > "$tmp/bin/fake-pg-dump" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
cat "$TEST_DATABASE_DUMP"
EOF
chmod 0755 "$tmp/bin/fake-pg-dump"

env \
  PGHOST=localhost PGDATABASE=amethys PGUSER=account_backup PGPASSWORD=test-only \
  PROFILE_ASSETS_SOURCE_DIR="$tmp/profile-assets" \
  BACKUP_DIR="$tmp/backups" BACKUP_INTERVAL_SECONDS=3600 BACKUP_RETENTION_DAYS=30 \
  BACKUP_AGE_RECIPIENT="$recipient" BACKUP_RUN_ONCE=1 \
  PG_DUMP_BIN="$tmp/bin/fake-pg-dump" TEST_DATABASE_DUMP="$tmp/database.dump" \
  bash "$worker"

mapfile -t archives < <(find "$tmp/backups" -maxdepth 1 -type f -name 'amethys-full-backup-*.tar.gz.age')
[[ "${#archives[@]}" -eq 1 ]] || { echo "Expected one complete account backup archive" >&2; exit 1; }
[[ "$(stat -c '%a' "${archives[0]}")" == "600" ]] || { echo "Archive mode must be 0600" >&2; exit 1; }

age --decrypt --identity "$tmp/identity.txt" "${archives[0]}" > "$tmp/backup.tar.gz"
mkdir "$tmp/restore"
tar --extract --gzip --file="$tmp/backup.tar.gz" --directory="$tmp/restore" \
  --numeric-owner --same-permissions --acls --xattrs

echo "Archive members:"
tar --list --gzip --file="$tmp/backup.tar.gz"

cmp "$tmp/database.dump" "$tmp/restore/database.dump"
cmp "$tmp/profile-assets/avatar/avatar-1.png" "$tmp/restore/profile-assets/avatar/avatar-1.png"
cmp "$tmp/profile-assets/banner/banner-1.png" "$tmp/restore/profile-assets/banner/banner-1.png"
grep -q '^format=amethys-full-account-backup-v1$' "$tmp/restore/manifest.txt"
grep -q '^database=amethys$' "$tmp/restore/manifest.txt"
grep -q '^profile_asset_file_count=2$' "$tmp/restore/manifest.txt"
grep -q '^includes=all-postgresql-data-and-schema,profile-avatar-files,profile-banner-files$' "$tmp/restore/manifest.txt"

echo "Complete account backup encryption, database payload, profile files, manifest and permissions tests passed."
