//! Prometheus metrics. Recording is a no-op unless `METRICS_PORT` installs the exporter.

use std::time::{Duration, Instant};

use axum::{
    Router,
    extract::{MatchedPath, Request},
    middleware::Next,
    response::Response,
    routing::get,
};
use metrics_exporter_prometheus::{BuildError, PrometheusBuilder};

/// Install the global recorder and return the router that serves `/metrics`. Needs a Tokio
/// runtime.
pub fn exporter() -> Result<Router, BuildError> {
    let handle = PrometheusBuilder::new()
        .set_buckets(&[0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 30.0])?
        .install_recorder()?;
    let upkeep = handle.clone();
    tokio::spawn(async move {
        // Without this, samples pile up in memory while nobody scrapes.
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        loop {
            interval.tick().await;
            upkeep.run_upkeep();
        }
    });
    Ok(Router::new().route("/metrics", get(move || async move { handle.render() })))
}

/// Middleware: log, count and time every request. Labels are bounded (route template, known
/// methods) so clients cannot blow up the number of series.
pub async fn track_http(request: Request, next: Next) -> Response {
    let method = match request.method().as_str() {
        "GET" => "GET",
        "POST" => "POST",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        "HEAD" => "HEAD",
        _ => "OTHER",
    };
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |p| p.as_str().to_owned());
    let start = Instant::now();
    let response = next.run(request).await;
    let status = response.status().as_u16();
    // Probes hit these every few seconds and would drown out real traffic.
    if !matches!(path.as_str(), "/health" | "/ready") {
        tracing::info!(
            status,
            duration_ms = start.elapsed().as_millis() as u64,
            "request served"
        );
    }
    metrics::counter!("http_requests_total", "method" => method, "path" => path.clone(), "status" => status.to_string())
        .increment(1);
    metrics::histogram!("http_request_duration_seconds", "method" => method, "path" => path)
        .record(start.elapsed().as_secs_f64());
    response
}

pub fn track_tool(tool: &str, outcome: &'static str, start: Instant) {
    metrics::counter!("mcp_tool_calls_total", "tool" => tool.to_owned(), "outcome" => outcome)
        .increment(1);
    metrics::histogram!("mcp_tool_duration_seconds", "tool" => tool.to_owned())
        .record(start.elapsed().as_secs_f64());
}
