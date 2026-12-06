//! Amethys Launcher desktop UI rendered by GhostEngine 2D V1 and connected to Amethys Core.
pub mod core_client;
pub mod covers;
pub mod file_dialog;
pub mod gfx;
pub mod locale;
pub mod pages;
pub mod prices;
pub mod status;
pub mod updates;
pub mod update_service;

#[cfg(feature = "window")]
pub mod app;
