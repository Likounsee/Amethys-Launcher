# Amethys Launcher desktop application

The current desktop application is rendered by **GhostEngine 2D V1**. This is the application implementation, not a visual preview or a mockup. Its pages use Amethys Core data and are drawn into GhostEngine's CPU framebuffer.

## Architecture

- `src/app.rs` owns application state, navigation, input handling, asynchronous Core requests and frame scheduling.
- `src/pages.rs` owns the page layouts and page content: Library, Store, product details and Settings.
- `src/gfx.rs` contains Amethys visual tokens and drawing helpers built exclusively on GhostEngine's public 2D drawing API.
- `src/window_main.rs` connects the application to GhostEngine's public `DesktopHost` API.
- `../../vendor/ghostengine` is the reviewed, pinned GhostEngine source snapshot.
- Amethys Core remains the only owner of the persistent game library and catalogue data; the desktop app communicates through the versioned IPC client.

## GhostEngine 2D V1 integration

The vendored engine snapshot is synchronized from [Likounsee/GhostEngine](https://github.com/Likounsee/GhostEngine), branch `GhostEngine`, commit `e475d6375353e75039f4a76f6405134c6bf78d03`.

The application uses GhostEngine's CPU rasterizer, framebuffer, text and texture functions, plus its common desktop host. The host uses Winit for native events/window lifecycle and Softbuffer to present the CPU framebuffer. This does **not** enable GPU acceleration; hardware acceleration remains a later GhostEngine phase.

The application handles normalized input and lifecycle events through `ghostengine::prelude`. GhostEngine owns framebuffer resizing and native presentation. Amethys owns page layout, navigation and business state. The pages are not implemented as a separate renderer.

## Build and test

Rust 1.87 or newer is required by the current GhostEngine 2D V1 snapshot.

From the repository root, generate the desktop workspace lockfile once, then run the checks:

```powershell
cargo generate-lockfile --manifest-path apps/desktop/Cargo.toml
cargo clippy --locked --manifest-path apps/desktop/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path apps/desktop/Cargo.toml --all-targets
cargo run --locked --release --manifest-path apps/desktop/Cargo.toml --bin amethys-launcher
```

The desktop package script also builds the Core agent and CLI and creates a portable Windows x64 archive:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package-desktop-windows.ps1
```

For architecture, page compatibility and validation details, see [DESKTOP-APPLICATION.md](../../doc/technical/DESKTOP-APPLICATION.md).
