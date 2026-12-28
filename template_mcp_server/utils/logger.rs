//! Structured JSON logging to stdout.

use tracing_subscriber::EnvFilter;

/// Map the template's (Python-style) level names to a filter.
///
/// `DEBUG` applies to this crate only: HTTP and SQL libraries can print headers, bodies and
/// bind values at debug level, which would put tokens in the logs. Set `RUST_LOG` to override.
fn directives(level: &str) -> &'static str {
    match level {
        "DEBUG" => "info,rmcp=warn,template_mcp_server=debug",
        "WARNING" => "warn",
        "ERROR" | "CRITICAL" => "error",
        // rmcp logs three lines per request at info; `track_http` already logs one.
        _ => "info,rmcp=warn",
    }
}

pub fn init(level: &str) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| directives(level).into());
    // Err only means a subscriber is already installed (tests), which is fine.
    let _ = tracing_subscriber::fmt()
        .json()
        .flatten_event(true)
        .with_span_list(false)
        .with_env_filter(filter)
        .try_init();
}
