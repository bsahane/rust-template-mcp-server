//! OAuth rules that do not depend on HTTP: clients, one-time codes, PKCE, redirect URIs.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;

use super::models::{ClientRegistrationRequest, OAuthError, SsoTokens};
use crate::{
    settings::is_loopback,
    storage::storage_service::{AuthorizationCode, Client, StorageService, hash},
};

/// Codes are redeemed right after the redirect. Until then the row holds live SSO tokens, so
/// this is kept far below the 10 minutes OAuth allows.
const CODE_TTL: Duration = Duration::from_secs(60);
const REFRESH_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MAX_REDIRECT_URIS: usize = 10;
/// Keeps the login cookie, which holds one redirect URI, under the 4 KB browser limit.
const MAX_REDIRECT_URI_LEN: usize = 1024;
const MAX_CLIENT_NAME_LEN: usize = 200;
/// Desktop MCP clients that receive the callback through their own URL scheme.
const APP_SCHEMES: [&str; 3] = ["cursor", "vscode", "vscode-insiders"];

/// 256 bits from the thread-local CSPRNG, base64url encoded.
pub fn random_token() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The S256 PKCE challenge for a verifier.
pub fn code_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub fn verify_code_challenge(verifier: &str, challenge: &str) -> bool {
    constant_time_eq(code_challenge(verifier).as_bytes(), challenge.as_bytes())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}

/// Codes are sent to these URIs, so only HTTPS, this machine, and known apps are allowed.
fn redirect_uri_is_allowed(uri: &str) -> bool {
    if uri.len() > MAX_REDIRECT_URI_LEN {
        return false;
    }
    let Ok(url) = Url::parse(uri) else {
        return false;
    };
    if url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.scheme() {
        "https" => true,
        "http" => is_loopback(&url),
        scheme => APP_SCHEMES.contains(&scheme),
    }
}

pub struct RegisteredClient {
    pub client: Client,
    /// Returned once and never stored. `None` for public clients.
    pub client_secret: Option<String>,
}

#[derive(Clone)]
pub struct OAuthService {
    storage: StorageService,
}

impl OAuthService {
    pub fn new(storage: StorageService) -> Self {
        Self { storage }
    }

    pub async fn is_healthy(&self) -> bool {
        self.storage.is_healthy().await
    }

    /// Always creates a new client. Handing back an existing one for the same name would give
    /// its credentials to anyone who can guess that name.
    pub async fn register_client(
        &self,
        request: ClientRegistrationRequest,
    ) -> Result<RegisteredClient, OAuthError> {
        let name = request.client_name.trim();
        if name.is_empty() || name.chars().count() > MAX_CLIENT_NAME_LEN {
            return Err(OAuthError::bad_request(
                "invalid_client_metadata",
                format!("client_name must be 1-{MAX_CLIENT_NAME_LEN} characters"),
            ));
        }
        let uris = &request.redirect_uris;
        if uris.is_empty()
            || uris.len() > MAX_REDIRECT_URIS
            || !uris.iter().all(|uri| redirect_uri_is_allowed(uri))
        {
            return Err(OAuthError::bad_request(
                "invalid_redirect_uri",
                format!(
                    "Give 1-{MAX_REDIRECT_URIS} redirect_uris using https, http on localhost, or a known app scheme"
                ),
            ));
        }
        let client_secret = match request.token_endpoint_auth_method.as_deref() {
            Some("none") => None,
            None | Some("client_secret_basic" | "client_secret_post") => Some(random_token()),
            Some(_) => {
                return Err(OAuthError::bad_request(
                    "invalid_client_metadata",
                    "Unsupported token_endpoint_auth_method",
                ));
            }
        };
        let client = Client {
            client_id: random_token(),
            client_secret_hash: client_secret.as_deref().map(hash),
            client_name: name.to_owned(),
            redirect_uris: request.redirect_uris,
        };
        self.storage.store_client(&client).await?;
        tracing::info!(client_id = %client.client_id, "OAuth client registered");
        Ok(RegisteredClient {
            client,
            client_secret,
        })
    }

    pub async fn get_client(&self, client_id: &str) -> Result<Option<Client>, OAuthError> {
        Ok(self.storage.get_client(client_id).await?)
    }

