//! Backend library facade.
//!
//! The application binary keeps its own `mod` declarations; this facade exists
//! so `tests/*.rs` can exercise the real handlers/engine without starting an
//! HTTP server. No business logic lives here.

pub mod api;
pub mod assets;
pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod mail;
pub mod reminders;
pub mod router;
