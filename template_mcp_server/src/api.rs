//! The HTTP application: health, discovery, access control, and the MCP transport.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    error_handling::HandleErrorLayer,
    extract::{DefaultBodyLimit, Query, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use axum_extra::extract::cookie::Key;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use secrecy::ExposeSecret;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tower::{
    BoxError, ServiceBuilder, limit::GlobalConcurrencyLimitLayer, load_shed::LoadShedLayer,
};
use tower_http::{
    catch_panic::CatchPanicLayer,
    cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer},
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    set_header::SetResponseHeaderLayer,
    timeout::TimeoutLayer,
    trace::TraceLayer,
};
use url::Url;

use crate::{
    mcp::TemplateMcpServer,
    oauth::{
        handler::{OAuth2Handler, SsoError},
        models::{CallbackQuery, OAuthError},
        routes::oauth_routes,
        service::{OAuthService, code_challenge, constant_time_eq, random_token},
    },
    settings::{Settings, Transport},
    sse,
    storage::storage_service::StorageService,
    utils::metrics::track_http,
};

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

pub struct AppState {
    pub settings: Arc<Settings>,
    pub sso: OAuth2Handler,
    /// Encrypts the login cookie.
    pub cookie_key: Key,
    local_login: Mutex<LocalLogin>,
}

/// Browser login state for `USE_EXTERNAL_BROWSER_AUTH`.
#[derive(Default)]
struct LocalLogin {
    token: Option<String>,
    pending: Option<PendingLocalLogin>,
}

struct PendingLocalLogin {
    state: String,
    verifier: String,
    url: String,
    started: Instant,
}

/// Build the application.
///
/// `storage` is needed for production auth only. Cancelling `shutdown` ends open streams.
pub fn build_app(
    settings: Settings,
    storage: Option<StorageService>,
    shutdown: CancellationToken,
) -> Result<Router, reqwest::Error> {
    let settings = Arc::new(settings);
    let service = storage.map(OAuthService::new);
    let state = Arc::new(AppState {
        sso: OAuth2Handler::new(settings.clone())?,
        cookie_key: cookie_key(&settings),
        settings: settings.clone(),
        local_login: Mutex::default(),
    });

    let server = TemplateMcpServer::new(settings.clone());
    let mut mcp = mcp_router(server, &settings, shutdown);
    if settings.enable_auth {
        mcp = mcp.layer(middleware::from_fn_with_state(state.clone(), require_token));
    }
    // Added last so it runs first: a forged Host or Origin is refused before anything else.
    mcp = mcp.layer(middleware::from_fn_with_state(
        state.clone(),
        check_host_and_origin,
    ));

    let mut app = Router::new()
        .merge(mcp)
        .route("/health", get(health))
        .with_state(state.clone())
        .route("/ready", get(ready).with_state(service.clone()));
    if settings.enable_auth {
        if settings.use_external_browser_auth {
            app = app.route(
                "/auth/callback/oidc",
                get(local_callback).with_state(state.clone()),
            );
        } else if let Some(service) = service {
            app = app
                .merge(oauth_routes(state.clone(), service))
                .merge(discovery_routes(state));
        }
    }
    Ok(with_middleware(app, &settings))
}

fn cookie_key(settings: &Settings) -> Key {
    let secret = settings.session_secret.expose_secret();
    if secret.is_empty() {
        if settings.enable_auth && !settings.use_external_browser_auth {
            tracing::warn!(
                "SESSION_SECRET is not set: logins in progress will fail after a restart"
            );
        }
        return Key::generate();
    }
    // Settings guarantee at least 32 characters, which derive_from requires.
    Key::derive_from(secret.as_bytes())
}

fn mcp_router(
    server: TemplateMcpServer,
    settings: &Settings,
    shutdown: CancellationToken,
) -> Router<Arc<AppState>> {
    if settings.mcp_transport_protocol == Transport::Sse {
        return sse::router(server, shutdown).with_state(());
    }
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(!settings.mcp_stateless)
        .with_json_response(settings.mcp_stateless)
        .with_max_request_body_bytes(settings.mcp_max_body_bytes)
        .with_cancellation_token(shutdown)
        // `check_host_and_origin` does this for both transports.
        .disable_allowed_hosts();
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    Router::new()
        .route_service("/mcp", service.clone())
        .route_service("/mcp/", service)
}

