#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

: "${PGHOST:?PGHOST is required}"
: "${PGDATABASE:?PGDATABASE is required}"
: "${PGUSER:?PGUSER is required}"
: "${PGPASSWORD:?PGPASSWORD is required}"
: "${BACKUP_AGE_RECIPIENT:?BACKUP_AGE_RECIPIENT is required}"

ASSET_DIR="${PROFILE_ASSETS_SOURCE_DIR:-/profile-assets}"
BACKUP_DIR="${BACKUP_DIR:-/backups}"
INTERVAL="${BACKUP_INTERVAL_SECONDS:-86400}"
RETENTION_DAYS="${BACKUP_RETENTION_DAYS:-30}"
PG_DUMP_BIN="${PG_DUMP_BIN:-pg_dump}"
AGE_BIN="${AGE_BIN:-age}"

[[ "$INTERVAL" =~ ^[0-9]+$ ]] && (( INTERVAL >= 3600 )) || { echo "BACKUP_INTERVAL_SECONDS must be an integer >= 3600" >&2; exit 2; }
[[ "$RETENTION_DAYS" =~ ^[0-9]+$ ]] && (( RETENTION_DAYS >= 1 )) || { echo "BACKUP_RETENTION_DAYS must be a positive integer" >&2; exit 2; }
[[ "$BACKUP_AGE_RECIPIENT" == age1* ]] || { echo "BACKUP_AGE_RECIPIENT must be an age public recipient" >&2; exit 2; }
[[ -d "$ASSET_DIR" && ! -L "$ASSET_DIR" && -r "$ASSET_DIR" ]] || { echo "Profile assets directory is missing, unreadable or unsafe" >&2; exit 2; }
[[ -d "$ASSET_DIR/avatar" && -d "$ASSET_DIR/banner" ]] || { echo "Expected avatar and banner asset directories are missing" >&2; exit 2; }
if find "$ASSET_DIR" -type l -print -quit | grep -q .; then
  echo "Profile assets contain a symlink; refusing an ambiguous backup" >&2
  exit 2
fi
command -v "$PG_DUMP_BIN" >/dev/null 2>&1 || { echo "pg_dump executable not found: $PG_DUMP_BIN" >&2; exit 127; }
command -v "$AGE_BIN" >/dev/null 2>&1 || { echo "age executable not found: $AGE_BIN" >&2; exit 127; }
command -v tar >/dev/null 2>&1 || { echo "tar executable not found" >&2; exit 127; }
command -v sha256sum >/dev/null 2>&1 || { echo "sha256sum executable not found" >&2; exit 127; }

if ! printf '' | "$AGE_BIN" --encrypt --recipient "$BACKUP_AGE_RECIPIENT" >/dev/null; then
  echo "BACKUP_AGE_RECIPIENT is not accepted by age" >&2
  exit 2
fi

mkdir -p -- "$BACKUP_DIR"
chmod 0700 "$BACKUP_DIR"

while true; do
  stamp="$(date -u +%Y%m%dT%H%M%SZ)"
  final="$BACKUP_DIR/amethys-full-backup-$stamp.tar.gz.age"
  temporary="$(mktemp "$BACKUP_DIR/.amethys-full-backup-$stamp.XXXXXX")"
  workdir="$(mktemp -d "${TMPDIR:-/tmp}/amethys-full-backup.XXXXXX")"

  cleanup() {
    rm -f -- "$temporary"
    rm -rf -- "$workdir"
  }
  trap cleanup EXIT

  echo "Starting complete account backup at $stamp"
  if "$PG_DUMP_BIN" --no-password --format=custom --no-owner --no-acl \
      --host="$PGHOST" --port="${PGPORT:-5432}" \
      --username="$PGUSER" --dbname="$PGDATABASE" \
      > "$workdir/database.dump"; then
    if [[ ! -s "$workdir/database.dump" ]]; then
      echo "PostgreSQL dump is empty" >&2
      cleanup
      trap - EXIT
    else
      database_sha="$(sha256sum "$workdir/database.dump" | awk '{print $1}')"
      asset_files="$(find "$ASSET_DIR" -type f -printf '.' | wc -c)"
      asset_bytes="$(du -sb "$ASSET_DIR" | awk '{print $1}')"
      cat > "$workdir/manifest.txt" <<EOF
format=amethys-full-account-backup-v1
created_utc=$stamp
database=$PGDATABASE
database_dump_format=postgresql-custom
database_dump_sha256=$database_sha
profile_assets_directory=profile-assets/
profile_asset_file_count=$asset_files
profile_asset_bytes=$asset_bytes
includes=all-postgresql-data-and-schema,profile-avatar-files,profile-banner-files
EOF
      if tar --create --gzip --file=- --directory="$workdir" \
          --numeric-owner --acls --xattrs manifest.txt database.dump \
          --directory="$(dirname "$ASSET_DIR")" "$(basename "$ASSET_DIR")" \
          | "$AGE_BIN" --encrypt --recipient "$BACKUP_AGE_RECIPIENT" > "$temporary"; then
        if [[ ! -s "$temporary" ]]; then
          echo "Complete account backup produced an empty encrypted archive" >&2
          cleanup
          trap - EXIT
        else
          chmod 0600 "$temporary"
          mv -- "$temporary" "$final"
          echo "Complete encrypted account backup published: $(basename "$final")"
          echo "Included full PostgreSQL database and $asset_files profile asset files ($asset_bytes bytes)"
          find "$BACKUP_DIR" -maxdepth 1 -type f \
            -name 'amethys-full-backup-*.tar.gz.age' -mtime "+$RETENTION_DAYS" -delete
          cleanup
          trap - EXIT
        fi
      else
        echo "Archive encryption failed; incomplete backup was discarded" >&2
        cleanup
        trap - EXIT
      fi
    fi
  else
    echo "PostgreSQL dump failed; incomplete backup was discarded" >&2
    cleanup
    trap - EXIT
  fi

  if [[ "${BACKUP_RUN_ONCE:-0}" == "1" ]]; then
    break
  fi
  sleep "$INTERVAL"
done
