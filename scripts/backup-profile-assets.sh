#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

SOURCE_DIR="${PROFILE_ASSETS_DIR:-/ServerData/amethys/user-data/profile-assets}"
BACKUP_DIR="${1:-/ServerData/amethys/backups/profile-assets}"
RECIPIENT="${BACKUP_AGE_RECIPIENT:-}"

die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

command -v age >/dev/null 2>&1 || die "age is required"
command -v tar >/dev/null 2>&1 || die "tar is required"
[[ -n "$RECIPIENT" ]] || die "Set BACKUP_AGE_RECIPIENT without exposing the private identity"
[[ "$RECIPIENT" == age1* ]] || die "BACKUP_AGE_RECIPIENT does not look like an age recipient"
[[ -d "$SOURCE_DIR" ]] || die "Profile assets directory does not exist: $SOURCE_DIR"
[[ ! -L "$SOURCE_DIR" ]] || die "Refusing a symlink as the source directory"

mkdir -p -- "$BACKUP_DIR"
chmod 0700 -- "$BACKUP_DIR"
[[ -d "$BACKUP_DIR" && ! -L "$BACKUP_DIR" ]] || die "Invalid backup directory"
[[ "$BACKUP_DIR" != "$SOURCE_DIR" ]] || die "Backup directory must differ from source"

timestamp="$(date -u +%Y%m%dT%H%M%SZ)"
final="$BACKUP_DIR/amethys-profile-assets-$timestamp.tar.gz.age"
temporary="$(mktemp "$BACKUP_DIR/.profile-assets.XXXXXXXX")"
trap 'rm -f -- "$temporary"' EXIT

# Tar runs as root so numeric ownership, modes, ACLs and xattrs are retained.
tar --create --gzip --file=- --directory="$SOURCE_DIR" \
    --numeric-owner --acls --xattrs -- . \
    | age --encrypt --recipient "$RECIPIENT" > "$temporary"

[[ -s "$temporary" ]] || die "Encrypted archive is empty"
chmod 0600 "$temporary"
mv -- "$temporary" "$final"
trap - EXIT
printf 'Encrypted profile-assets backup: %s\n' "$final"
