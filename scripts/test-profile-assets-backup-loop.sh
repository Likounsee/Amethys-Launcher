#!/usr/bin/env bash
set -Eeuo pipefail

command -v age >/dev/null 2>&1 || { echo "age is required" >&2; exit 1; }
command -v age-keygen >/dev/null 2>&1 || { echo "age-keygen is required" >&2; exit 1; }
command -v tar >/dev/null 2>&1 || { echo "tar is required" >&2; exit 1; }

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
worker="$repo_root/infra/profile-assets/backup-loop.sh"
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT

age-keygen -o "$tmp/identity.txt" 2>/dev/null
recipient="$(age-keygen -y "$tmp/identity.txt")"
mkdir -p "$tmp/source/nested directory" "$tmp/backups"
printf 'Amethys profile asset backup test\n' > "$tmp/source/avatar image.txt"
printf '\\000\\001\\002\\003\\377' > "$tmp/source/nested directory/binary.dat"
chmod 0640 "$tmp/source/avatar image.txt"
chmod 0600 "$tmp/source/nested directory/binary.dat"

env \
    PROFILE_ASSETS_SOURCE_DIR="$tmp/source" \
    BACKUP_DIR="$tmp/backups" \
    BACKUP_INTERVAL_SECONDS=3600 \
    BACKUP_RETENTION_DAYS=30 \
    BACKUP_AGE_RECIPIENT="$recipient" \
    BACKUP_RUN_ONCE=1 \
    bash "$worker"

mapfile -t archives < <(find "$tmp/backups" -maxdepth 1 -type f -name 'amethys-profile-assets-*.tar.gz.age')
[[ "${#archives[@]}" -eq 1 ]] || {
    echo "Expected exactly one encrypted profile-assets archive" >&2
    exit 1
}
[[ "$(stat -c '%a' "${archives[0]}")" == "600" ]] || {
    echo "Archive permissions are not 0600" >&2
    exit 1
}

age --decrypt --identity "$tmp/identity.txt" "${archives[0]}" > "$tmp/archive.tar.gz"
mkdir "$tmp/restored"
tar --extract --gzip --file="$tmp/archive.tar.gz" --directory="$tmp/restored" \
    --numeric-owner --same-permissions --acls --xattrs

diff -r --no-dereference "$tmp/source" "$tmp/restored"
cmp "$tmp/source/avatar image.txt" "$tmp/restored/avatar image.txt"
cmp "$tmp/source/nested directory/binary.dat" "$tmp/restored/nested directory/binary.dat"
[[ "$(stat -c '%a' "$tmp/source/avatar image.txt")" == "$(stat -c '%a' "$tmp/restored/avatar image.txt")" ]]
[[ "$(stat -c '%a' "$tmp/source/nested directory/binary.dat")" == "$(stat -c '%a' "$tmp/restored/nested directory/binary.dat")" ]]

if env PROFILE_ASSETS_SOURCE_DIR="$tmp/source" BACKUP_DIR="$tmp/invalid" \
    BACKUP_INTERVAL_SECONDS=3600 BACKUP_RETENTION_DAYS=30 \
    BACKUP_AGE_RECIPIENT=age1invalid BACKUP_RUN_ONCE=1 bash "$worker" >/dev/null 2>&1; then
    echo "Malformed recipient unexpectedly passed validation" >&2
    exit 1
fi

echo "Scheduled profile-assets backup encryption, restore, contents and mode tests passed."
