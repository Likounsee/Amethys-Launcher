#!/usr/bin/env bash
set -Eeuo pipefail

for binary in age age-keygen tar; do
  command -v "$binary" >/dev/null 2>&1 || { echo "$binary is required" >&2; exit 1; }
done

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
verifier="$repo_root/scripts/verify-account-backup.sh"
tmp="$(mktemp -d)"
trap 'rm -rf -- "$tmp"' EXIT

mkdir -p "$tmp/payload" "$tmp/backups"
age-keygen -o "$tmp/identity.txt" 2>/dev/null
recipient="$(age-keygen -y "$tmp/identity.txt")"
printf 'format=amethys-full-account-backup-v1\n' > "$tmp/payload/manifest.txt"
printf 'database fixture\n' > "$tmp/payload/database.dump"
tar --create --gzip --file="$tmp/backup.tar.gz" --directory="$tmp/payload" manifest.txt database.dump
archive="$tmp/backups/amethys-full-backup-20990101T000000Z.tar.gz.age"
age --encrypt --recipient "$recipient" --output "$archive" "$tmp/backup.tar.gz"
chmod 0600 "$archive"
chmod 0700 "$tmp/backups"
chmod 0600 "$tmp/identity.txt"

run_root() {
  if (( EUID == 0 )); then "$@"; else sudo "$@"; fi
}
if (( EUID != 0 )); then
  command -v sudo >/dev/null 2>&1 || { echo "sudo is required to test the root-only verifier" >&2; exit 1; }
fi
run_root chown root:root "$tmp/identity.txt"

run_root env AMETHYS_DATA_MOUNT=/ AMETHYS_BACKUP_DIR="$tmp/backups" \
  AMETHYS_AGE_IDENTITY="$tmp/identity.txt" \
  bash "$verifier"

# An authenticated age payload containing invalid gzip/tar data must fail too.
printf 'not a gzip or tar archive\\n' > "$tmp/invalid.tar.gz"
age --encrypt --recipient "$recipient" --output "$archive" "$tmp/invalid.tar.gz"
chmod 0600 "$archive"
if run_root env AMETHYS_DATA_MOUNT=/ AMETHYS_BACKUP_DIR="$tmp/backups" \
    AMETHYS_AGE_IDENTITY="$tmp/identity.txt" \
    bash "$verifier" >/dev/null 2>&1; then
  echo "Invalid decrypted tar archive unexpectedly passed verification" >&2
  exit 1
fi

# Truncated ciphertext must also be rejected.
: > "$archive"
if run_root env AMETHYS_DATA_MOUNT=/ AMETHYS_BACKUP_DIR="$tmp/backups" \
    AMETHYS_AGE_IDENTITY="$tmp/identity.txt" \
    bash "$verifier" >/dev/null 2>&1; then
  echo "Corrupted encrypted backup unexpectedly passed verification" >&2
  exit 1
fi

echo "Encrypted backup verifier accepted a valid archive and rejected invalid tar data and corrupted ciphertext."
