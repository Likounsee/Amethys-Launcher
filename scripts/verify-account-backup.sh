#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

DATA_MOUNT="${AMETHYS_DATA_MOUNT:-/ServerData}"
BACKUP_DIR="${AMETHYS_BACKUP_DIR:-$DATA_MOUNT/amethys/backups/full}"
AGE_IDENTITY="${AMETHYS_AGE_IDENTITY:-/root/amethys-backup/backup-identity.txt}"
MAX_BACKUP_AGE_SECONDS="${AMETHYS_MAX_BACKUP_AGE_SECONDS:-108000}"

fail() { printf 'CRITICAL amethys-backup-verify: %s\n' "$*" >&2; exit 2; }
info() { printf 'INFO amethys-backup-verify: %s\n' "$*"; }

for required in age tar find sort head date stat mountpoint grep mktemp; do
  command -v "$required" >/dev/null 2>&1 || fail "Required command is missing: $required"
done

(( EUID == 0 )) || fail "This verification must run as root."
mountpoint -q "$DATA_MOUNT" || fail "$DATA_MOUNT is not mounted; refusing to inspect backup storage."
[[ -d "$BACKUP_DIR" ]] || fail "Backup directory is missing."
[[ -f "$AGE_IDENTITY" && -r "$AGE_IDENTITY" ]] || fail "Age private identity is missing or unreadable."

identity_mode="$(stat -c '%a' "$AGE_IDENTITY")"
identity_owner="$(stat -c '%u:%g' "$AGE_IDENTITY")"
[[ "$identity_mode" == 600 && "$identity_owner" == 0:0 ]] ||
  fail "Age identity must be root:root with mode 600."

latest="$(find "$BACKUP_DIR" -maxdepth 1 -type f -name 'amethys-full-backup-*.tar.gz.age' -printf '%T@ %p\n' | sort -nr | head -n1 || true)"
[[ -n "$latest" ]] || fail "No complete encrypted account backup was found."

latest_epoch="${latest%% *}"
latest_path="${latest#* }"
age_seconds=$(( $(date +%s) - ${latest_epoch%.*} ))
(( age_seconds >= 0 )) || fail "Latest backup has a future modification time."
(( age_seconds <= MAX_BACKUP_AGE_SECONDS )) ||
  fail "Latest backup is stale ($((age_seconds / 3600))h old)."

archive_mode="$(stat -c '%a' "$latest_path")"
[[ "$archive_mode" == 600 ]] || fail "Latest backup permissions are $archive_mode; expected 600."

temporary="$(mktemp -d)"
trap 'rm -rf -- "$temporary"' EXIT

# Decrypt and fully stream-decompress the archive without extracting files.
# tar reads the entire stream, validating gzip data and archive structure.
if ! age --decrypt --identity "$AGE_IDENTITY" "$latest_path" |
    tar --list --gzip --file=- > "$temporary/members"; then
  fail "Latest encrypted backup cannot be decrypted or its gzip/tar stream is damaged."
fi

grep -Fxq 'manifest.txt' "$temporary/members" ||
  fail "Backup archive is missing manifest.txt."
grep -Fxq 'database.dump' "$temporary/members" ||
  fail "Backup archive is missing database.dump."

info "Latest full account backup passed age decryption and gzip/tar integrity checks: $(basename "$latest_path")."
exit 0
