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
PG_DUMP_BIN="${PG_DUMP_BIN:-pg_dump}"
AGE_BIN="${AGE_BIN:-age}"

[[ "$INTERVAL" =~ ^[0-9]+$ ]] && (( INTERVAL >= 3600 )) || {
  echo "BACKUP_INTERVAL_SECONDS must be an integer >= 3600" >&2; exit 2;
}
[[ "$RETENTION_DAYS" =~ ^[0-9]+$ ]] && (( RETENTION_DAYS >= 1 )) || {
  echo "BACKUP_RETENTION_DAYS must be a positive integer" >&2; exit 2;
}
[[ "$BACKUP_AGE_RECIPIENT" == age1* ]] || {
  echo "BACKUP_AGE_RECIPIENT must be an age public recipient" >&2; exit 2;
}
command -v "$PG_DUMP_BIN" >/dev/null 2>&1 || {
  echo "pg_dump executable not found: $PG_DUMP_BIN" >&2; exit 127;
}
command -v "$AGE_BIN" >/dev/null 2>&1 || {
  echo "age executable not found: $AGE_BIN" >&2; exit 127;
}

# Parse the recipient before entering the long-running loop. This is a
# harmless empty encryption and catches truncated or malformed recipients.
if ! printf '' | "$AGE_BIN" --encrypt --recipient "$BACKUP_AGE_RECIPIENT" >/dev/null; then
  echo "BACKUP_AGE_RECIPIENT is not accepted by age" >&2
  exit 2
fi

mkdir -p "$BACKUP_DIR"
chmod 0700 "$BACKUP_DIR"

while true; do
  stamp="$(date -u +%Y%m%dT%H%M%SZ)"
  final="$BACKUP_DIR/amethys-postgresql-$stamp.dump.age"
  temporary="$(mktemp "$BACKUP_DIR/.amethys-postgresql-$stamp.XXXXXX")"

  echo "Starting encrypted PostgreSQL backup at $stamp"
  # Redirect age's stdout into the mktemp-created file. age --output refuses
  # to overwrite an existing path, while shell redirection safely truncates
  # the private temporary file created above.
  if "$PG_DUMP_BIN" --no-password --format=custom --no-owner --no-acl \
      --host="$PGHOST" --port="${PGPORT:-5432}" \
      --username="$PGUSER" --dbname="$PGDATABASE" \
      | "$AGE_BIN" --encrypt --recipient "$BACKUP_AGE_RECIPIENT" > "$temporary"; then
    if [[ ! -s "$temporary" ]]; then
      rm -f -- "$temporary"
      echo "PostgreSQL backup produced an empty encrypted file" >&2
    else
      chmod 0600 "$temporary"
      mv -- "$temporary" "$final"
      echo "Encrypted PostgreSQL backup completed: $(basename "$final")"
      find "$BACKUP_DIR" -maxdepth 1 -type f \
        -name 'amethys-postgresql-*.dump.age' -mtime "+$RETENTION_DAYS" -delete
    fi
  else
    rm -f -- "$temporary"
    echo "PostgreSQL backup failed; no final backup was published" >&2
  fi

  if [[ "${BACKUP_RUN_ONCE:-0}" == "1" ]]; then
    break
  fi
  sleep "$INTERVAL"
done
