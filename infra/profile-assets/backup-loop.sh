#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

: "${BACKUP_AGE_RECIPIENT:?BACKUP_AGE_RECIPIENT is required}"

SOURCE_DIR="${PROFILE_ASSETS_SOURCE_DIR:-/profile-assets}"
BACKUP_DIR="${BACKUP_DIR:-/backups}"
INTERVAL="${BACKUP_INTERVAL_SECONDS:-86400}"
RETENTION_DAYS="${BACKUP_RETENTION_DAYS:-30}"
AGE_BIN="${AGE_BIN:-age}"

[[ "$INTERVAL" =~ ^[0-9]+$ ]] && (( INTERVAL >= 3600 )) || {
    echo "BACKUP_INTERVAL_SECONDS must be an integer >= 3600" >&2
    exit 2
}
[[ "$RETENTION_DAYS" =~ ^[0-9]+$ ]] && (( RETENTION_DAYS >= 1 )) || {
    echo "BACKUP_RETENTION_DAYS must be a positive integer" >&2
    exit 2
}
[[ "$BACKUP_AGE_RECIPIENT" == age1* ]] || {
    echo "BACKUP_AGE_RECIPIENT must be an age public recipient" >&2
    exit 2
}
[[ -d "$SOURCE_DIR" && -r "$SOURCE_DIR" ]] || {
    echo "Profile assets source is not a readable directory: $SOURCE_DIR" >&2
    exit 2
}
[[ ! -L "$SOURCE_DIR" ]] || {
    echo "Refusing a symlink as the profile assets source" >&2
    exit 2
}
command -v tar >/dev/null 2>&1 || {
    echo "tar executable not found" >&2
    exit 127
}
command -v "$AGE_BIN" >/dev/null 2>&1 || {
    echo "age executable not found: $AGE_BIN" >&2
    exit 127
}

# Validate the public recipient before entering the long-running loop.
if ! printf '' | "$AGE_BIN" --encrypt --recipient "$BACKUP_AGE_RECIPIENT" >/dev/null; then
    echo "BACKUP_AGE_RECIPIENT is not accepted by age" >&2
    exit 2
fi

mkdir -p -- "$BACKUP_DIR"
chmod 0700 "$BACKUP_DIR"

while true; do
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    final="$BACKUP_DIR/amethys-profile-assets-$stamp.tar.gz.age"
    temporary="$(mktemp "$BACKUP_DIR/.amethys-profile-assets-$stamp.XXXXXX")"

    echo "Starting encrypted profile-assets backup at $stamp"
    if tar --create --gzip --file=- --directory="$SOURCE_DIR" \
        --numeric-owner --acls --xattrs -- . \
        | "$AGE_BIN" --encrypt --recipient "$BACKUP_AGE_RECIPIENT" > "$temporary"; then
        if [[ ! -s "$temporary" ]]; then
            rm -f -- "$temporary"
            echo "Profile-assets backup produced an empty encrypted file" >&2
        else
            chmod 0600 "$temporary"
            mv -- "$temporary" "$final"
            echo "Encrypted profile-assets backup completed: $(basename "$final")"
            find "$BACKUP_DIR" -maxdepth 1 -type f \
                -name 'amethys-profile-assets-*.tar.gz.age' \
                -mtime "+$RETENTION_DAYS" -delete
        fi
    else
        rm -f -- "$temporary"
        echo "Profile-assets backup failed; no final backup was published" >&2
    fi

    if [[ "${BACKUP_RUN_ONCE:-0}" == "1" ]]; then
        break
    fi
    sleep "$INTERVAL"
done
