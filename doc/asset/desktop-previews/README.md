# Desktop UI previews

This directory contains two formats with distinct purposes:

- PNG files are historical desktop UI captures retained for documentation and design reference. They are not loaded by the application at runtime.
- WebP files are optimized copies used by the GitHub Pages website in `website/index.html`.

The maintained desktop application source is in `apps/desktop/`. Its GhostEngine dependency is the pinned source snapshot in `vendor/ghostengine/`. These captures are not an alternative implementation and must not be copied over the maintained source tree.
