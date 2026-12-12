#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

command -v age >/dev/null 2>&1 || { echo "age is required" >&2; exit 1; }
command -v tar >/dev/null 2>&1 || { echo "tar is required" >&2; exit 1; }
command -v sha256sum >/dev/null 2>&1 || { echo "sha256sum is required" >&2; exit 1; }

work="$(mktemp -d)"
cleanup() { rm -rf -- "$work"; }
trap cleanup EXIT

age-keygen -o "$work/identity.txt" 2>/dev/null
recipient="$(age-keygen -y "$work/identity.txt")"
mkdir -p "$work/source/nested directory" "$work/backups"
printf 'Amethys profile asset test\n' > "$work/source/avatar image.txt"
printf '\000\001\002\003\377' > "$work/source/nested directory/binary.dat"
chmod 0640 "$work/source/avatar image.txt"
chmod 0600 "$work/source/nested directory/binary.dat"

tar --create --gzip --file=- --directory="$work/source" \
    --numeric-owner --acls --xattrs -- . \
    | age --encrypt --recipient "$recipient" > "$work/backups/assets.tar.gz.age"

age --decrypt --identity "$work/identity.txt" "$work/backups/assets.tar.gz.age" > "$work/archive.tar.gz"
mkdir "$work/restored"
tar --extract --gzip --file="$work/archive.tar.gz" --directory="$work/restored" \
    --numeric-owner --same-permissions --acls --xattrs

diff -r --no-dereference "$work/source" "$work/restored"
cmp "$work/source/avatar image.txt" "$work/restored/avatar image.txt"
cmp "$work/source/nested directory/binary.dat" "$work/restored/nested directory/binary.dat"
[[ "$(stat -c '%a' "$work/source/avatar image.txt")" == "$(stat -c '%a' "$work/restored/avatar image.txt")" ]]
[[ "$(stat -c '%a' "$work/source/nested directory/binary.dat")" == "$(stat -c '%a' "$work/restored/nested directory/binary.dat")" ]]
echo "Profile-assets archive encryption, decryption, content and mode test passed."
