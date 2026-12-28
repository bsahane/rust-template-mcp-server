//! Example of a small CPU-bound tool.

use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::failure;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MultiplyParams {
    /// First number to multiply
    pub a: f64,
    /// Second number to multiply
    pub b: f64,
}

/// Multiply two numbers.
///
/// TOOL_NAME=multiply_numbers
/// DISPLAY_NAME=Number Multiplication
/// USECASE=Multiply two (floating point) numbers together
/// INSTRUCTIONS=1. Provide two numeric values (int or float), 2. Call function, 3. Receive result
/// INPUT_DESCRIPTION=Two parameters: a (number), b (number). Examples: (4, 5), (3.14, 2.0), (-1, 10)
/// OUTPUT_DESCRIPTION=Object with status, operation, input values (a, b), result, and message
/// EXAMPLES=multiply_numbers(4, 5), multiply_numbers(3.14, 2.0)
/// PREREQUISITES=None - standalone arithmetic operation
/// RELATED_TOOLS=None - basic math operation
#[tool(
    title = "Number Multiplication",
    annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
)]
pub fn multiply_numbers(
    Parameters(MultiplyParams { a, b }): Parameters<MultiplyParams>,
) -> CallToolResult {
    let result = a * b;
    // JSON has no infinity; without this check an overflow would silently become null.
    if !result.is_finite() {
        return failure(
            "multiplication",
            "Result is out of range for a 64-bit float",
            "Failed to perform multiplication",
        );
    }
    CallToolResult::structured(json!({
        "status": "success",
        "operation": "multiplication",
        "a": a,
        "b": b,
        "result": result,
        "message": format!("Successfully multiplied {a:?} and {b:?}"),
    }))
}
