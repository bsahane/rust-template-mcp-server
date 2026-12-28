//! Route table for the OAuth endpoints.

use std::sync::Arc;

use axum::{
    Router,
    http::{HeaderValue, header},
    routing::{get, post},
};
use tower_http::set_header::SetResponseHeaderLayer;

use super::{controller, service::OAuthService};
use crate::api::AppState;

pub fn oauth_routes(state: Arc<AppState>, service: OAuthService) -> Router {
    Router::new()
        .route(
            "/auth/authorize",
            get(controller::authorize).post(controller::consent),
        )
        .route("/auth/callback/oidc", get(controller::callback))
        .route("/auth/token", post(controller::token))
        .route("/auth/register", post(controller::register))
        .route("/auth/introspect", post(controller::introspect))
        .route("/auth/revoke", post(controller::revoke))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .with_state((state, service))
}
