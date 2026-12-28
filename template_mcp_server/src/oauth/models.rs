//! Request and response bodies for the OAuth endpoints.
//!
//! Types holding credentials do not implement `Debug`, so they cannot be logged by accident.

use axum::{
    Json,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Tokens returned by the SSO provider; also the shape of our own token response.
#[derive(Clone, Serialize, Deserialize)]
pub struct SsoTokens {
    pub access_token: String,
    #[serde(default = "bearer")]
    pub token_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

fn bearer() -> String {
    "Bearer".to_owned()
}

#[derive(Deserialize)]
pub struct AuthorizeQuery {
    pub response_type: Option<String>,
    pub client_id: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub state: Option<String>,
}

/// The consent form posted by the page `/auth/authorize` renders.
#[derive(Deserialize)]
pub struct ConsentForm {
    pub csrf: String,
    pub decision: String,
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// Client credentials sent in the body (`client_secret_post`).
#[derive(Default, Deserialize)]
pub struct ClientCredentials {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

#[derive(Deserialize)]
pub struct TokenRequest {
    pub grant_type: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<String>,
    pub refresh_token: Option<String>,
    #[serde(flatten)]
    pub client: ClientCredentials,
}

/// Body of `/auth/introspect` and `/auth/revoke`.
#[derive(Deserialize)]
pub struct TokenParam {
    pub token: Option<String>,
    pub token_type_hint: Option<String>,
    #[serde(flatten)]
    pub client: ClientCredentials,
}

#[derive(Deserialize)]
pub struct ClientRegistrationRequest {
    #[serde(default = "unnamed_client")]
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    /// `none` registers a public client that relies on PKCE alone.
    pub token_endpoint_auth_method: Option<String>,
}

fn unnamed_client() -> String {
    "Unnamed MCP client".to_owned()
}

#[derive(Serialize)]
pub struct ClientRegistrationResponse {
    pub client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// Always 0 (never expires); RFC 7591 requires it next to a secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret_expires_at: Option<u64>,
    pub client_id_issued_at: u64,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub grant_types: [&'static str; 2],
    pub response_types: [&'static str; 1],
    pub token_endpoint_auth_method: &'static str,
}

/// An RFC 6749 error response: `{"error": ..., "error_description": ...}`.
#[derive(Debug, PartialEq, Eq)]
pub struct OAuthError {
    pub status: StatusCode,
    pub error: &'static str,
    pub description: String,
}

impl OAuthError {
    pub fn bad_request(error: &'static str, description: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            error,
            description: description.into(),
        }
    }

    pub fn invalid_client() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            error: "invalid_client",
            description: "Invalid client credentials".into(),
        }
    }

    pub fn sso_unavailable() -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            error: "temporarily_unavailable",
            description: "The SSO provider could not be reached".into(),
        }
    }
}

impl From<sqlx::Error> for OAuthError {
    fn from(error: sqlx::Error) -> Self {
        // Details go to the log; the caller only learns that something failed.
        tracing::error!(%error, "OAuth storage error");
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            error: "server_error",
            description: "Internal server error".into(),
        }
    }
}

impl IntoResponse for OAuthError {
    fn into_response(self) -> Response {
        let body = Json(json!({"error": self.error, "error_description": self.description}));
        let mut response = (self.status, body).into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Basic realm=\"mcp\""),
            );
        }
        response
    }
}
