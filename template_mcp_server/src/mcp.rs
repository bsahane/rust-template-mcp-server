//! The MCP server: tool registration and dispatch.
//!
//! Tools-first, like the Python template: no resources or prompts, only tools.

use std::{panic::AssertUnwindSafe, sync::Arc, time::Instant};

use futures::FutureExt;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, tool::ToolCallContext},
    model::{
        CallToolRequestParams, CallToolResponse, Implementation, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};

use crate::{
    settings::Settings,
    tools::{
        code_review_tool::{generate_code_review_prompt, generate_code_review_prompt_tool_attr},
        multiply_tool::{multiply_numbers, multiply_numbers_tool_attr},
        redhat_logo_tool::{get_redhat_logo, get_redhat_logo_tool_attr},
    },
    utils::metrics::track_tool,
};

/// Cheap to clone: one is made per request in stateless mode.
#[derive(Clone)]
pub struct TemplateMcpServer {
    tools: Arc<ToolRouter<Self>>,
    /// For tools that need configuration; see `tools/README.md`.
    pub settings: Arc<Settings>,
}

impl TemplateMcpServer {
    pub fn new(settings: Arc<Settings>) -> Self {
        // Register new tools here, one line each.
        let tools = ToolRouter::new()
            .with_route((multiply_numbers_tool_attr(), multiply_numbers))
            .with_route((
                generate_code_review_prompt_tool_attr(),
                generate_code_review_prompt,
            ))
            .with_route((get_redhat_logo_tool_attr(), get_redhat_logo));
        Self {
            tools: Arc::new(tools),
            settings,
        }
    }
}

impl ServerHandler for TemplateMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tools.list_all()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.get(name).cloned()
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.clone();
        // An unknown name comes from the client, so it must not become a metric label.
        let known = self.tools.has_route(&name);
        let start = Instant::now();
        let call = self
            .tools
            .call(ToolCallContext::new(self, request, context));
        let result = catch_panic(call).await;
        let outcome = match &result {
            Ok(CallToolResponse::Complete(r)) if r.is_error == Some(true) => "error",
            Ok(_) => "success",
            Err(_) => "error",
        };
        track_tool(if known { &name } else { "unknown" }, outcome, start);
        // Arguments and results can hold user data, so only the name and outcome are logged.
        tracing::info!(tool = %name, outcome, duration_ms = start.elapsed().as_millis() as u64, "tool call");
        result
    }
}

/// Turn a panic in a tool into an error. The SDK runs each call in its own task, so otherwise
/// the caller would hear nothing until the request times out.
async fn catch_panic<T>(call: impl Future<Output = Result<T, ErrorData>>) -> Result<T, ErrorData> {
    AssertUnwindSafe(call)
        .catch_unwind()
        .await
        .unwrap_or_else(|_| Err(ErrorData::internal_error("The tool failed", None)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_becomes_an_error_without_its_message() {
        let error = catch_panic::<()>(async { panic!("secret detail") })
            .await
            .unwrap_err();
        assert!(!error.message.contains("secret"));
    }
}
