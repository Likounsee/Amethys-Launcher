#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

ARCHIVE="${1:-}"
DESTINATION="${2:-}"
IDENTITY="${AGE_IDENTITY_FILE:-}"
die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

[[ -n "$ARCHIVE" && -n "$DESTINATION" ]] || die "Usage: AGE_IDENTITY_FILE=/secure/identity $0 archive.tar.gz.age empty-destination"
command -v age >/dev/null 2>&1 || die "age is required"
command -v tar >/dev/null 2>&1 || die "tar is required"
[[ -f "$ARCHIVE" && ! -L "$ARCHIVE" ]] || die "Archive is missing or is a symlink"
[[ -f "$IDENTITY" && ! -L "$IDENTITY" ]] || die "Set AGE_IDENTITY_FILE to the protected age identity"
[[ ! -e "$DESTINATION" ]] || die "Destination already exists; refusing to overwrite data"

parent="$(dirname -- "$DESTINATION")"
mkdir -p -- "$parent"
temporary="$(mktemp -d "$parent/.amethys-restore.XXXXXXXX")"
dump="$temporary/archive.tar.gz"
extract="$temporary/extracted"
mkdir -m 0700 "$extract"
cleanup() { rm -rf -- "$temporary"; }
trap cleanup EXIT

age --decrypt --identity "$IDENTITY" "$ARCHIVE" > "$dump"
[[ -s "$dump" ]] || die "Decrypted archive is empty"

# Reject absolute paths and parent traversal before extraction.
if tar --list --file="$dump" | awk '
    { if (index($0, "/") == 1) bad=1 }
    {
      n=split($0, part, "/")
      for (i=1; i<=n; i++) if (part[i] == "..") bad=1
    }
    END { exit bad ? 0 : 1 }
'; then
    die "Archive contains an unsafe path"
fi

tar --extract --gzip --file="$dump" --directory="$extract" \
    --numeric-owner --same-permissions --same-owner --acls --xattrs
mv -- "$extract" "$DESTINATION"
printf 'Profile-assets restored to: %s\n' "$DESTINATION"
