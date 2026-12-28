//! Token introspection against the SSO provider: RFC 7662, or Google-style tokeninfo.

use reqwest::Client;
use secrecy::ExposeSecret;
use serde_json::{Map, Value, json};

use crate::settings::{IntrospectionMode, Settings};

/// Token claims in RFC 7662 shape.
pub type Claims = Map<String, Value>;

pub async fn introspect(
    http: &Client,
    settings: &Settings,
    token: &str,
) -> Result<Claims, reqwest::Error> {
    let url = &settings.sso_introspection_url;
    match settings.sso_introspection_mode {
        IntrospectionMode::Rfc7662 => {
            http.post(url)
                .form(&[
                    ("token", token),
                    ("client_id", &settings.sso_client_id),
                    ("client_secret", settings.sso_client_secret.expose_secret()),
                ])
                .send()
                .await?
                .error_for_status()?
                .json()
                .await
        }
        IntrospectionMode::TokenInfo => {
            let response = http
                .get(url)
                .query(&[("access_token", token)])
                .send()
                .await?;
            // Google answers 400 for a bad token; that is a verdict, not an outage.
            if response.status().is_client_error() {
                return Ok(inactive("invalid_token"));
            }
            let data = response.error_for_status()?.json().await?;
            Ok(normalize_tokeninfo(data, &settings.sso_client_id))
        }
    }
}

fn inactive(error: &str) -> Claims {
    Claims::from_iter([
        ("active".into(), json!(false)),
        ("error".into(), json!(error)),
    ])
}

/// Map a tokeninfo payload to RFC 7662 shape.
///
/// The audience must be this app. tokeninfo confirms any valid token from the provider, so
/// without this check a token issued to an unrelated app would be accepted here.
pub fn normalize_tokeninfo(mut data: Claims, client_id: &str) -> Claims {
    if data.contains_key("error") || !(data.contains_key("sub") || data.contains_key("email")) {
        return inactive("invalid_token");
    }
    let audience = data.get("aud").or_else(|| data.get("azp"));
    if audience.and_then(Value::as_str) != Some(client_id) {
        return inactive("audience_mismatch");
    }
    data.insert("active".into(), json!(true));
    data.entry("token_type").or_insert_with(|| json!("Bearer"));
    data
}

/// Why a token must be refused, or `None` if it is good.
pub fn rejection(claims: &Claims, audience: Option<&str>, now: u64) -> Option<&'static str> {
    if claims.get("active") != Some(&Value::Bool(true)) {
        return Some("token is not active");
    }
    if let Some(exp) = claims.get("exp") {
        match expiry(exp) {
            Some(exp) if exp > now => {}
            _ => return Some("token has expired"),
        }
    }
    let lower = |key| {
        claims
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_lowercase)
    };
    if let Some(kind) = lower("token_type")
        && !matches!(kind.as_str(), "bearer" | "access_token")
    {
        return Some("not an access token");
    }
    // Keycloak reports the kind of token here.
    if let Some(kind) = lower("typ")
        && matches!(kind.as_str(), "refresh" | "offline" | "id")
    {
        return Some("not an access token");
    }
    if let Some(expected) = audience {
        let matches = match claims.get("aud") {
            Some(Value::String(aud)) => aud == expected,
            Some(Value::Array(list)) => list.iter().any(|aud| aud == expected),
            _ => false,
        };
        if !matches {
            return Some("token was issued for another audience");
        }
    }
    None
}

/// `exp` as seconds since the epoch; Google sends it as a string.
pub fn expiry(exp: &Value) -> Option<u64> {
    exp.as_u64()
        .or_else(|| exp.as_f64().map(|f| f as u64))
        .or_else(|| exp.as_str()?.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(value: Value) -> Claims {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn rejection_rules() {
        let check = |value, audience| rejection(&claims(value), audience, 1_000);
        assert_eq!(check(json!({"active": true}), None), None);
        assert_eq!(check(json!({"active": true, "exp": 1_001}), None), None);
        assert_eq!(check(json!({"active": true, "exp": "1001"}), None), None);
        for bad in [
            json!({}),
            json!({"active": false}),
            json!({"active": "true"}),
            json!({"active": true, "exp": 1_000}),
            json!({"active": true, "exp": "soon"}),
            json!({"active": true, "token_type": "Refresh"}),
            json!({"active": true, "typ": "Offline"}),
        ] {
            assert!(check(bad.clone(), None).is_some(), "accepted {bad}");
        }
        for (aud, ok) in [
            (json!("mcp"), true),
            (json!(["other", "mcp"]), true),
            (json!("other"), false),
            (json!(null), false),
        ] {
            let result = check(json!({"active": true, "aud": aud}), Some("mcp"));
            assert_eq!(result.is_none(), ok, "aud {aud}");
        }
    }

    #[test]
    fn tokeninfo_requires_our_audience() {
        let active = |value| normalize_tokeninfo(claims(value), "me")["active"] == json!(true);
        assert!(active(json!({"sub": "1", "aud": "me"})));
        assert!(active(json!({"email": "a@b.c", "azp": "me"})));
        assert!(!active(json!({"sub": "1", "aud": "someone-else"})));
        assert!(!active(json!({"sub": "1"})));
        assert!(!active(json!({"aud": "me"})));
        assert!(!active(json!({"sub": "1", "aud": "me", "error": "x"})));
    }
}
