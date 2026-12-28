# Tools

| Tool | File | Purpose |
|---|---|---|
| `multiply_numbers` | `multiply_tool.rs` | Multiplies two numbers |
| `generate_code_review_prompt` | `code_review_tool.rs` | Builds a code review prompt |
| `get_redhat_logo` | `redhat_logo_tool.rs` | Returns the logo as base64 |

The [tutorial](../../../docs/tutorial.md) adds a tool step by step.

## Conventions

- One file per tool, registered with one line in `mcp.rs`.
- The parameter struct is the schema: Rust types and `///` comments become the JSON Schema that agents read. Wrong types are refused before your code runs.
- The function's `///` comment is the tool description. The `USECASE=` and `INSTRUCTIONS=` lines help agents decide when to call it.
- Return `CallToolResult::structured(json!({...}))` on success and `failure(...)` when the caller did something wrong. `failure` sets `isError`, so the model knows to try again.
- Never put internal details in a `failure` message. Log them instead.
- Use `async fn` for anything that waits. Run work that keeps a CPU busy for more than about a millisecond in `tokio::task::spawn_blocking`.
- Set `annotations` honestly: clients use `read_only_hint` to decide whether to ask the user first.

## Who is calling?

With authentication on, the caller's token claims are in the request. Take `Extension<axum::http::request::Parts>` as a parameter (from `rmcp::handler::server::tool`) and read `parts.extensions.get::<Arc<Claims>>()`. Check permissions there: a valid token proves who the caller is, not what they may do.
