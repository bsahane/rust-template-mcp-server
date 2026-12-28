//! MCP tools, one per file. Register new ones in `mcp.rs`.

pub mod code_review_tool;
pub mod multiply_tool;
pub mod redhat_logo_tool;

use rmcp::model::CallToolResult;
use serde_json::json;

/// A tool failure the calling model can read and react to (`isError: true`).
///
/// `error` is shown to the caller: describe what they did wrong, never internal details.
pub fn failure(operation: &str, error: &str, message: &str) -> CallToolResult {
    tracing::warn!(operation, error, "tool failed");
    CallToolResult::structured_error(json!({
        "status": "error",
        "operation": operation,
        "error": error,
        "message": message,
    }))
}
