#!/usr/bin/env bash
set -Eeuo pipefail
usage() { echo "Usage: $0 VERSION [STAGE_DIR] [OUTPUT_DIR]" >&2; exit 2; }
[[ $# -ge 1 && $# -le 3 ]] || usage
VERSION="$1"
STAGE_DIR="${2:-dist}"
OUTPUT_DIR="${3:-dist/installers}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.+-]+)?$ ]] || { echo "Invalid semantic version: $VERSION" >&2; exit 2; }
DEBIAN_VERSION="${VERSION/-/~}"
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ "$STAGE_DIR" != /* ]]; then STAGE_DIR="$REPO_ROOT/$STAGE_DIR"; fi
STAGE_DIR="$(cd -- "$STAGE_DIR" && pwd)"
if [[ "$OUTPUT_DIR" != /* ]]; then OUTPUT_DIR="$REPO_ROOT/$OUTPUT_DIR"; fi
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/amethys-deb.XXXXXX")"
trap 'rm -rf -- "$WORK_DIR"' EXIT
for command in dpkg-deb dpkg-query ldd install readlink desktop-file-validate; do
    command -v "$command" >/dev/null 2>&1 || { echo "Required packaging command is missing: $command" >&2; exit 1; }
done
for required in amethys-launcher amethys-agent amethysctl assets/fonts assets/covers languages/locales.json languages/fr.json LICENSE; do
    [[ -e "$STAGE_DIR/$required" ]] || { echo "Staging directory is missing: $required" >&2; exit 1; }
done
for binary in amethys-launcher amethys-agent amethysctl; do
    [[ -s "$STAGE_DIR/$binary" && -x "$STAGE_DIR/$binary" ]] || { echo "Required binary is not executable: $binary" >&2; exit 1; }
done
ROOT="$WORK_DIR/package"
APP_DIR="$ROOT/usr/lib/amethys-launcher"
mkdir -p "$APP_DIR" "$ROOT/usr/bin" "$ROOT/usr/share/applications" "$ROOT/usr/share/icons/hicolor/scalable/apps" "$ROOT/usr/share/doc/amethys-launcher" "$ROOT/DEBIAN"
install -m 0755 "$STAGE_DIR/amethys-launcher" "$APP_DIR/"
install -m 0755 "$STAGE_DIR/amethys-agent" "$APP_DIR/"
install -m 0755 "$STAGE_DIR/amethysctl" "$APP_DIR/"
cp -a "$STAGE_DIR/assets" "$APP_DIR/"
cp -a "$STAGE_DIR/languages" "$APP_DIR/"
install -m 0644 "$STAGE_DIR/LICENSE" "$ROOT/usr/share/doc/amethys-launcher/copyright"
[[ -f "$REPO_ROOT/doc/asset/logo.svg" ]] || { echo "Amethys SVG application icon is missing." >&2; exit 1; }
install -m 0644 "$REPO_ROOT/doc/asset/logo.svg" "$ROOT/usr/share/icons/hicolor/scalable/apps/amethys-launcher.svg"
cat > "$ROOT/usr/bin/amethys-launcher" <<'EOF'
#!/bin/sh
set -eu
exec /usr/lib/amethys-launcher/amethys-launcher "$@"
EOF
cat > "$ROOT/usr/bin/amethysctl" <<'EOF'
#!/bin/sh
set -eu
exec /usr/lib/amethys-launcher/amethysctl "$@"
EOF
chmod 0755 "$ROOT/usr/bin/amethys-launcher" "$ROOT/usr/bin/amethysctl"
cat > "$ROOT/usr/share/applications/amethys-launcher.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Amethys Launcher
Comment=Browse and launch the games installed on your PC
Exec=/usr/bin/amethys-launcher
Icon=amethys-launcher
Terminal=false
Categories=Game;
StartupNotify=true
EOF
chmod 0644 "$ROOT/usr/share/applications/amethys-launcher.desktop"
desktop-file-validate "$ROOT/usr/share/applications/amethys-launcher.desktop"
# Derive runtime dependencies from the actual ELF binaries rather than guessing.
declare -A dependencies=()
for binary in "$APP_DIR/amethys-launcher" "$APP_DIR/amethys-agent" "$APP_DIR/amethysctl"; do
    while IFS= read -r library; do
        [[ -n "$library" && -e "$library" ]] || continue
        library_path="$(readlink -f -- "$library")"
        owner="$(dpkg-query -S "$library_path" 2>/dev/null | head -n 1 | cut -d: -f1 || true)"
        [[ -n "$owner" ]] || { echo "Could not map runtime library to a Debian package: $library" >&2; exit 1; }
        if [[ "$owner" == "libc6" ]]; then
            glibc_version="$(getconf GNU_LIBC_VERSION | awk '{print $2}')"
            owner="libc6 (>= $glibc_version)"
        fi
        dependencies["$owner"]=1
    done < <(ldd "$binary" | awk '/=> \// { print $3 } /^\// { print $1 }')
done
DEPENDS="$(printf '%s\n' "${!dependencies[@]}" | LC_ALL=C sort | paste -sd ',' - | sed 's/,/, /g')"
[[ -n "$DEPENDS" ]] || { echo "Could not determine runtime dependencies." >&2; exit 1; }
cat > "$ROOT/DEBIAN/control" <<EOF
Package: amethys-launcher
Version: $DEBIAN_VERSION
Section: games
Priority: optional
Architecture: amd64
Maintainer: Amethys Launcher <noreply@github.com>
Depends: $DEPENDS
Description: Local PC game library and launcher
 Amethys Launcher brings games already installed on your PC into one local
 library. Game licences, purchases and platform authentication remain with
 their original providers.
EOF
mkdir -p "$OUTPUT_DIR"
OUTPUT="$OUTPUT_DIR/amethys-launcher_${DEBIAN_VERSION}_amd64.deb"
dpkg-deb --root-owner-group --build "$ROOT" "$OUTPUT"
dpkg-deb --info "$OUTPUT" >/dev/null
VERIFY="$WORK_DIR/verify"
mkdir -p "$VERIFY"
dpkg-deb --extract "$OUTPUT" "$VERIFY"
for required in usr/lib/amethys-launcher/amethys-launcher usr/lib/amethys-launcher/amethys-agent usr/lib/amethys-launcher/amethysctl usr/lib/amethys-launcher/assets/fonts usr/lib/amethys-launcher/assets/covers usr/lib/amethys-launcher/languages/locales.json usr/bin/amethys-launcher usr/bin/amethysctl usr/share/applications/amethys-launcher.desktop usr/share/icons/hicolor/scalable/apps/amethys-launcher.svg; do
    [[ -e "$VERIFY/$required" ]] || { echo "Built Debian package is missing $required" >&2; exit 1; }
done
"$VERIFY/usr/lib/amethys-launcher/amethysctl" --version | grep -Fx "Amethys Launcher $VERSION" >/dev/null
(cd -- "$OUTPUT_DIR" && sha256sum "$(basename -- "$OUTPUT")" > "$(basename -- "$OUTPUT").sha256")
(cd -- "$OUTPUT_DIR" && sha256sum --check "$(basename -- "$OUTPUT").sha256")
echo "Debian package created: $OUTPUT"
cat "$OUTPUT.sha256"
