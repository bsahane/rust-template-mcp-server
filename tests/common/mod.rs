//! Shared helpers: build settings from pairs and run the app on a free port.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(dead_code)] // each test file uses a different subset

pub mod sso;

use std::collections::HashMap;

use serde_json::{Value, json};
use template_mcp_server::{
    api::build_app,
    settings::{Settings, SettingsError},
    storage::storage_service::StorageService,
};
use tokio_util::sync::CancellationToken;

pub fn try_settings(vars: &[(&str, &str)]) -> Result<Settings, SettingsError> {
    let vars: HashMap<_, _> = vars.iter().copied().collect();
    Settings::from_lookup(&|key| vars.get(key).map(|v| (*v).to_owned()))
}

pub fn settings(vars: &[(&str, &str)]) -> Settings {
    try_settings(vars).unwrap()
}

pub struct App {
    pub url: String,
    pub http: reqwest::Client,
    pub shutdown: CancellationToken,
}

impl App {
    pub async fn start(settings: Settings, storage: Option<StorageService>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        Self::start_on(listener, settings, storage)
    }

    pub fn start_on(
        listener: tokio::net::TcpListener,
        settings: Settings,
        storage: Option<StorageService>,
    ) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let shutdown = CancellationToken::new();
        let app = build_app(settings, storage, shutdown.clone()).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .unwrap();
        Self {
            url,
            http,
            shutdown,
        }
    }

    /// The app without authentication, plus extra settings.
    pub async fn open(vars: &[(&str, &str)]) -> Self {
        let vars = [&[("ENABLE_AUTH", "false")], vars].concat();
        Self::start(settings(&vars), None).await
    }

    pub fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.http.get(format!("{}{path}", self.url))
    }

    pub fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.http.post(format!("{}{path}", self.url))
    }

    /// A JSON-RPC request to `/mcp`, with the headers Streamable HTTP requires.
    pub fn mcp(&self, method: &str, params: Value) -> reqwest::RequestBuilder {
        self.post("/mcp")
            .header("accept", "application/json, text/event-stream")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
    }

    pub async fn call_tool(&self, name: &str, arguments: Value) -> Value {
        let params = json!({"name": name, "arguments": arguments});
        let response = self.mcp("tools/call", params).send().await.unwrap();
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }
}

pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": "2025-06-18",
        "capabilities": {},
        "clientInfo": {"name": "test", "version": "1"},
    })
}
