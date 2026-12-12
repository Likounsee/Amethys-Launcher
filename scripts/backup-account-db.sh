#!/usr/bin/env bash
set -Eeuo pipefail

if ! command -v docker >/dev/null 2>&1; then
    echo "docker is required" >&2
    exit 1
fi
if [[ ! -f .env ]]; then
    echo "Run this script from the repository root with a configured .env file" >&2
    exit 1
fi

# This helper deliberately invokes the same unified worker as the scheduled
# service: one encrypted archive containing the full PostgreSQL database and
# the complete profile-assets tree. It never prints environment values.
docker compose --env-file .env config --quiet
docker compose --env-file .env run --build --rm -e BACKUP_RUN_ONCE=1 account-backup

echo "Complete encrypted Amethys account backup finished."
echo "Verify the archive in /ServerData/amethys/backups/full and copy it off-host."
