//! Authentication and server-side session primitives.
//!
//! HTTP handlers must derive account/session identity exclusively from a
//! successfully validated access token, never from client-supplied account IDs.

pub mod password;
pub mod session;
