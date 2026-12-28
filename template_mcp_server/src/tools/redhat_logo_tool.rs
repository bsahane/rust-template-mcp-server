//! Example of a static asset exposed as a tool.

use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::{model::CallToolResult, tool};
use serde_json::json;

/// Compiled into the binary, so there is no file to go missing at runtime.
static LOGO: &[u8] = include_bytes!("../assets/redhat.png");
static LOGO_BASE64: LazyLock<String> = LazyLock::new(|| STANDARD.encode(LOGO));

/// Return the Red Hat logo as a base64 encoded string.
///
/// TOOL_NAME=get_redhat_logo
/// DISPLAY_NAME=Get Red Hat Logo
/// USECASE=Retrieve Red Hat logo for presentations, documentation, or branding
/// INSTRUCTIONS=1. Call function (no parameters needed), 2. Receive base64-encoded logo data
/// INPUT_DESCRIPTION=No input parameters required
/// OUTPUT_DESCRIPTION=Object with status, operation, logo metadata (name, description, mimeType), base64 data, size info, and message
/// EXAMPLES=get_redhat_logo()
/// PREREQUISITES=None
/// RELATED_TOOLS=None - standalone asset retrieval
#[tool(
    title = "Get Red Hat Logo",
    annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
)]
pub fn get_redhat_logo() -> CallToolResult {
    CallToolResult::structured(json!({
        "status": "success",
        "operation": "get_redhat_logo",
        "name": "Red Hat Logo",
        "description": "Red Hat logo as base64 encoded PNG",
        "mimeType": "image/png",
        "data": *LOGO_BASE64,
        "size_bytes": LOGO.len(),
        "message": "Successfully retrieved Red Hat logo",
    }))
}
