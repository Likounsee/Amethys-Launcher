//! Authentication and server-side session primitives.
//!
//! HTTP handlers must derive account/session identity exclusively from a
//! successfully validated access token, never from client-supplied account IDs.

pub mod email_change;
pub mod login_challenge;
pub mod login_rate_limit;
pub mod password;
pub mod password_reset;
pub mod registration;
pub mod session;
