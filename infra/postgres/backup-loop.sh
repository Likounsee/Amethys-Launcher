#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

: "${PGHOST:?PGHOST is required}"
: "${PGDATABASE:?PGDATABASE is required}"
: "${PGUSER:?PGUSER is required}"
: "${PGPASSWORD:?PGPASSWORD is required}"
: "${BACKUP_AGE_RECIPIENT:?BACKUP_AGE_RECIPIENT is required}"

BACKUP_DIR="${BACKUP_DIR:-/backups}"
INTERVAL="${BACKUP_INTERVAL_SECONDS:-86400}"
RETENTION_DAYS="${BACKUP_RETENTION_DAYS:-30}"

[[ "$INTERVAL" =~ ^[0-9]+$ ]] && (( INTERVAL >= 3600 )) || {
  echo "BACKUP_INTERVAL_SECONDS must be an integer >= 3600" >&2; exit 2;
}
[[ "$RETENTION_DAYS" =~ ^[0-9]+$ ]] && (( RETENTION_DAYS >= 1 )) || {
  echo "BACKUP_RETENTION_DAYS must be a positive integer" >&2; exit 2;
}
[[ "$BACKUP_AGE_RECIPIENT" == age1* ]] || {
  echo "BACKUP_AGE_RECIPIENT must be a valid age public recipient" >&2; exit 2;
}

mkdir -p "$BACKUP_DIR"
chmod 0700 "$BACKUP_DIR"

while true; do
  stamp="$(date -u +%Y%m%dT%H%M%SZ)"
  final="$BACKUP_DIR/amethys-postgresql-$stamp.dump.age"
  temporary="$(mktemp "$BACKUP_DIR/.amethys-postgresql-$stamp.XXXXXX")"

  echo "Starting encrypted PostgreSQL backup at $stamp"
  if pg_dump --no-password --format=custom --no-owner --no-acl \
      --host="$PGHOST" --port="${PGPORT:-5432}" \
      --username="$PGUSER" --dbname="$PGDATABASE" \
      | age --recipient "$BACKUP_AGE_RECIPIENT" --output "$temporary"; then
    chmod 0600 "$temporary"
    mv -- "$temporary" "$final"
    echo "Encrypted PostgreSQL backup completed: $(basename "$final")"
    find "$BACKUP_DIR" -maxdepth 1 -type f \
      -name 'amethys-postgresql-*.dump.age' -mtime "+$RETENTION_DAYS" -delete
  else
    rm -f -- "$temporary"
    echo "PostgreSQL backup failed; no final backup was published" >&2
  fi

  sleep "$INTERVAL"
done
