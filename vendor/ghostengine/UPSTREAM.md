# Vendored GhostEngine source

- Upstream repository: https://github.com/Likounsee/GhostEngine
- Upstream branch: `GhostEngine`
- Pinned commit: `e475d6375353e75039f4a76f6405134c6bf78d03`
- Upstream crate path: `ghostengine/crates/ghostengine`
- Local crate path: `vendor/ghostengine`

The contents of this directory are synchronized with the upstream crate at the pinned commit, including the crate manifest, Rust sources, examples, tests, fixtures and license notices. The snapshot is intentionally copied into Amethys so desktop builds do not depend on a moving Git branch.

To update it, review a specific GhostEngine commit, synchronize the complete crate directory, then update the pin in this file and `doc/technical/DESKTOP-APPLICATION.md`. Re-run the Amethys desktop Clippy, tests, headless page snapshots and platform builds before merging the update.

GhostEngine 2D V1 is CPU-first. This integration does not include GPU/hardware acceleration.
