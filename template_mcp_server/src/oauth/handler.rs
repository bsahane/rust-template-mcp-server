//! Calls to the SSO provider: login URL, token exchange, refresh, revocation, verification.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use reqwest::{Client, redirect};
use secrecy::ExposeSecret;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use super::{
    introspection::{self, Claims, expiry, rejection},
    models::SsoTokens,
    service::unix_now,
};
use crate::settings::Settings;

/// Claims by the token's SHA-256, each with the time to check it again.
type VerifiedTokens = HashMap<[u8; 32], (Instant, Arc<Claims>)>;

const MAX_CACHED_TOKENS: usize = 10_000;

#[derive(Debug, PartialEq, Eq)]
pub enum SsoError {
    /// The provider refused the code or refresh token; the user has to log in again.
    InvalidGrant,
    /// The provider is down, or refuses our own credentials. Already logged.
    Unavailable,
}

pub struct OAuth2Handler {
    http: Client,
    settings: Arc<Settings>,
    /// Saves a round trip to the provider on every request.
    verified: Mutex<VerifiedTokens>,
}

impl OAuth2Handler {
    pub fn new(settings: Arc<Settings>) -> Result<Self, reqwest::Error> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            // These requests carry credentials; never forward them to another URL.
            .redirect(redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            settings,
            verified: Mutex::default(),
        })
    }

    pub fn authorization_url(&self, state: &str, code_challenge: &str) -> Result<Url, SsoError> {
        let mut url =
            Url::parse(&self.settings.sso_authorization_url).map_err(|_| SsoError::Unavailable)?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.settings.sso_client_id)
            .append_pair("redirect_uri", &self.settings.sso_callback_url)
            .append_pair("scope", &self.settings.sso_scopes.join(" "))
            .append_pair("state", state)
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256");
        Ok(url)
    }

    pub async fn exchange_code(&self, code: &str, verifier: &str) -> Result<SsoTokens, SsoError> {
        self.token_request(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", &self.settings.sso_callback_url),
        ])
        .await
    }

    pub async fn refresh(&self, refresh_token: &str) -> Result<SsoTokens, SsoError> {
        self.token_request(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ])
        .await
    }

    async fn token_request(&self, params: &[(&str, &str)]) -> Result<SsoTokens, SsoError> {
        #[derive(Deserialize)]
        struct ErrorBody {
            error: String,
        }
        let mut form = params.to_vec();
        form.push(("client_id", &self.settings.sso_client_id));
        form.push((
            "client_secret",
            self.settings.sso_client_secret.expose_secret(),
        ));
        let response = self
            .http
            .post(&self.settings.sso_token_url)
            .form(&form)
            .send()
            .await
            .map_err(|e| unavailable("token", e))?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|e| unavailable("token", e));
        }
        let error = response
            .json::<ErrorBody>()
            .await
            .map_or_else(|_| "unreadable".to_owned(), |body| body.error);
        if error == "invalid_grant" {
            return Err(SsoError::InvalidGrant);
        }
        tracing::error!(%status, error, "SSO token endpoint refused the request");
        Err(SsoError::Unavailable)
    }

    /// Revoke a token at the provider. Does nothing without `SSO_REVOCATION_URL`.
    pub async fn revoke(&self, token: &str) -> Result<(), SsoError> {
        self.lock().remove(&digest(token));
        let Some(url) = &self.settings.sso_revocation_url else {
            return Ok(());
        };
        let response = self
            .http
            .post(url)
            .form(&[
                ("token", token),
                ("client_id", &self.settings.sso_client_id),
                (
                    "client_secret",
                    self.settings.sso_client_secret.expose_secret(),
                ),
            ])
            .send()
            .await
            .and_then(reqwest::Response::error_for_status);
        response.map(drop).map_err(|e| unavailable("revocation", e))
    }

    pub async fn introspect(&self, token: &str) -> Result<Claims, SsoError> {
        introspection::introspect(&self.http, &self.settings, token)
            .await
            .map_err(|e| unavailable("introspection", e))
    }

    /// The token's claims if it is valid for this server, `None` if it must be refused.
    pub async fn verify_access_token(&self, token: &str) -> Result<Option<Arc<Claims>>, SsoError> {
        let key = digest(token);
        let cached = self.lock().get(&key).cloned();
        if let Some((until, claims)) = cached
            && until > Instant::now()
        {
            return Ok(Some(claims));
        }

        let claims = self.introspect(token).await?;
        let now = unix_now();
        let audience = self.settings.sso_expected_audience.as_deref();
        if let Some(reason) = rejection(&claims, audience, now) {
            tracing::warn!(reason, "access token refused");
            return Ok(None);
        }

        let claims = Arc::new(claims);
        let mut ttl = self.settings.sso_introspection_cache_seconds;
        if let Some(exp) = claims.get("exp").and_then(expiry) {
            ttl = ttl.min(exp.saturating_sub(now));
        }
        if ttl > 0 {
            let mut verified = self.lock();
            if verified.len() >= MAX_CACHED_TOKENS {
                let now = Instant::now();
                verified.retain(|_, (until, _)| *until > now);
            }
            // Still full of live tokens: skip caching rather than grow without limit.
            if verified.len() < MAX_CACHED_TOKENS {
                let until = Instant::now() + Duration::from_secs(ttl);
                verified.insert(key, (until, claims.clone()));
            }
        }
        Ok(Some(claims))
    }

    fn lock(&self) -> MutexGuard<'_, VerifiedTokens> {
        self.verified.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn unavailable(endpoint: &str, error: reqwest::Error) -> SsoError {
    // The URL can carry a token (tokeninfo), so it is stripped before logging.
    let status = error.status().map(|s| s.as_u16());
    let error = error.without_url();
    tracing::error!(endpoint, status, %error, "SSO request failed");
    SsoError::Unavailable
}