    /// Check a client's credentials. A client registered with a secret must present it.
    pub async fn authenticate_client(
        &self,
        client_id: &str,
        client_secret: Option<&str>,
    ) -> Result<Client, OAuthError> {
        let client = self
            .get_client(client_id)
            .await?
            .ok_or_else(OAuthError::invalid_client)?;
        let ok = match (&client.client_secret_hash, client_secret) {
            (None, _) => true,
            (Some(expected), Some(secret)) => constant_time_eq(expected, &hash(secret)),
            (Some(_), None) => false,
        };
        if ok {
            Ok(client)
        } else {
            Err(OAuthError::invalid_client())
        }
    }

    pub async fn create_authorization_code(
        &self,
        data: &AuthorizationCode,
    ) -> Result<String, OAuthError> {
        let code = random_token();
        self.storage.store_code(&code, data, CODE_TTL).await?;
        Ok(code)
    }

    /// Trade a code for the tokens behind it. The code is consumed even if a check fails, so
    /// it cannot be used to guess the verifier.
    pub async fn redeem_authorization_code(
        &self,
        code: &str,
        client_id: Option<&str>,
        redirect_uri: &str,
        code_verifier: &str,
    ) -> Result<SsoTokens, OAuthError> {
        let invalid = |why| Err(OAuthError::bad_request("invalid_grant", why));
        let Some(data) = self.storage.take_code(code).await? else {
            return invalid("Invalid or expired authorization code");
        };
        if client_id.is_some_and(|id| id != data.client_id) {
            return invalid("Authorization code was issued to another client");
        }
        if redirect_uri != data.redirect_uri {
            return invalid("Redirect URI mismatch");
        }
        if !verify_code_challenge(code_verifier, &data.code_challenge) {
            return invalid("Invalid code verifier");
        }
        self.remember_tokens(&data.client_id, &data.tokens).await?;
        Ok(data.tokens)
    }

    /// The client allowed to use this refresh token.
    pub async fn refresh_token_client(
        &self,
        refresh_token: &str,
        client_id: Option<&str>,
    ) -> Result<String, OAuthError> {
        match self.storage.refresh_token_client(refresh_token).await? {
            Some(owner) if client_id.is_none_or(|id| id == owner) => Ok(owner),
            _ => Err(OAuthError::bad_request(
                "invalid_grant",
                "Invalid or expired refresh token",
            )),
        }
    }

    /// Bind a newly issued refresh token to its client and mark the client as in use.
    pub async fn remember_tokens(
        &self,
        client_id: &str,
        tokens: &SsoTokens,
    ) -> Result<(), OAuthError> {
        if let Some(refresh_token) = &tokens.refresh_token {
            self.storage
                .store_refresh_token(refresh_token, client_id, REFRESH_TTL)
                .await?;
        }
        Ok(self.storage.touch_client(client_id).await?)
    }

    pub async fn forget_refresh_token(&self, token: &str) -> Result<(), OAuthError> {
        Ok(self.storage.delete_refresh_token(token).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_rfc7636_example() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(verify_code_challenge(verifier, challenge));
        assert!(!verify_code_challenge("wrong", challenge));
        assert!(!verify_code_challenge(verifier, ""));
    }

    #[test]
    fn redirect_uri_rules() {
        for ok in [
            "https://app.example.com/cb",
            "http://localhost:3000/cb",
            "http://127.0.0.1/cb",
            "http://[::1]:9/cb",
            "cursor://anysphere.cursor-mcp/oauth/callback",
        ] {
            assert!(redirect_uri_is_allowed(ok), "{ok}");
        }
        for bad in [
            "http://example.com/cb",
            "http://localhost.evil.com/cb",
            "javascript:alert(1)",
            "data:text/html,x",
            "https://user:pw@example.com/",
            "https://example.com/#frag",
            "/relative",
        ] {
            assert!(!redirect_uri_is_allowed(bad), "{bad}");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_REDIRECT_URI_LEN));
        assert!(!redirect_uri_is_allowed(&long));
    }

    #[test]
    fn random_tokens_are_long_and_unique() {
        let (a, b) = (random_token(), random_token());
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
    }
}