fn with_middleware(app: Router, settings: &Settings) -> Router {
    let set_header =
        |name, value| SetResponseHeaderLayer::if_not_present(name, HeaderValue::from_static(value));
    let trace = TraceLayer::new_for_http().make_span_with(|request: &Request| {
        let id = request
            .headers()
            .get(REQUEST_ID)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        // The path only: the query string can hold authorization codes.
        tracing::info_span!("request", id, method = %request.method(), path = request.uri().path())
    });
    // Layers run top to bottom. The timeout covers producing a response, not streaming it, so
    // long-lived SSE streams are unaffected.
    let layers = ServiceBuilder::new()
        .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
        .layer(trace)
        .layer(PropagateRequestIdLayer::new(REQUEST_ID))
        .layer(middleware::from_fn(track_http))
        .layer(set_header(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(set_header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'",
        ))
        .option_layer(
            (settings.mcp_host_endpoint.scheme() == "https")
                .then(|| set_header(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000")),
        )
        .option_layer(settings.cors_enabled.then(|| cors(settings)))
        .layer(CatchPanicLayer::new())
        .layer(TimeoutLayer::with_status_code(
            StatusCode::GATEWAY_TIMEOUT,
            Duration::from_secs(settings.mcp_request_timeout_seconds),
        ))
        .layer(HandleErrorLayer::new(|_: BoxError| async {
            StatusCode::SERVICE_UNAVAILABLE
        }))
        .layer(LoadShedLayer::new())
        .layer(GlobalConcurrencyLimitLayer::new(
            settings.mcp_max_concurrent_requests,
        ))
        .layer(DefaultBodyLimit::max(settings.mcp_max_body_bytes));
    app.layer(layers)
}

fn cors(settings: &Settings) -> CorsLayer {
    fn parse<T: std::str::FromStr>(values: &[String]) -> Option<Vec<T>> {
        // None stands for "*". Unparsable entries are dropped, which only narrows access.
        (!values.iter().any(|v| v == "*"))
            .then(|| values.iter().filter_map(|v| v.parse().ok()).collect())
    }
    CorsLayer::new()
        .allow_origin(
            parse::<HeaderValue>(&settings.cors_origins)
                .map_or_else(AllowOrigin::any, AllowOrigin::list),
        )
        .allow_methods(
            parse::<Method>(&settings.cors_methods)
                .map_or_else(AllowMethods::any, AllowMethods::list),
        )
        .allow_headers(
            parse::<HeaderName>(&settings.cors_headers)
                .map_or_else(AllowHeaders::any, AllowHeaders::list),
        )
        .allow_credentials(settings.cors_credentials)
        .expose_headers([
            HeaderName::from_static("mcp-session-id"),
            header::WWW_AUTHENTICATE,
        ])
}

/// Liveness: the process is serving requests.
async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "status": "healthy",
        "service": env!("CARGO_PKG_NAME"),
        "transport_protocol": state.settings.mcp_transport_protocol.as_str(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

/// Readiness: dependencies are reachable too.
async fn ready(State(service): State<Option<OAuthService>>) -> (StatusCode, Json<Value>) {
    let ok = match service {
        Some(service) => service.is_healthy().await,
        None => true,
    };
    if ok {
        (StatusCode::OK, Json(json!({"status": "ready"})))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status": "unavailable"})),
        )
    }
}

fn mcp_path(settings: &Settings) -> &'static str {
    match settings.mcp_transport_protocol {
        Transport::Sse => "/sse",
        Transport::Http | Transport::StreamableHttp => "/mcp",
    }
}

/// OAuth metadata (RFC 9728 and RFC 8414), so MCP clients can configure themselves.
fn discovery_routes(state: Arc<AppState>) -> Router {
    let settings = &state.settings;
    let host = settings.public_origin();
    let resource = json!({
        "resource": format!("{host}{}", mcp_path(settings)),
        "authorization_servers": [host],
        "scopes_supported": settings.sso_scopes,
        "bearer_methods_supported": ["header"],
    });
    let secret_methods = ["client_secret_basic", "client_secret_post"];
    let all_methods = ["client_secret_basic", "client_secret_post", "none"];
    let server = json!({
        "issuer": host,
        "authorization_endpoint": format!("{host}/auth/authorize"),
        "token_endpoint": format!("{host}/auth/token"),
        "registration_endpoint": format!("{host}/auth/register"),
        "revocation_endpoint": format!("{host}/auth/revoke"),
        "introspection_endpoint": format!("{host}/auth/introspect"),
        "scopes_supported": settings.sso_scopes,
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": all_methods,
        "revocation_endpoint_auth_methods_supported": all_methods,
        "introspection_endpoint_auth_methods_supported": secret_methods,
        "code_challenge_methods_supported": ["S256"],
    });
    let resource_path = format!(
        "/.well-known/oauth-protected-resource{}",
        mcp_path(settings)
    );
    let resource = get(move || async move { Json(resource) });
    Router::new()
        .route("/.well-known/oauth-protected-resource", resource.clone())
        .route(&resource_path, resource)
        .route(
            "/.well-known/oauth-authorization-server",
            get(move || async move { Json(server) }),
        )
}

/// Block DNS rebinding, which lets a web page reach an MCP server on the user's own machine.
/// The MCP specification requires the Origin check.
async fn check_host_and_origin(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let settings = &state.settings;
    let host = request.uri().authority().cloned().or_else(|| {
        request
            .headers()
            .get(header::HOST)?
            .to_str()
            .ok()?
            .parse()
            .ok()
    });
    if !host.as_ref().is_some_and(|h| host_is_allowed(settings, h)) {
        tracing::warn!(
            host = host.as_ref().map(Authority::as_str),
            "Host refused; if this is a real address of the server, add it to MCP_ALLOWED_HOSTS"
        );
        return (StatusCode::FORBIDDEN, "Host not allowed").into_response();
    }
    // Only browsers send Origin, and a browser client needs CORS to be enabled anyway.
    if let Some(origin) = request.headers().get(header::ORIGIN)
        && !(settings.cors_enabled
            && settings
                .cors_origins
                .iter()
                .any(|allowed| allowed == "*" || allowed.as_bytes() == origin.as_bytes()))
    {
        tracing::warn!(
            ?origin,
            "Origin refused; browser clients need CORS_ENABLED and CORS_ORIGINS"
        );
        return (StatusCode::FORBIDDEN, "Origin not allowed").into_response();
    }
    next.run(request).await
}

/// Compares host names without ports: rebinding changes the name, and a port differs whenever
/// the server is published on another one.
fn host_is_allowed(settings: &Settings, host: &Authority) -> bool {
    let host = host.host();
    ["localhost", "127.0.0.1", "[::1]"].contains(&host)
        || settings.mcp_host_endpoint.host_str() == Some(host)
        || settings
            .mcp_allowed_hosts
            .iter()
            .any(|allowed| allowed == "*" || allowed.eq_ignore_ascii_case(host))
}

/// Require a valid bearer token. Applied to the MCP routes, never by matching a path list.
async fn require_token(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let local = state.settings.use_external_browser_auth;
    let mut token = bearer_token(request.headers()).map(str::to_owned);
    if local && token.is_none() {
        let (rebuilt, is_open) = match read_method(request, &state.settings).await {
            Ok(parts) => parts,
            Err(response) => return response,
        };
        request = rebuilt;
        if is_open {
            return next.run(request).await;
        }
        token = local_login(&state).token.clone();
    }
    let Some(token) = token else {
        return if local {
            start_local_login(&state)
        } else {
            unauthorized(&state.settings, None)
        };
    };
    match state.sso.verify_access_token(&token).await {
        Ok(Some(claims)) => {
            // Tools can read the caller's claims from the request parts in their context.
            request.extensions_mut().insert(claims);
            next.run(request).await
        }
        Ok(None) if local => {
            local_login(&state).token = None;
            start_local_login(&state)
        }
        Ok(None) => unauthorized(&state.settings, Some("invalid_token")),
        // Not a 401: the token may be fine, and clients answer a 401 by logging in again.
        Err(SsoError::Unavailable | SsoError::InvalidGrant) => {
            OAuthError::sso_unavailable().into_response()
        }
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let (scheme, token) = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// 401 pointing at the resource metadata, which is how MCP clients discover the login flow.
fn unauthorized(settings: &Settings, error: Option<&str>) -> Response {
    let mut challenge = format!(
        "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource{}\"",
        settings.public_origin(),
        mcp_path(settings)
    );
    if let Some(error) = error {
        challenge.push_str(&format!(", error=\"{error}\""));
    }
    let mut response = (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    if let Ok(value) = HeaderValue::from_str(&challenge) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

fn local_login(state: &AppState) -> std::sync::MutexGuard<'_, LocalLogin> {
    state
        .local_login
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Whether a request may run before login in local mode: connecting and listing tools may, so
/// agents can discover them. Anything unrecognized may not.
async fn read_method(request: Request, settings: &Settings) -> Result<(Request, bool), Response> {
    if request.method() != Method::POST {
        return Ok((request, true));
    }
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, settings.mcp_max_body_bytes)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE.into_response())?;
    let message: Option<Value> = serde_json::from_slice(&bytes).ok();
    let is_open = message
        .as_ref()
        .and_then(|m| m.get("method")?.as_str())
        .is_some_and(|m| {
            matches!(m, "initialize" | "ping" | "tools/list" | "server/discover")
                || m.starts_with("notifications/")
        });
    Ok((Request::from_parts(parts, Body::from(bytes)), is_open))
}

/// Open the SSO login in the developer's browser and ask the client to retry.
fn start_local_login(state: &AppState) -> Response {
    const REUSE_FOR: Duration = Duration::from_secs(120);
    let mut login = local_login(state);
    // Agents retry quickly; reuse the open login instead of opening a tab per attempt.
    let url = match &login.pending {
        Some(pending) if pending.started.elapsed() < REUSE_FOR => pending.url.clone(),
        _ => {
            let (sso_state, verifier) = (random_token(), random_token());
            let Ok(url) = state
                .sso
                .authorization_url(&sso_state, &code_challenge(&verifier))
            else {
                return OAuthError::sso_unavailable().into_response();
            };
            let url = Url::to_string(&url);
            tracing::info!("opening the browser for SSO login");
            if let Err(error) = open::that_detached(&url) {
                tracing::warn!(%error, "could not open a browser; use the authorization_url");
            }
            login.pending = Some(PendingLocalLogin {
                state: sso_state,
                verifier,
                url: url.clone(),
                started: Instant::now(),
            });
            url
        }
    };
    let body = json!({
        "message": "Authorization required for local development",
        "action": "Browser opened for OAuth authorization",
        "authorization_url": url,
        "instructions": "Please complete the authorization in your browser, then retry this request",
    });
    (StatusCode::UNAUTHORIZED, Json(body)).into_response()
}

async fn local_callback(
    State(state): State<Arc<AppState>>,
    Query(query): Query<CallbackQuery>,
) -> Result<Json<Value>, OAuthError> {
    let returned = query.state.unwrap_or_default();
    let verifier = {
        let mut login = local_login(&state);
        let matches = login
            .pending
            .as_ref()
            .is_some_and(|p| constant_time_eq(p.state.as_bytes(), returned.as_bytes()));
        if !matches {
            return Err(OAuthError::bad_request("invalid_request", "State mismatch"));
        }
        login.pending.take().map(|p| p.verifier).unwrap_or_default()
    };
    let code = query
        .code
        .ok_or_else(|| OAuthError::bad_request("access_denied", "SSO login failed"))?;
    let tokens = state
        .sso
        .exchange_code(&code, &verifier)
        .await
        .map_err(|e| match e {
            SsoError::InvalidGrant => OAuthError::bad_request("access_denied", "SSO login failed"),
            SsoError::Unavailable => OAuthError::sso_unavailable(),
        })?;
    local_login(&state).token = Some(tokens.access_token);
    Ok(Json(json!({
        "message": "Authorization successful!",
        "status": "Token stored for local development",
        "instructions": "You can now close this browser tab and retry your API request",
    })))
}
