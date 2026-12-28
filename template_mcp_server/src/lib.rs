//! Template MCP Server: a Rust port of the Red Hat Python MCP server template.

pub mod api;
pub mod mcp;
pub mod oauth;
pub mod settings;
pub mod sse;
pub mod storage;
pub mod tools;

#[path = "../utils/mod.rs"]
pub mod utils;
