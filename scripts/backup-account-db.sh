#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

if ! command -v docker >/dev/null 2>&1; then
    echo "docker is required" >&2
    exit 1
fi
if ! command -v age >/dev/null 2>&1; then
    echo "age is required to encrypt backups" >&2
    exit 1
fi
if [[ -z "${BACKUP_AGE_RECIPIENT:-}" ]]; then
    echo "Set BACKUP_AGE_RECIPIENT to the age public recipient before running backups" >&2
    exit 1
fi
if [[ ! -f .env ]]; then
    echo "Run this script from the repository root with a configured .env file" >&2
    exit 1
fi

backup_dir="${1:-./backups}"
mkdir -p -- "$backup_dir"
chmod 700 -- "$backup_dir"

# The Compose project name is fixed to 'amethys'; fail rather than silently
# creating empty volumes if the production stack has not been initialized.
docker volume inspect amethys_postgres-data >/dev/null

assets_dir="${PROFILE_ASSETS_DIR:-/ServerData/amethys/user-data/profile-assets}"
if [[ ! -d "$assets_dir" || -L "$assets_dir" ]]; then
    echo "Profile assets directory is missing or unsafe: $assets_dir" >&2
    exit 1
fi

timestamp="$(date -u +%Y%m%dT%H%M%SZ)"
db_file="$backup_dir/amethys-postgres-$timestamp.dump.age"
assets_file="$backup_dir/amethys-profile-assets-$timestamp.tar.gz.age"
db_tmp="$db_file.tmp"
assets_tmp="$assets_file.tmp"

cleanup() {
    rm -f -- "$db_tmp" "$assets_tmp"
}
trap cleanup EXIT

docker compose --env-file .env exec -T postgres \
    pg_dump --username postgres --dbname amethys --format=custom \
    | age --encrypt --recipient "$BACKUP_AGE_RECIPIENT" --output "$db_tmp"

docker run --rm --network none \
    --mount "type=bind,source=$assets_dir,target=/data,readonly" \
    busybox:1.37.0 tar -C /data -czf - . \
    | age --encrypt --recipient "$BACKUP_AGE_RECIPIENT" --output "$assets_tmp"

test -s "$db_tmp"
test -s "$assets_tmp"
mv -- "$db_tmp" "$db_file"
mv -- "$assets_tmp" "$assets_file"
trap - EXIT

printf 'Encrypted database backup: %s\n' "$db_file"
printf 'Encrypted profile-assets backup: %s\n' "$assets_file"
printf 'Copy both files off this host and test a restore regularly.\n'
