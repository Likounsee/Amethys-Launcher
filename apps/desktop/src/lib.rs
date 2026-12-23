//! Amethys Launcher desktop UI rendered by GhostEngine 2D V1 and connected to Amethys Core.
pub mod account_client;
pub mod account_export;
pub mod account_store;
pub mod core_client;
pub mod covers;
pub mod file_dialog;
pub mod gfx;
pub mod locale;
pub mod pages;
pub mod prices;
pub mod status;
pub mod update_service;
pub mod updates;

#[cfg(feature = "window")]
pub mod app;
