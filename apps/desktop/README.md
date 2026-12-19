# Amethys Launcher desktop application

The current desktop application is rendered by **GhostEngine 2D V1**. This is the application implementation, not a visual preview or a mockup. Its pages use Amethys Core data and are drawn into GhostEngine's CPU framebuffer.

## Architecture

- `src/app.rs` owns application state, navigation, input handling, asynchronous Core requests and frame scheduling.
- `src/account_client.rs` implements the typed HTTPS client for account registration, MFA, rotating sessions and session management.
- `src/account_store.rs` stores an opt-in refresh token and account email in the native OS credential vault (Windows Credential Manager, macOS Keychain, Linux Secret Service). Access tokens and passwords are never persisted.
- `src/pages.rs` owns the page layouts and page content: Library, Store, product details, Settings and the full-window account flow.
- `src/gfx.rs` contains Amethys visual tokens and drawing helpers built exclusively on GhostEngine's public 2D drawing API.
- `src/window_main.rs` connects the application to GhostEngine's public `DesktopHost` API.
- `../../vendor/ghostengine` is the reviewed, pinned GhostEngine source snapshot.
- Amethys Core remains the only owner of the persistent game library and catalogue data; the desktop app communicates through the versioned IPC client.

## GhostEngine 2D V1 integration

The vendored engine snapshot is synchronized from [Likounsee/GhostEngine](https://github.com/Likounsee/GhostEngine), branch `GhostEngine`, commit `e475d6375353e75039f4a76f6405134c6bf78d03`.

The application uses GhostEngine's CPU rasterizer, framebuffer, text and texture functions, plus its common desktop host. The host uses Winit for native events/window lifecycle and Softbuffer to present the CPU framebuffer. This does **not** enable GPU acceleration; hardware acceleration remains a later GhostEngine phase.

The application handles normalized input and lifecycle events through `ghostengine::prelude`. GhostEngine owns framebuffer resizing and native presentation. Amethys owns page layout, navigation and business state. The pages are not implemented as a separate renderer.

## Build and test

Use the Rust toolchain required by `apps/desktop/Cargo.toml` (`rust-version = "1.100"`) and the pinned GhostEngine snapshot.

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

## Account and security

The account window connects to the production account API at `https://api.likounsee.com` by default. `AMETHYS_ACCOUNT_API_URL` overrides this origin for local development or staging; HTTPS is required except for loopback development endpoints. The client validates the origin and exposes a readiness/identity check before authenticated operations. The account window opens from the account entry in the sidebar, the startup sign-in prompt or profile editing; it is no longer a Settings category. The window is full-screen, can be closed with its close control or Escape, and returns to the previous page.

The desktop flow supports registration, email verification, first-factor TOTP setup and recovery after an expired/lost onboarding token, password + TOTP login, TOTP step-up authentication, active-session listing, individual/other-session revocation and logout. HTTP work runs on worker threads and does not block GhostEngine's frame loop.

On Windows 10 version 1903 and later, passkey enrollment and authentication use the native Windows WebAuthn API. Windows Hello (or a configured Windows FIDO2 authenticator) opens its own trusted system UI directly from the Launcher; no browser window or hosted `passkey-bridge.html` page is opened. The native client uses the server-issued WebAuthn ceremony options and returns the authenticator response unchanged to the existing account API verifier. The configured `AMETHYS_PASSKEY_WEB_ORIGIN` (or `WEBAUTHN_RP_ORIGIN`) must exactly match the account server's `WEBAUTHN_RP_ORIGIN`; it is used in WebAuthn client data and does not need to resolve in DNS for the native Windows flow. Other desktop platforms continue to use the browser bridge.

“Rester connecté” is opt-in and disabled by default. When enabled, only the rotating refresh token and account email are stored in the operating system credential vault. The access token stays in memory; refresh rotation runs in the background before expiry. Logout removes the saved credential. If the OS vault is unavailable, normal non-persistent login remains usable and the UI reports that persistent storage could not be enabled.

The account UI also exposes the server-backed recovery and profile flows:

- After TOTP activation, the next successful sign-in requests recovery codes and displays them once. The user must save them before leaving that screen.
- A login challenge that advertises recovery support can be completed with a recovery code.
- Password reset uses the account server's request and confirmation endpoints; reset tokens can be pasted directly into the confirmation screen.
- The signed-in profile displays synchronized play time, games played through Amethys, unlocked achievements and recent activity.
- Public profiles can be opened from a friend entry or from the account window using the friend-handle field. Only fields returned by the account server are displayed; private, friends-only and unknown profiles intentionally share the same unavailable state.
- The account entry is part of the sidebar (avatar, display name and handle when signed in), rather than a floating badge in the page header.

The account server currently does not expose another user's friend list, mutual friends, messages, online presence or owned-game library, so the desktop UI does not fabricate those sections.

The desktop client does not require an external account provider of its own. A real SMTP provider account is only needed when deploying the account server to send verification emails.
