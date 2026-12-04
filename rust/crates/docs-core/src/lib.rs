//! Platform-independent core of the Nyuchi docs MCP Worker.
//!
//! The Worker crate adapts Cloudflare bindings to [`platform::Platform`]; all
//! protocol, tool, auth and config logic lives here so it can be tested natively.
#![cfg_attr(test, allow(clippy::unwrap_used))] // tests assert with unwrap by design

pub mod app;
pub mod auth;
pub mod config;
pub mod cors;
pub mod docs;
pub mod jsutil;
pub mod mcp;
pub mod platform;
pub mod tools;
