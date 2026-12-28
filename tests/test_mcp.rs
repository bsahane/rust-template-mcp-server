#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use common::{App, initialize_params};
use serde_json::{Value, json};

const TOOLS: [&str; 3] = [
    "generate_code_review_prompt",
    "get_redhat_logo",
    "multiply_numbers",
];

fn tool_names(body: &Value) -> Vec<&str> {
    let tools = body["result"]["tools"].as_array().unwrap();
    let mut names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    names
}

#[tokio::test]
async fn stateless_requests_need_no_session() {
    let app = App::open(&[]).await;
    let response = app
        .mcp("initialize", initialize_params())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(!response.headers().contains_key("mcp-session-id"));
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["result"]["serverInfo"]["name"], "template-mcp-server");

    let body: Value = app
        .mcp("tools/list", json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tool_names(&body), TOOLS);

    let body = app.call_tool("no_such_tool", json!({})).await;
    assert_eq!(body["error"]["code"], -32602);
}

#[tokio::test]
async fn session_mode_requires_the_session() {
    let app = App::open(&[("MCP_STATELESS", "false")]).await;
    let response = app
        .mcp("initialize", initialize_params())
        .send()
        .await
        .unwrap();
    let session = response.headers()["mcp-session-id"].clone();
    let _ = response.text().await.unwrap();

    let list = || app.mcp("tools/list", json!({}));
    assert!(list().send().await.unwrap().status().is_client_error());
    let stranger = list()
        .header("mcp-session-id", "nope")
        .send()
        .await
        .unwrap();
    assert!(stranger.status().is_client_error());

    let initialized = app
        .post("/mcp")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-session-id", &session)
        .json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .send()
        .await
        .unwrap();
    assert_eq!(initialized.status(), 202);
    let body = list()
        .header("mcp-session-id", &session)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(body.contains("multiply_numbers"), "{body}");
}

#[tokio::test]
async fn sse_transport() {
    let app = App::open(&[("MCP_TRANSPORT_PROTOCOL", "sse")]).await;
    let mut stream = app.get("/sse").send().await.unwrap();
    assert_eq!(stream.headers()["content-type"], "text/event-stream");
    let mut buffer = String::new();
    // Collect events until one contains `wanted`.
    let mut read_until = async |wanted: &str| -> String {
        let read = async {
            while !(buffer.contains(wanted) && buffer.ends_with("\n\n")) {
                buffer.push_str(
                    std::str::from_utf8(&stream.chunk().await.unwrap().unwrap()).unwrap(),
                );
            }
        };
        tokio::time::timeout(Duration::from_secs(5), read)
            .await
            .expect(wanted);
        std::mem::take(&mut buffer)
    };

    let endpoint = read_until("endpoint").await;
    let path = endpoint
        .lines()
        .find_map(|l| l.strip_prefix("data: "))
        .unwrap()
        .to_owned();
    let send = async |message: Value| {
        let response = app.post(&path).json(&message).send().await.unwrap();
        assert_eq!(response.status(), 202);
    };
    send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": initialize_params()}))
        .await;
    assert!(
        read_until("serverInfo")
            .await
            .contains("template-mcp-server")
    );
    send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
    let call = json!({"name": "multiply_numbers", "arguments": {"a": 6, "b": 7}});
    send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": call})).await;
    assert!(read_until("\"id\":2").await.contains("42.0"));

    let unknown = app
        .post("/sse/message?session_id=nope")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}));
    assert_eq!(unknown.send().await.unwrap().status(), 404);

    // Shutdown must end the stream, or a rolling update would hang on it.
    app.shutdown.cancel();
    let end = async { while let Ok(Some(_)) = stream.chunk().await {} };
    tokio::time::timeout(Duration::from_secs(5), end)
        .await
        .expect("stream did not end");
    // The session went away with its stream.
    let gone = app
        .post(&path)
        .json(&json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
    assert_eq!(gone.send().await.unwrap().status(), 404);
}
