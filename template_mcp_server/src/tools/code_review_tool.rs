//! Example of a prompt exposed as a tool, so every MCP client can use it.

use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::failure;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CodeReviewParams {
    /// The source code to be reviewed
    pub code: String,
    /// Programming language of the code
    #[serde(default = "default_language")]
    pub language: String,
}

fn default_language() -> String {
    "python".to_owned()
}

/// Generate a structured code review prompt.
///
/// TOOL_NAME=generate_code_review_prompt
/// DISPLAY_NAME=Code Review Prompt Generator
/// USECASE=Analyze code for quality, bugs, and improvements using external AI service
/// INSTRUCTIONS=1. Provide source code as string, 2. Specify programming language, 3. Receive formatted review prompt
/// INPUT_DESCRIPTION=code (string): source code to review, language (string, optional): programming language (default: "python")
/// OUTPUT_DESCRIPTION=Object with status, operation, language, formatted prompt text, and message
/// EXAMPLES=generate_code_review_prompt("def hello(): print('world')", "python")
/// PREREQUISITES=Have source code ready for analysis
/// RELATED_TOOLS=None - generates prompts for external AI analysis
#[tool(
    title = "Code Review Prompt Generator",
    annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
)]
pub fn generate_code_review_prompt(
    Parameters(CodeReviewParams { code, language }): Parameters<CodeReviewParams>,
) -> CallToolResult {
    for (value, error) in [
        (&code, "Code must be a non-empty string"),
        (&language, "Language must be a non-empty string"),
    ] {
        if value.is_empty() {
            return failure(
                "code_review_prompt",
                error,
                "Failed to generate code review prompt",
            );
        }
    }
    let prompt = format!(
        "Please review the following {language} code:

```{language}
{code}
```

Focus on:
- Code quality and readability
- Potential bugs or issues
- Best practices
- Performance considerations
"
    );
    CallToolResult::structured(json!({
        "status": "success",
        "operation": "code_review_prompt",
        "language": language,
        "prompt": prompt,
        "message": format!("Successfully generated code review prompt for {language}"),
    }))
}
