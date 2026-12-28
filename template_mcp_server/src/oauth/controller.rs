//! HTTP handlers for the OAuth endpoints.
//!
//! Login flow: the client sends the browser to `/auth/authorize`, the user approves the client,
//! logs in at the SSO provider, and comes back to `/auth/callback/oidc`. The client then trades
//! a one-time code for the SSO tokens at `/auth/token`.

use std::sync::Arc;

use axum::{
    Form, Json,
    extract::{FromRequest, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use axum_extra::extract::{
    PrivateCookieJar,
    cookie::{Cookie, SameSite},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use url::Url;

use super::{
    handler::SsoError,
    models::{
        AuthorizeQuery, CallbackQuery, ClientCredentials, ClientRegistrationRequest,
        ClientRegistrationResponse, ConsentForm, OAuthError, SsoTokens, TokenParam, TokenRequest,
    },
    service::{OAuthService, code_challenge, constant_time_eq, random_token, unix_now},
};
use crate::{
    api::AppState,
    storage::storage_service::{AuthorizationCode, Client},
};

const SESSION_COOKIE: &str = "mcp_session";
const LOGIN_TTL_SECONDS: u64 = 10 * 60;
const MAX_STATE_LEN: usize = 1024;

pub type SharedState = State<(Arc<AppState>, OAuthService)>;

/// A login in progress. Lives in an encrypted cookie, so any replica can continue it and
/// nothing is stored until the user has actually logged in.
#[derive(Serialize, Deserialize)]
struct PendingLogin {
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    /// The client's own `state`, returned to it unchanged.
    client_state: Option<String>,
    csrf: String,
    /// Our `state` and PKCE verifier for the SSO leg. They tie the callback to this browser.
    sso_state: String,
    sso_verifier: String,
    /// Checked here rather than trusting the browser to expire the cookie.
    expires_at: u64,
}

impl PendingLogin {
    /// The client's redirect URI with the given parameters added.
    fn redirect(&self, params: &[(&str, &str)]) -> Result<Redirect, OAuthError> {
        let mut url = Url::parse(&self.redirect_uri)
            .map_err(|_| OAuthError::bad_request("invalid_request", "Invalid redirect_uri"))?;
        url.query_pairs_mut().extend_pairs(params);
        if let Some(state) = &self.client_state {
            url.query_pairs_mut().append_pair("state", state);
        }
        Ok(Redirect::to(url.as_str()))
    }
}

fn cookies(state: &AppState, headers: &HeaderMap) -> PrivateCookieJar {
    PrivateCookieJar::from_headers(headers, state.cookie_key.clone())
}

fn session_cookie(state: &AppState, value: String) -> Cookie<'static> {
    Cookie::build((SESSION_COOKIE, value))
        .path("/auth")
        .http_only(true)
        // Lax, not Strict: the browser returns from the SSO provider by a cross-site redirect.
        .same_site(SameSite::Lax)
        .secure(state.settings.mcp_host_endpoint.scheme() == "https")
        .build()
}

/// Matches the session cookie's path, which a browser needs to delete it.
fn expired_cookie() -> Cookie<'static> {
    Cookie::build(SESSION_COOKIE).path("/auth").build()
}

fn pending_login(jar: &PrivateCookieJar) -> Result<PendingLogin, OAuthError> {
    jar.get(SESSION_COOKIE)
        .and_then(|cookie| serde_json::from_str(cookie.value()).ok())
        .filter(|login: &PendingLogin| login.expires_at > unix_now())
        .ok_or_else(|| {
            OAuthError::bad_request("invalid_request", "Login session missing or expired")
        })
}

/// `GET /auth/authorize`: validate the request and ask the user to approve the client.
///
/// Clients register themselves, and an SSO session can make the login invisible. Without this
/// page a malicious client could obtain a user's tokens from a single link click.
pub async fn authorize(
    State((state, service)): SharedState,
    headers: HeaderMap,
    Query(query): Query<AuthorizeQuery>,
) -> Result<Response, OAuthError> {
    let invalid = |why| Err(OAuthError::bad_request("invalid_request", why));
    let (Some(client_id), Some(redirect_uri)) = (query.client_id, query.redirect_uri) else {
        return invalid("client_id and redirect_uri are required");
    };
    if query.response_type.as_deref() != Some("code") {
        return Err(OAuthError::bad_request(
            "unsupported_response_type",
            "Only the authorization code flow is supported",
        ));
    }
    let Some(code_challenge_s256) = query.code_challenge.filter(|c| {
        // base64url of a SHA-256 digest is always 43 characters.
        c.len() == 43 && query.code_challenge_method.as_deref() == Some("S256")
    }) else {
        return invalid("PKCE is required with the S256 method");
    };
    if query
        .state
        .as_ref()
        .is_some_and(|s| s.len() > MAX_STATE_LEN)
    {
        return invalid("state is too long");
    }
    let Some(client) = service.get_client(&client_id).await? else {
        return Err(OAuthError::bad_request(
            "invalid_client",
            "Invalid client_id",
        ));
    };
    if !client.redirect_uris.contains(&redirect_uri) {
        return invalid("redirect_uri is not registered for this client");
    }

    let login = PendingLogin {
        client_id,
        redirect_uri,
        code_challenge: code_challenge_s256,
        client_state: query.state,
        csrf: random_token(),
        sso_state: random_token(),
        sso_verifier: random_token(),
        expires_at: unix_now() + LOGIN_TTL_SECONDS,
    };
    let page = consent_page(&client, &login);
    let value = serde_json::to_string(&login)
        .map_err(|_| OAuthError::bad_request("invalid_request", "Invalid request"))?;
    let jar = cookies(&state, &headers).add(session_cookie(&state, value));
    // No form-action here: browsers apply it to the redirects that follow the form too, which
    // would block the trip to the SSO provider and back to the client.
    let csp =
        "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";
    Ok((jar, [(header::CONTENT_SECURITY_POLICY, csp)], Html(page)).into_response())
}

/// `POST /auth/authorize`: the user's answer. On approval, continue to the SSO provider.
pub async fn consent(
    State((state, _)): SharedState,
    headers: HeaderMap,
    Form(form): Form<ConsentForm>,
) -> Result<Response, OAuthError> {
    let jar = cookies(&state, &headers);
    let login = pending_login(&jar)?;
    if !constant_time_eq(form.csrf.as_bytes(), login.csrf.as_bytes()) {
        return Err(OAuthError::bad_request(
            "invalid_request",
            "Invalid form token",
        ));
    }
    if form.decision != "allow" {
        let redirect = login.redirect(&[("error", "access_denied")])?;
        return Ok((jar.remove(expired_cookie()), redirect).into_response());
    }
    let url = state
        .sso
        .authorization_url(&login.sso_state, &code_challenge(&login.sso_verifier))
        .map_err(|_| OAuthError::sso_unavailable())?;
    Ok(Redirect::to(url.as_str()).into_response())
}

/// `GET /auth/callback/oidc`: the browser returns from the SSO provider.
pub async fn callback(
    State((state, service)): SharedState,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Result<Response, OAuthError> {
    let jar = cookies(&state, &headers);
    let login = pending_login(&jar)?;
    let returned = query.state.as_deref().unwrap_or_default();
    // sso_state only leaves the cookie after consent, so this also proves the user approved.
    if !constant_time_eq(returned.as_bytes(), login.sso_state.as_bytes()) {
        return Err(OAuthError::bad_request("invalid_request", "State mismatch"));
    }
    let jar = jar.remove(expired_cookie());
    let Some(sso_code) = query.code else {
        tracing::warn!(error = query.error.as_deref(), "SSO login failed");
        return Ok((jar, login.redirect(&[("error", "access_denied")])?).into_response());
    };
    let tokens = match state
        .sso
        .exchange_code(&sso_code, &login.sso_verifier)
        .await
    {
        Ok(tokens) => tokens,
        Err(SsoError::InvalidGrant) => {
            return Ok((jar, login.redirect(&[("error", "access_denied")])?).into_response());
        }
        Err(SsoError::Unavailable) => {
            let redirect = login.redirect(&[("error", "temporarily_unavailable")])?;
            return Ok((jar, redirect).into_response());
        }
    };
    let code = service
        .create_authorization_code(&AuthorizationCode {
            client_id: login.client_id.clone(),
            redirect_uri: login.redirect_uri.clone(),
            code_challenge: login.code_challenge.clone(),
            tokens,
        })
        .await?;
    Ok((jar, login.redirect(&[("code", &code)])?).into_response())
}

/// `POST /auth/token`: the authorization_code and refresh_token grants.
pub async fn token(
    State((state, service)): SharedState,
    headers: HeaderMap,
    FormOrJson(request): FormOrJson<TokenRequest>,
) -> Result<Json<SsoTokens>, OAuthError> {
    let missing =
        |what: &str| OAuthError::bad_request("invalid_request", format!("Missing {what}"));
    let credentials = client_credentials(&headers, request.client)?;
    let client_id = match credentials.client_id {
        Some(id) => {
            let secret = credentials.client_secret.as_deref();
            Some(service.authenticate_client(&id, secret).await?.client_id)
        }
        // Older Cursor versions omit client_id. The code or refresh token still identifies the
        // client, and PKCE is still enforced.
        None if state.settings.compatible_with_cursor => None,
        None => return Err(missing("client_id")),
    };
    match request.grant_type.as_deref() {
        Some("authorization_code") => {
            let tokens = service
                .redeem_authorization_code(
                    &request.code.ok_or_else(|| missing("code"))?,
                    client_id.as_deref(),
                    &request
                        .redirect_uri
                        .ok_or_else(|| missing("redirect_uri"))?,
                    &request
                        .code_verifier
                        .ok_or_else(|| missing("code_verifier"))?,
                )
                .await?;
            Ok(Json(tokens))
        }
        Some("refresh_token") => {
            let old = request
                .refresh_token
                .ok_or_else(|| missing("refresh_token"))?;
            let owner = service
                .refresh_token_client(&old, client_id.as_deref())
                .await?;
            let tokens = match state.sso.refresh(&old).await {
                Ok(tokens) => tokens,
                Err(SsoError::InvalidGrant) => {
                    service.forget_refresh_token(&old).await?;
                    return Err(OAuthError::bad_request(
                        "invalid_grant",
                        "Invalid or expired refresh token",
                    ));
                }
                Err(SsoError::Unavailable) => return Err(OAuthError::sso_unavailable()),
            };
            service.remember_tokens(&owner, &tokens).await?;
            if tokens.refresh_token.as_ref().is_some_and(|new| *new != old) {
                service.forget_refresh_token(&old).await?;
            }
            Ok(Json(tokens))
        }
        Some(_) => Err(OAuthError::bad_request(
            "unsupported_grant_type",
            "Supported grant types: authorization_code, refresh_token",
        )),
        None => Err(missing("grant_type")),
    }
}

/// `POST /auth/register`: dynamic client registration (RFC 7591).
pub async fn register(
    State((_, service)): SharedState,
    Json(request): Json<ClientRegistrationRequest>,
) -> Result<(StatusCode, Json<ClientRegistrationResponse>), OAuthError> {
    let method = match request.token_endpoint_auth_method.as_deref() {
        Some("none") => "none",
        Some("client_secret_post") => "client_secret_post",
        _ => "client_secret_basic",
    };
    let registered = service.register_client(request).await?;
    Ok((
        StatusCode::CREATED,
        Json(ClientRegistrationResponse {
            client_id: registered.client.client_id,
            client_secret_expires_at: registered.client_secret.is_some().then_some(0),
            client_secret: registered.client_secret,
            client_id_issued_at: unix_now(),
            client_name: registered.client.client_name,
            redirect_uris: registered.client.redirect_uris,
            grant_types: ["authorization_code", "refresh_token"],
            response_types: ["code"],
            token_endpoint_auth_method: method,
        }),
    ))
}

/// `POST /auth/introspect` (RFC 7662), for clients that hold a secret.
pub async fn introspect(
    State((state, service)): SharedState,
    headers: HeaderMap,
    FormOrJson(request): FormOrJson<TokenParam>,
) -> Result<Response, OAuthError> {
    let client = require_client(&service, &headers, request.client).await?;
    if client.client_secret_hash.is_none() {
        return Err(OAuthError::invalid_client());
    }
    let token = request
        .token
        .ok_or_else(|| OAuthError::bad_request("invalid_request", "Missing token"))?;
    let claims = state
        .sso
        .introspect(&token)
        .await
        .map_err(|_| OAuthError::sso_unavailable())?;
    Ok(Json(claims).into_response())
}

/// `POST /auth/revoke` (RFC 7009).
pub async fn revoke(
    State((state, service)): SharedState,
    headers: HeaderMap,
    FormOrJson(request): FormOrJson<TokenParam>,
) -> Result<StatusCode, OAuthError> {
    let client = require_client(&service, &headers, request.client).await?;
    let token = request
        .token
        .ok_or_else(|| OAuthError::bad_request("invalid_request", "Missing token"))?;
    let known = match service
        .refresh_token_client(&token, Some(&client.client_id))
        .await
    {
        Ok(_) => {
            service.forget_refresh_token(&token).await?;
            true
        }
        Err(e) if e.error == "invalid_grant" => false,
        Err(e) => return Err(e),
    };
    // Access tokens live at the SSO provider. Without its revocation URL we cannot revoke one,
    // and must not claim that we did.
    if !known
        && state.settings.sso_revocation_url.is_none()
        && request.token_type_hint.as_deref() != Some("refresh_token")
    {
        return Err(OAuthError::bad_request(
            "unsupported_token_type",
            "Only refresh tokens can be revoked here",
        ));
    }
    state
        .sso
        .revoke(&token)
        .await
        .map_err(|_| OAuthError::sso_unavailable())?;
    Ok(StatusCode::OK)
}

async fn require_client(
    service: &OAuthService,
    headers: &HeaderMap,
    body: ClientCredentials,
) -> Result<Client, OAuthError> {
    let credentials = client_credentials(headers, body)?;
    let id = credentials
        .client_id
        .ok_or_else(OAuthError::invalid_client)?;
    service
        .authenticate_client(&id, credentials.client_secret.as_deref())
        .await
}

/// Credentials from HTTP Basic (`client_secret_basic`) if present, else from the body.
fn client_credentials(
    headers: &HeaderMap,
    body: ClientCredentials,
) -> Result<ClientCredentials, OAuthError> {
    let Some(encoded) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
    else {
        return Ok(body);
    };
    // Our client IDs and secrets are base64url, so there is nothing to percent-decode.
    STANDARD
        .decode(encoded)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|pair| {
            let (id, secret) = pair.split_once(':')?;
            Some(ClientCredentials {
                client_id: Some(id.to_owned()),
                client_secret: Some(secret.to_owned()).filter(|s| !s.is_empty()),
            })
        })
        .ok_or_else(OAuthError::invalid_client)
}

/// OAuth bodies are form-encoded; JSON is accepted too, as in the Python template.
pub struct FormOrJson<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for FormOrJson<T> {
    type Rejection = OAuthError;

    async fn from_request(request: Request, state: &S) -> Result<Self, OAuthError> {
        let is_json = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"));
        let parsed = if is_json {
            Json::from_request(request, state)
                .await
                .ok()
                .map(|Json(v)| v)
        } else {
            Form::from_request(request, state)
                .await
                .ok()
                .map(|Form(v)| v)
        };
        parsed
            .map(Self)
            .ok_or_else(|| OAuthError::bad_request("invalid_request", "Invalid request format"))
    }
}

/// Client names come from whoever registered the client, so they are untrusted HTML.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn consent_page(client: &Client, login: &PendingLogin) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Authorize access</title>
<style>
:root {{ color-scheme: light dark; }}
body {{ font: 1rem/1.5 system-ui, sans-serif; max-width: 32rem; margin: 10vh auto; padding: 0 1rem; }}
code {{ overflow-wrap: anywhere; }}
button {{ font: inherit; padding: .5rem 1.25rem; margin-right: .5rem; }}
</style>
</head>
<body>
<main>
<h1>Allow access?</h1>
<p><strong>{name}</strong> wants to use this MCP server as you.</p>
<p>After you sign in, access is sent to:<br><code>{uri}</code></p>
<p>The app chose its own name. Continue only if you started this and recognize the address.</p>
<form method="post" action="/auth/authorize">
<input type="hidden" name="csrf" value="{csrf}">
<button name="decision" value="allow">Allow</button>
<button name="decision" value="deny">Deny</button>
</form>
</main>
</body>
</html>
"#,
        name = escape_html(&client.client_name),
        uri = escape_html(&login.redirect_uri),
        csrf = login.csrf,
    )
}
