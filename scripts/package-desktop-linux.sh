#!/usr/bin/env bash
set -Eeuo pipefail

SKIP_VALIDATION=false
if [[ "${1:-}" == "--skip-validation" ]]; then
    SKIP_VALIDATION=true
elif [[ $# -gt 0 ]]; then
    echo "Usage: $0 [--skip-validation]" >&2
    exit 2
fi

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST="$REPO_ROOT/apps/desktop/Cargo.toml"
TARGET_DIR="$REPO_ROOT/target"
STAGE_DIR="$REPO_ROOT/dist/Amethys"
ARCHIVE="$REPO_ROOT/dist/Amethys-Linux-x64.tar.gz"
VERIFY_DIR=""
SNAPSHOT_DIR=""

cleanup() {
    if [[ -n "$VERIFY_DIR" && -d "$VERIFY_DIR" ]]; then
        rm -rf -- "$VERIFY_DIR"
    fi
    if [[ -n "$SNAPSHOT_DIR" && -d "$SNAPSHOT_DIR" ]]; then
        rm -rf -- "$SNAPSHOT_DIR"
    fi
}
trap cleanup EXIT

for command in cargo tar sha256sum; do
    command -v "$command" >/dev/null 2>&1 || {
        echo "Required command is missing: $command" >&2
        exit 1
    }
done

[[ -f "$REPO_ROOT/vendor/ghostengine/Cargo.toml" ]] || {
    echo "Vendored GhostEngine source is missing from this checkout." >&2
    exit 1
}

export CARGO_TARGET_DIR="$TARGET_DIR"
cd "$REPO_ROOT"

if [[ ! -f Cargo.lock ]]; then
    cargo generate-lockfile
fi
if [[ ! -f apps/desktop/Cargo.lock ]]; then
    cargo update --workspace --manifest-path "$MANIFEST"
fi

if [[ "$SKIP_VALIDATION" != true ]]; then
    cargo fmt --all -- --check
    cargo fmt --manifest-path "$MANIFEST" --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo clippy --locked --manifest-path "$MANIFEST" --all-targets -- -D warnings
    cargo test --locked --workspace --all-targets
    cargo test --locked --manifest-path "$MANIFEST" --all-targets
fi

cargo build --locked --release -p amethys-agent
cargo build --locked --release -p amethys-cli --bin amethysctl
cargo build --locked --release --manifest-path "$MANIFEST" --bin amethys-launcher

rm -rf -- "$STAGE_DIR"
mkdir -p "$STAGE_DIR/assets" "$STAGE_DIR/languages"
for binary in amethys-agent amethysctl amethys-launcher; do
    install -m 0755 "$TARGET_DIR/release/$binary" "$STAGE_DIR/$binary"
done

for asset_dir in fonts covers; do
    source_dir="$REPO_ROOT/apps/desktop/assets/$asset_dir"
    [[ -d "$source_dir" ]] || {
        echo "Required desktop assets are missing: $source_dir" >&2
        exit 1
    }
    cp -a -- "$source_dir" "$STAGE_DIR/assets/"
done

[[ -f "$REPO_ROOT/apps/desktop/languages/locales.json" ]] || {
    echo "Language JSON files are missing from apps/desktop/languages." >&2
    exit 1
}
cp -a -- "$REPO_ROOT/apps/desktop/languages/." "$STAGE_DIR/languages/"

for required_file in README.md LICENSE doc/technical/RELEASES.md; do
    [[ -f "$REPO_ROOT/$required_file" ]] || {
        echo "Required release file is missing: $required_file" >&2
        exit 1
    }
done
cp -- "$REPO_ROOT/README.md" "$REPO_ROOT/LICENSE" "$REPO_ROOT/doc/technical/RELEASES.md" "$STAGE_DIR/"

cat > "$STAGE_DIR/LIRE-MOI.txt" <<'EOF'
Amethys Launcher — Linux x86_64 (development build)

Run ./amethys-launcher to open the graphical launcher. It starts amethys-agent
automatically when the agent is not already running.
Use ./amethysctl --help for command-line tools.
Keep the assets and languages directories beside the executables.\nLanguage files are editable JSON files in languages/.
Your local Amethys database and configuration remain in your per-user data directory.
This is a portable development package, not a system installer or production release.
EOF

(
    cd "$STAGE_DIR"
    find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
)

mkdir -p "$(dirname "$ARCHIVE")"
rm -f -- "$ARCHIVE" "$ARCHIVE.sha256"
tar -czf "$ARCHIVE" -C "$STAGE_DIR" .

VERIFY_DIR="$(mktemp -d "$REPO_ROOT/dist/Amethys-verify.XXXXXX")"
tar -xzf "$ARCHIVE" -C "$VERIFY_DIR"
[[ -f "$VERIFY_DIR/SHA256SUMS" ]] || {
    echo "Portable archive is missing SHA256SUMS." >&2
    exit 1
}
(
    cd "$VERIFY_DIR"
    sha256sum --check --strict SHA256SUMS
)

for binary in amethys-agent amethysctl amethys-launcher; do
    [[ -s "$VERIFY_DIR/$binary" && -x "$VERIFY_DIR/$binary" ]] || {
        echo "Portable archive is missing a non-empty executable: $binary" >&2
        exit 1
    }
done
for required in README.md LICENSE RELEASES.md LIRE-MOI.txt assets/fonts assets/covers languages/locales.json languages/fr.json languages/en.json languages/es.json languages/de.json languages/it.json languages/pt.json; do
    [[ -e "$VERIFY_DIR/$required" ]] || {
        echo "Portable archive is missing $required" >&2
        exit 1
    }
done

version_output="$("$VERIFY_DIR/amethysctl" --version)"
expected_version="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
[[ -n "$expected_version" && "$version_output" == "Amethys Launcher $expected_version" ]] || {
    echo "Packaged CLI returned an unexpected version: $version_output" >&2
    exit 1
}
"$VERIFY_DIR/amethysctl" --help | grep -Fq "games scan"
"$VERIFY_DIR/amethysctl" --help | grep -Fq "games locations <id>"

DATA_DIR="$(mktemp -d)"
AGENT_PID=""
cleanup_smoke() {
    if [[ -n "$AGENT_PID" ]] && kill -0 "$AGENT_PID" 2>/dev/null; then
        kill "$AGENT_PID" 2>/dev/null || true
        wait "$AGENT_PID" 2>/dev/null || true
    fi
    rm -rf -- "$DATA_DIR"
}
trap 'cleanup_smoke; cleanup' EXIT
export AMETHYS_DATA_DIR="$DATA_DIR"
"$VERIFY_DIR/amethys-agent" &
AGENT_PID=$!

READY=false
for _ in $(seq 1 30); do
    if ! kill -0 "$AGENT_PID" 2>/dev/null; then
        echo "Packaged Linux agent exited during startup." >&2
        exit 1
    fi
    if "$VERIFY_DIR/amethysctl" ping >/dev/null 2>&1; then
        READY=true
        break
    fi
    sleep 1
done
[[ "$READY" == true ]] || {
    echo "Packaged Linux agent did not become ready within 30 seconds." >&2
    exit 1
}

# Exercise the packaged App::frame path at common, compact, ultrawide,
# 1440p and 4K physical drawable sizes without requiring a display server.
SNAPSHOT_DIR="$(mktemp -d "$REPO_ROOT/dist/Amethys-snapshots.XXXXXX")"
for size in 800x600 1024x600 1280x720 1280x1024 1600x900 1920x1080 2560x1080 2560x1440 3440x1440 3840x2160; do
    snapshot="$SNAPSHOT_DIR/$size"
    mkdir -p "$snapshot"
    "$VERIFY_DIR/amethys-launcher" --snapshot "$snapshot" --size "$size"
    [[ ! -f "$snapshot/snapshot-error.txt" ]] || {
        echo "Packaged Linux layout snapshot failed at $size:"
        cat "$snapshot/snapshot-error.txt"
        exit 1
    }
    captures="$(find "$snapshot" -maxdepth 1 -type f -name '*.png' | wc -l)"
    [[ "$captures" -ge 6 ]] || {
        echo "Only $captures page captures were generated at $size; expected at least 6."
        exit 1
    }
    for required in 01-bibliotheque.png 18-parametres.png 19-boutique.png; do
        [[ -s "$snapshot/$required" ]] || {
            echo "Missing required $required capture at $size."
            exit 1
        }
    done
    echo "Captured $captures desktop pages at $size."
done

"$VERIFY_DIR/amethysctl" status

ARCHIVE_HASH="$(sha256sum "$ARCHIVE" | awk '{print $1}')"
printf '%s  %s\n' "$ARCHIVE_HASH" "$(basename "$ARCHIVE")" > "$ARCHIVE.sha256"
echo "Package created: $ARCHIVE"
echo "SHA-256: $ARCHIVE_HASH"
