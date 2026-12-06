# Website screenshots — capture guide for Amethys 0.3.6

The refreshed website will use screenshots captured from the real Windows application. Please capture the actual UI at its normal size; do not add mock games, fake prices, edited platform logos or promotional overlays.

## Capture setup

- Use the latest installed 0.3.6 build.
- Use a 16:10 or 16:9 desktop window, ideally 1600×1000 or 1600×900. Maximize the launcher if the layout looks best that way.
- Keep the whole application window visible, including its sidebar, title/header and relevant content. Avoid cropping controls or stretching the image.
- Use dark mode and a single consistent accent colour across all captures.
- Wait for loading indicators to finish. Avoid open menus, tooltips, dialogs, mouse cursors over important content and notifications.
- Use real installed games and real catalogue entries. Do not show simulated prices as real offers; if a price-preview mode is enabled, leave it off for website captures.
- Hide personal information, Windows account names, private paths, email addresses, serials and unrelated desktop windows.
- Save lossless PNG files. Do not recompress them or add a frame; the website pipeline can generate optimized WebP derivatives later.

## Required captures

1. `01-library.png` — **Main library**
   - Open the Library page.
   - Show a populated grid with several real games, recognizable covers and a mix of titles.
   - Keep the sidebar and library toolbar visible; clear any search query and avoid an empty filter.
   - Prefer a balanced grid with no selected-game overlay.

2. `02-game-details.png` — **A real game detail page**
   - Open the details page for a game actually present in your library or catalogue.
   - Show its real cover, title, available metadata and the actions that currently work.
   - Choose a game with enough verified information to make the page look complete.

3. `03-store-catalogue.png` — **Store / catalogue**
   - Open the Store page and wait for catalogue loading to finish.
   - Show a populated set of real catalogue entries with their real covers and titles.
   - Do not enable preview prices or imply that unavailable prices are live offers.

4. `04-discovery.png` — **Installed-game discovery**
   - Open the library discovery/import flow and run a scan.
   - Capture the actual detected results from your PC, with source/launcher labels visible where available.
   - Do not expose private installation paths. If the screen has no useful detected results, tell me rather than manufacturing a screenshot.

5. `05-settings-general.png` — **General settings**
   - Open Paramètres → Général.
   - Show the new “Laisser Amethys Core actif après fermeture” option switched **off**, matching your chosen configuration.
   - Keep the rest of the settings panel visible where possible.

6. `06-settings-appearance.png` — **Appearance**
   - Open Paramètres → Apparence.
   - Show the accent-colour choices and the selected colour clearly.
   - Keep the UI in dark mode.

## Optional capture

7. `07-store-game-details.png` — **A catalogue product detail**
   - If the Store supports a populated product detail page with real metadata, capture one.
   - If that screen is incomplete or relies on placeholder data, skip it.

## Sending the captures

Send the six required PNGs here, either individually or in one ZIP. Keep the filenames above. If you cannot capture one of the screens because the feature is not available in the installed build, skip it and tell me which screen was unavailable; the website will only claim and show features that are actually present.
