//! A stand-in SSO provider, and the app wired to it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(dead_code)] // each test file uses a different subset

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{Form, Json, Router, extract::State, http::StatusCode, routing::post};
use serde_json::{Value, json};
use template_mcp_server::{
    oauth::service::code_challenge, storage::storage_service::StorageService,
};

use super::{App, settings};

pub const CLIENT_SECRET: &str = "sso-client-secret";

#[derive(Default)]
pub struct Provider {
    /// Set by a test after it "logs in": SSO code -> PKCE challenge.
    pub codes: HashMap<String, String>,
    pub refresh_token: String,
    pub issued: usize,
    pub introspections: usize,
    pub revoked: Vec<String>,
    pub down: bool,
}

pub type Sso = Arc<Mutex<Provider>>;
type Body = Form<HashMap<String, String>>;
type Reply = (StatusCode, Json<Value>);

const DOWN: StatusCode = StatusCode::BAD_GATEWAY;

fn refused(provider: &Provider, form: &HashMap<String, String>) -> Option<Reply> {
    if provider.down {
        return Some((DOWN, Json(json!({"error": "down"}))));
    }
    (form.get("client_secret").map(String::as_str) != Some(CLIENT_SECRET)).then(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "invalid_client"})),
        )
    })
}

async fn token(State(sso): State<Sso>, Form(form): Body) -> Reply {
    let mut sso = sso.lock().unwrap();
    if let Some(reply) = refused(&sso, &form) {
        return reply;
    }
    let valid = match form["grant_type"].as_str() {
        "authorization_code" => {
            let challenge = sso.codes.remove(&form["code"]);
            challenge == Some(code_challenge(&form["code_verifier"]))
        }
        "refresh_token" => form["refresh_token"] == sso.refresh_token,
        _ => false,
    };
    if !valid {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_grant"})),
        );
    }
    // Rotates refresh tokens, as Keycloak can.
    sso.issued += 1;
    sso.refresh_token = format!("{}-{}", random(), sso.issued);
    let reply = json!({
        "access_token": format!("good-{}", sso.issued), "token_type": "Bearer",
        "expires_in": 300, "refresh_token": sso.refresh_token,
    });
    (StatusCode::OK, Json(reply))
}

async fn introspect(State(sso): State<Sso>, Form(form): Body) -> Reply {
    let mut sso = sso.lock().unwrap();
    sso.introspections += 1;
    if let Some(reply) = refused(&sso, &form) {
        return reply;
    }
    let token = &form["token"];
    let active = token.starts_with("good") && !sso.revoked.contains(token);
    (
        StatusCode::OK,
        Json(json!({"active": active, "sub": "alice", "aud": "mcp"})),
    )
}

async fn revoke(State(sso): State<Sso>, Form(form): Body) -> StatusCode {
    sso.lock().unwrap().revoked.push(form["token"].clone());
    StatusCode::OK
}

pub fn random() -> String {
    template_mcp_server::oauth::service::random_token()
}

/// Settings use a public URL the test client never calls; redirects are inspected, not followed.
pub async fn start(extra: &[(&str, &str)], database: bool) -> (App, Sso, Option<StorageService>) {
    let sso = Sso::default();
    let router = Router::new()
        .route("/token", post(token))
        .route("/introspect", post(introspect))
        .route("/revoke", post(revoke))
        .with_state(sso.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let env = |key: &str, default: &str| std::env::var(key).unwrap_or_else(|_| default.into());
    let (host, port, db) = (
        env("TEST_POSTGRES_HOST", "127.0.0.1"),
        env("TEST_POSTGRES_PORT", "5432"),
        env("TEST_POSTGRES_DB", "postgres"),
    );
    let (user, password) = (
        env("TEST_POSTGRES_USER", "postgres"),
        env("TEST_POSTGRES_PASSWORD", "postgres"),
    );
    let endpoint = |path: &str| format!("{base}/{path}");
    let (auth, token, introspect, revoke) = (
        endpoint("auth"),
        endpoint("token"),
        endpoint("introspect"),
        endpoint("revoke"),
    );
    let vars = [
        &[
            ("ENABLE_AUTH", "true"),
            ("SSO_CLIENT_ID", "mcp"),
            ("SSO_CLIENT_SECRET", CLIENT_SECRET),
            (
                "SSO_CALLBACK_URL",
                "http://localhost:5001/auth/callback/oidc",
            ),
            ("SSO_AUTHORIZATION_URL", &auth),
            ("SSO_TOKEN_URL", &token),
            ("SSO_INTROSPECTION_URL", &introspect),
            ("SSO_REVOCATION_URL", &revoke),
            ("POSTGRES_HOST", &host),
            ("POSTGRES_PORT", &port),
            ("POSTGRES_DB", &db),
            ("POSTGRES_USER", &user),
            ("POSTGRES_PASSWORD", &password),
            ("POSTGRES_POOL_SIZE", "0"),
            ("POSTGRES_MAX_CONNECTIONS", "5"),
        ],
        extra,
    ]
    .concat();
    let settings = settings(&vars);
    let storage = if database {
        Some(
            StorageService::connect(&settings)
                .await
                .expect("PostgreSQL for tests"),
        )
    } else {
        None
    };
    (App::start(settings, storage.clone()).await, sso, storage)
}
