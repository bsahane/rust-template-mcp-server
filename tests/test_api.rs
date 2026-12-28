#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{App, initialize_params};
use serde_json::{Value, json};

#[tokio::test]
async fn health_and_security_headers() {
    let app = App::open(&[("MCP_HOST_ENDPOINT", "https://mcp.example.com")]).await;
    let response = app.get("/health").send().await.unwrap();
    assert_eq!(response.status(), 200);
    let headers = response.headers().clone();
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert!(headers.contains_key("content-security-policy"));
    assert!(headers.contains_key("strict-transport-security"));
    assert!(headers.contains_key("x-request-id"));
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["status"], "healthy");
    assert_eq!(body["service"], "template-mcp-server");
    assert_eq!(app.get("/ready").send().await.unwrap().status(), 200);
    // Without authentication there is no login to offer.
    for path in ["/auth/authorize", "/.well-known/oauth-authorization-server"] {
        assert_eq!(app.get(path).send().await.unwrap().status(), 404, "{path}");
    }
}

#[tokio::test]
async fn request_ids_are_kept() {
    let app = App::open(&[]).await;
    let response = app
        .get("/health")
        .header("x-request-id", "abc")
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["x-request-id"], "abc");
}

#[tokio::test]
async fn forged_host_and_origin_are_refused() {
    let app = App::open(&[
        ("MCP_HOST_ENDPOINT", "https://mcp.example.com"),
        ("MCP_ALLOWED_HOSTS", "internal.svc"),
    ])
    .await;
    let status = async |name: &str, value: &str| {
        let request = app
            .mcp("initialize", initialize_params())
            .header(name, value);
        request.send().await.unwrap().status().as_u16()
    };
    for (host, expected) in [
        ("localhost:1234", 200),
        ("mcp.example.com", 200),
        ("internal.svc:8080", 200),
        ("evil.com", 403),
        ("mcp.example.com.evil.com", 403),
        ("localhost.evil.com", 403),
    ] {
        assert_eq!(status("host", host).await, expected, "{host}");
    }
    assert_eq!(status("origin", "https://evil.com").await, 403);
    // The path is part of the check too, however it is written.
    let slash = app
        .post("/mcp/")
        .header("host", "evil.com")
        .send()
        .await
        .unwrap();
    assert_eq!(slash.status(), 403);
}

#[tokio::test]
async fn cors_allows_only_listed_origins() {
    let app = App::open(&[
        ("CORS_ENABLED", "true"),
        ("CORS_ORIGINS", "https://ui.example.com"),
    ])
    .await;
    let preflight = async |origin: &str| {
        app.http
            .request(reqwest::Method::OPTIONS, format!("{}/mcp", app.url))
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .send()
            .await
            .unwrap()
    };
    let allowed = preflight("https://ui.example.com").await;
    assert_eq!(
        allowed.headers()["access-control-allow-origin"],
        "https://ui.example.com"
    );
    let refused = preflight("https://evil.com").await;
    assert!(
        !refused
            .headers()
            .contains_key("access-control-allow-origin")
    );
    let call = |origin| {
        app.mcp("tools/list", json!({}))
            .header("origin", origin)
            .send()
    };
    assert_eq!(call("https://ui.example.com").await.unwrap().status(), 200);
    assert_eq!(call("https://evil.com").await.unwrap().status(), 403);
}

#[tokio::test]
async fn oversized_and_malformed_bodies_are_refused() {
    let app = App::open(&[("MCP_MAX_BODY_BYTES", "1000")]).await;
    let code =
        json!({"name": "generate_code_review_prompt", "arguments": {"code": "x".repeat(2000)}});
    assert_eq!(
        app.mcp("tools/call", code).send().await.unwrap().status(),
        413
    );
    let garbage = app
        .post("/mcp")
        .header("accept", "application/json, text/event-stream")
        .header("content-type", "application/json")
        .body("{not json");
    assert!(garbage.send().await.unwrap().status().is_client_error());
    // Still serving.
    assert_eq!(app.get("/health").send().await.unwrap().status(), 200);
}
