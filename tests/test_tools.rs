#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::App;
use serde_json::{Value, json};

/// The structured result, after checking the text copy older clients read agrees with it.
async fn call(app: &App, name: &str, arguments: Value) -> (bool, Value) {
    let body = app.call_tool(name, arguments).await;
    let result = &body["result"];
    let text = result["content"][0]["text"].as_str().unwrap();
    let structured = result["structuredContent"].clone();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), structured);
    (result["isError"] == json!(true), structured)
}

#[tokio::test]
async fn multiply() {
    let app = App::open(&[]).await;
    let (is_error, result) = call(&app, "multiply_numbers", json!({"a": 4, "b": 2.5})).await;
    assert!(!is_error);
    // Byte for byte what the Python template returns.
    let expected = json!({
        "status": "success", "operation": "multiplication", "a": 4.0, "b": 2.5, "result": 10.0,
        "message": "Successfully multiplied 4.0 and 2.5",
    });
    assert_eq!(result, expected);

    let (is_error, result) = call(&app, "multiply_numbers", json!({"a": 1e308, "b": 10})).await;
    assert!(is_error && result["status"] == "error");

    let body = app
        .call_tool("multiply_numbers", json!({"a": "x", "b": 1}))
        .await;
    assert_eq!(body["result"]["isError"], true, "{body}");
}

#[tokio::test]
async fn code_review_prompt() {
    let app = App::open(&[]).await;
    let arguments = json!({"code": "print(1)", "language": "ruby"});
    let (is_error, result) = call(&app, "generate_code_review_prompt", arguments).await;
    assert!(!is_error && result["status"] == "success");
    assert!(result.to_string().contains("print(1)"));
    let (is_error, _) = call(&app, "generate_code_review_prompt", json!({"code": ""})).await;
    assert!(is_error);
}

#[tokio::test]
async fn logo_is_a_png() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let app = App::open(&[]).await;
    let (is_error, result) = call(&app, "get_redhat_logo", json!({})).await;
    assert!(!is_error);
    let png = STANDARD.decode(result["data"].as_str().unwrap()).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}
