#!/usr/bin/env bash
set -Eeuo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
backup_script="$repo_root/infra/postgres/backup-loop.sh"
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT

command -v age >/dev/null 2>&1 || {
  echo "age is required for the PostgreSQL backup test" >&2
  exit 1
}

age-keygen -o "$tmp/identity.txt" >/dev/null 2>&1
recipient="$(age-keygen -y "$tmp/identity.txt")"

mkdir -p "$tmp/bin" "$tmp/backups"
cat > "$tmp/bin/pg_dump" <<'STUB'
#!/usr/bin/env bash
set -Eeuo pipefail
printf 'AMETHYS-BACKUP-TEST\n'
printf 'arguments:'
printf ' <%s>' "$@"
printf '\n'
STUB
chmod 0755 "$tmp/bin/pg_dump"

env \
  PATH="$tmp/bin:$PATH" \
  PG_DUMP_BIN="$tmp/bin/pg_dump" \
  AGE_BIN="$(command -v age)" \
  PGHOST=127.0.0.1 \
  PGPORT=5432 \
  PGDATABASE=amethys_test \
  PGUSER=backup_test \
  PGPASSWORD=not-used-by-stub \
  BACKUP_AGE_RECIPIENT="$recipient" \
  BACKUP_DIR="$tmp/backups" \
  BACKUP_RUN_ONCE=1 \
  bash "$backup_script"

mapfile -t artifacts < <(find "$tmp/backups" -maxdepth 1 -type f -name 'amethys-postgresql-*.dump.age')
[[ "${#artifacts[@]}" -eq 1 ]] || {
  echo "Expected exactly one encrypted backup, found ${#artifacts[@]}" >&2
  exit 1
}
[[ "$(stat -c '%a' "${artifacts[0]}")" == "600" ]] || {
  echo "Encrypted backup permissions are not 0600" >&2
  exit 1
}

age --decrypt --identity "$tmp/identity.txt" "${artifacts[0]}" > "$tmp/restored.dump"
grep -q '^AMETHYS-BACKUP-TEST$' "$tmp/restored.dump"
grep -q -- '--format=custom' "$tmp/restored.dump"

# A malformed recipient must fail before any backup is attempted.
if env \
  PATH="$tmp/bin:$PATH" \
  PG_DUMP_BIN="$tmp/bin/pg_dump" \
  AGE_BIN="$(command -v age)" \
  PGHOST=127.0.0.1 PGDATABASE=amethys_test PGUSER=backup_test \
  PGPASSWORD=not-used-by-stub BACKUP_AGE_RECIPIENT=age1invalid \
  BACKUP_DIR="$tmp/invalid" BACKUP_RUN_ONCE=1 \
  "$backup_script" >/dev/null 2>&1; then
  echo "Malformed recipient unexpectedly passed validation" >&2
  exit 1
fi

echo "PostgreSQL backup encryption/decryption test passed."
