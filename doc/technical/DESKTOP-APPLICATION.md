# Amethys Launcher — desktop application and GhostEngine 2D V1

The current `main` desktop application is a real Amethys client rendered by GhostEngine 2D V1. It is no longer treated as a preview-only renderer. The published 0.2.0 archive remains a historical experimental preview; this document describes the current development implementation.

## Repositories and pinned engine source

- Application: [Amethys-Launcher](https://github.com/Likounsee/Amethys-Launcher), `apps/desktop`.
- Rendering engine: [GhostEngine](https://github.com/Likounsee/GhostEngine), branch `GhostEngine`.
- Vendored engine revision: `e475d6375353e75039f4a76f6405134c6bf78d03`.
- Local engine source: `vendor/ghostengine`.

The engine is vendored intentionally so an Amethys checkout builds against a reviewed, fixed source revision. Updating GhostEngine is an explicit source synchronization, followed by application compatibility work and CI. The vendor folder includes the engine crate, its examples, its own tests and fixtures, and the MIT/Apache and third-party dependency notices.

## Responsibility boundaries

| Area | Owner |
| --- | --- |
| 2D rasterization, text and texture sampling, framebuffer and composition | GhostEngine |
| Native desktop window, normalized native input and CPU-framebuffer presentation | GhostEngine `DesktopHost` |
| Page content, layout, navigation and launcher interactions | Amethys desktop application |
| Game library, catalogue, discovery and persistent state | Amethys Core |
| Hardware/GPU acceleration | Future GhostEngine phase; not part of this integration |

The Amethys page code does not create a second renderer. `gfx.rs` calls GhostEngine's public rasterization, text, texture and effects APIs. `pages.rs` prepares the Library, Store, product and Settings pages. `app.rs` handles state, interaction and frame updates.

## Native host integration

The application imports the stable application-facing API from `ghostengine::prelude`:

- `DesktopHost` creates the native window and owns the event loop.
- `HostEvent` provides normalized input, resize, focus and close events.
- `HostRunControl` selects exit, event-driven waiting or paced redraw.
- The host resizes the CPU framebuffer for the physical drawable and presents it through Softbuffer.

The desktop callback does not depend on Winit types. Amethys translates the normalized input frame into its application state and returns a redraw policy. Animated UI work is paced by the host rather than blocking the event loop with a sleep. This keeps input and window events responsive while animations and background Core requests are active.

## 2D page compatibility

The existing Amethys visual language and page content are retained. The migration targets the finalized GhostEngine 2D API, not a new feature set for the engine:

- Recheck all page drawing calls against the public 2D crate API.
- Keep Amethys-specific layout, page state and hit regions in the application.
- Use GhostEngine's framebuffer dimensions after native resize and DPI changes.
- Keep text, images, gradients, clipping, shadows and anti-aliased shapes on GhostEngine paths.
- Keep headless snapshots on the same `App::frame` path used by the desktop host.
- Do not introduce a GPU backend or assume hardware acceleration is available.

Future GhostEngine 2D work may improve quality or performance, but the application must not rely on unimplemented or speculative APIs.

## Build and validation

The current engine snapshot requires Rust 1.87 or newer.

From the repository root:

```powershell
cargo update --manifest-path apps/desktop/Cargo.toml
cargo clippy --manifest-path apps/desktop/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path apps/desktop/Cargo.toml --all-targets
cargo build --release --manifest-path apps/desktop/Cargo.toml --bin amethys-launcher
```

The desktop CI compiles and tests the vendored GhostEngine crate and Amethys pages together. The Windows desktop workflow also runs the same headless `App::frame` interaction replay at 1280×720 (720p), 1920×1080 (1080p), 2560×1440 (1440p) and 3840×2160 (2160p), with a seeded local game so both the library card and local game-detail page are exercised. These captures verify page rendering and navigation paths without claiming to replace interactive testing on a physical desktop.

## Known boundary

GhostEngine 2D V1 is CPU-first. This integration does not add GPU/hardware acceleration. The engine's native desktop path uses Winit and Softbuffer to display the CPU framebuffer. The later acceleration phase can change the presentation/performance path without requiring Amethys to own a separate renderer or rewrite its page model.
