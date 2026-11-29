# Amethys Launcher — GhostEngine desktop integration (development)

> First working integration milestone. This application uses the current experimental GhostEngine window/rendering prototype. It is not a stable GhostEngine integration or a production release.

This folder is isolated from the main Cargo workspace and uses the GhostEngine source snapshot vendored in this repository at `vendor/ghostengine`. A separate GhostEngine checkout is not required. Amethys connects to the existing Core through the real local IPC protocol.

## Repository layout

Only this repository is needed:

```text
Amethys-Launcher/
├── crates/
├── prototypes/ghostengine-amethys-preview/
└── vendor/ghostengine/
    ├── Cargo.toml
    ├── examples/
    └── src/
```

The vendored engine snapshot was imported from `Likounsee/GhostEngine` branch `GhostEngine`, commit `dd402cd44b53b8a8182910d7efdf4b1c51ed751b`. Its MIT and Apache-2.0 license texts are included beside the crate manifest. This is a source snapshot, not a Git submodule or a live link: later GhostEngine development does not silently change Amethys builds. Updating the snapshot is an explicit maintenance task.

Cargo still downloads the engine's third-party crates from crates.io on the first build; no second Git repository is needed.

## Run on Windows

From a PowerShell terminal in the Amethys-Launcher repository, build the agent and desktop app into the same target directory:

```powershell
$env:CARGO_TARGET_DIR = "$PWD/target"
cargo build --locked --release -p amethys-agent
cargo run --locked --release --manifest-path prototypes/ghostengine-amethys-preview/Cargo.toml --bin amethys-launcher
```

The desktop application first tries the existing Core IPC endpoint. If it cannot connect, it starts the bundled `amethys-agent.exe` beside itself and waits for the agent to become ready.

The desktop application reads the library through the Amethys Core named pipe `\\.\pipe\amethys-core`. On Unix, it uses the socket `amethys.sock` in the Amethys data directory. It does not open the SQLite database itself.

If the agent is not running or the IPC connection fails, the UI reports the connection error instead of showing invented library entries.

## Implemented against real Amethys services

### Local library
- The Library page reads saved installations through the versioned Core IPC protocol; the desktop client never opens SQLite directly.
- Game names, platform identities, installation paths, executable settings and catalogue associations come from the real local database.
- Discovery runs on a background thread and only reports installations supported by the read-only discovery adapters.
- Detected installations can be imported individually or in one batch. Batch import reports partial failures, removes only successful entries from the pending list and leaves failed entries available for retry. Import does not move, overwrite or modify files managed by an official launcher.
- Repeated scans are deduplicated against saved installations and against other results in the same scan, using canonical paths and platform identities where available.
- Search covers local fields and available catalogue metadata; platform filters are generated from the current library and retained by platform identity across refreshes.
- Availability filters isolate ready-to-launch games, games needing executable setup, invalid executables and unavailable installation folders. They combine with platform filters and text search, and the selected filter is persisted alongside the library sort preference.
- Game details show launch readiness based on the selected installation path and the actual executable checks.
- Users can select among known installation locations, correct an executable path and launch only an executable that resolves inside the selected installation directory.
- Removing an entry removes only the Amethys library record; it never deletes the game files.

### Public master catalogue and Store
- The Store is connected to the public Amethys master catalogue, published separately from private local libraries.
- The desktop client can synchronize the catalogue through Core, browse the local verified index, search games and open detailed product pages.
- Catalogue records use stable Amethys IDs and keep external storefront identities separate.
- Product pages display available metadata, official storefront identities and links when those links are present and valid.
- Catalogue synchronization runs away from the UI thread. The last verified local index remains available when a network refresh fails.
- The interface distinguishes loading, empty, error and offline-cache states; it does not fabricate game records, ownership, prices or links.
- The catalogue cache and its version/count are owned by Core. The desktop app does not access catalogue files or the database directly.

### Recommendations and promotions
- The “Pour vous” feed is derived from distinct games in the local library, using canonical catalogue IDs first and normalized title fallbacks only when no reliable ID is available.
- Already-owned games are excluded from recommendations. A generic alphabetical catalogue list is not presented as personalized when no genre match exists.
- Recommendation responses carry only the genres that actually contributed to each game's personalized score. The desktop labels them as `Correspondances` so the player can see why a title was suggested; this is not a generic list of every catalogue genre.
- Promotions are displayed only when the catalogue contains verified records with a source, official storefront identity, currency, validity window and recent verification timestamp.
- Expired, stale or invalid offers are hidden. An empty promotions page is an expected honest state when no sufficiently fresh offers are published; no price or discount is invented.

### Other desktop behavior
- The layout adapts to the actual resizable window. Automated layout coverage includes narrow, standard and ultrawide dimensions; it does not replace manual validation on a user's PC.
- Search, catalogue requests, discovery, library refreshes and Core mutations run asynchronously so network or filesystem work does not block the window thread.
- Errors and successful mutations are reported in the interface instead of silently leaving stale data visible.

## Not part of release 0.3

The following capabilities are intentionally outside the current 0.3 scope and must not be represented as implemented:

- Amethys accounts, authentication, two-factor authentication, cloud profiles or cloud library synchronization.
- Platform account linking or private partner APIs.
- Payments, wallet, purchases or direct game sales.
- Amethys-managed game downloads, installation, updates or repairs.
- Cloud saves, playtime tracking, friends, chat, social features or cloud gaming.
- Real-time multi-store price comparison or a complete price history without authorized, sufficiently fresh sources.
- macOS support; Windows and Linux are the 0.3 targets.

Official platform clients remain responsible for protected downloads, licenses, DRM, anti-cheat and their own updates. Amethys does not bypass those systems.

## Temporary GhostEngine boundary

The window currently relies on the prototype's `native-window` feature (Winit/Softbuffer) and CPU framebuffer. This is deliberately temporary and must be replaced when GhostEngine's public API and platform backends are redesigned. Amethys page appearance and interaction design should be preserved across that migration; internal rendering and native-window integration are not contractual.

The vendored snapshot is intentionally pinned inside this repository so the launcher can be built from a single checkout. When GhostEngine's architecture changes, the integration can be updated by importing a reviewed new snapshot while keeping Amethys page and Core logic separate.

## Build and validation

From the Amethys-Launcher repository root:

```powershell
cargo fmt --all -- --check
cargo test --locked --workspace --all-targets
cargo check --locked --manifest-path prototypes/ghostengine-amethys-preview/Cargo.toml
cargo test --locked --manifest-path prototypes/ghostengine-amethys-preview/Cargo.toml --lib
cargo run --locked --release --manifest-path prototypes/ghostengine-amethys-preview/Cargo.toml
```

Create a portable Windows x64 package from the repository root with:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-desktop-windows.ps1
```

The script builds the desktop launcher, Core agent and `amethysctl` CLI, stages the fonts/covers beside the launcher and creates `dist/Amethys-Windows-x64.zip`. The GUI can detect and import installations covered by the discovery service. This is a portable ZIP, not an MSI installer. The layout adapts to the actual window size; CI captures smoke-test snapshots at 360×420, 1920×1080 and 3840×2160. Automated layout coverage does not replace manual validation on the user's PC.
