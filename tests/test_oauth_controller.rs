//! The OAuth flow end to end, against a stand-in SSO provider.
//!
//! Tests marked `ignore` need PostgreSQL: `make test-all` starts one and runs them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::HashMap;

use common::{
    App,
    sso::{self, Sso, random},
};
use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use template_mcp_server::oauth::service::code_challenge;
use url::Url;

const REDIRECT: &str = "http://localhost:9999/cb";

async fn json_body(response: Response) -> Value {
    response.json().await.unwrap()
}

fn query(location: &Url) -> HashMap<String, String> {
    location.query_pairs().into_owned().collect()
}

fn location(response: &Response) -> Url {
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    response.headers()["location"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap()
}

struct Client {
    id: String,
    secret: String,
    verifier: String,
}

async fn register(app: &App) -> Client {
    let body = json!({"client_name": "<b>Evil</b>", "redirect_uris": [REDIRECT]});
    let response = app.post("/auth/register").json(&body).send().await.unwrap();
    assert_eq!(response.status(), 201);
    let body = json_body(response).await;
    Client {
        id: body["client_id"].as_str().unwrap().into(),
        secret: body["client_secret"].as_str().unwrap().into(),
        verifier: random(),
    }
}

impl Client {
    fn authorize(&self, app: &App) -> reqwest::RequestBuilder {
        app.get("/auth/authorize").query(&[
            ("response_type", "code"),
            ("client_id", &self.id),
            ("redirect_uri", REDIRECT),
            ("code_challenge", &code_challenge(&self.verifier)),
            ("code_challenge_method", "S256"),
            ("state", "client-state"),
        ])
    }

    /// Open the consent page; returns the session cookie and the form's CSRF token.
    async fn open_consent(&self, app: &App) -> (String, String) {
        let response = self.authorize(app).send().await.unwrap();
        assert_eq!(response.status(), 200);
        let cookie = response.headers()["set-cookie"].to_str().unwrap();
        assert!(
            cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"),
            "{cookie}"
        );
        let cookie = cookie.split(';').next().unwrap().to_owned();
        let page = response.text().await.unwrap();
        assert!(!page.contains("<b>Evil</b>"), "client name must be escaped");
        let (_, rest) = page.split_once("name=\"csrf\" value=\"").unwrap();
        (cookie, rest.split('"').next().unwrap().to_owned())
    }

    /// Approve and "log in" at the provider; returns the cookie and the callback path.
    async fn login(&self, app: &App, sso: &Sso) -> (String, String) {
        let (cookie, csrf) = self.open_consent(app).await;
        let response = decide(app, &cookie, &csrf, "allow").await;
        let params = query(&location(&response));
        let sso_code = random();
        sso.lock()
            .unwrap()
            .codes
            .insert(sso_code.clone(), params["code_challenge"].clone());
        assert!(!params.values().any(|v| v == "client-state"));
        (
            cookie,
            format!(
                "/auth/callback/oidc?code={sso_code}&state={}",
                params["state"]
            ),
        )
    }

    /// The whole browser part; returns the one-time code.
    async fn code(&self, app: &App, sso: &Sso) -> String {
        let (cookie, callback) = self.login(app, sso).await;
        let response = app
            .get(&callback)
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        let url = location(&response);
        assert!(url.as_str().starts_with(REDIRECT));
        let params = query(&url);
        assert_eq!(params["state"], "client-state");
        params["code"].clone()
    }

    async fn redeem(&self, app: &App, code: &str, change: (&str, &str)) -> Response {
        let mut form = HashMap::from([
            ("grant_type", "authorization_code"),
            ("client_id", &self.id),
            ("client_secret", &self.secret),
            ("code", code),
            ("redirect_uri", REDIRECT),
            ("code_verifier", &self.verifier),
        ]);
        form.insert(change.0, change.1);
        app.post("/auth/token").form(&form).send().await.unwrap()
    }

    async fn refresh(&self, app: &App, token: &str) -> Response {
        app.post("/auth/token")
            .basic_auth(&self.id, Some(&self.secret))
            .form(&[("grant_type", "refresh_token"), ("refresh_token", token)])
            .send()
            .await
            .unwrap()
    }
}

async fn decide(app: &App, cookie: &str, csrf: &str, decision: &str) -> Response {
    app.post("/auth/authorize")
        .header("cookie", cookie)
        .form(&[("csrf", csrf), ("decision", decision)])
        .send()
        .await
        .unwrap()
}

async fn assert_error(response: Response, status: u16, error: &str) {
    assert_eq!(response.status(), status);
    assert_eq!(json_body(response).await["error"], error);
}

async fn call(app: &App, token: &str) -> Response {
    app.mcp("tools/list", json!({}))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn login_use_refresh_revoke() {
    let (app, sso, _) = sso::start(&[], true).await;
    assert_eq!(app.get("/ready").send().await.unwrap().status(), 200);
    let client = register(&app).await;
    let code = client.code(&app, &sso).await;
    let response = client.redeem(&app, &code, ("", "")).await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let tokens = json_body(response).await;
    let access = tokens["access_token"].as_str().unwrap();
    let refresh = tokens["refresh_token"].as_str().unwrap();
    assert_eq!(call(&app, access).await.status(), 200);

    // Another client cannot use this refresh token.
    let other = register(&app).await;
    assert_error(other.refresh(&app, refresh).await, 400, "invalid_grant").await;

    let rotated = json_body(client.refresh(&app, refresh).await).await;
    let new_refresh = rotated["refresh_token"].as_str().unwrap();
    assert_ne!(new_refresh, refresh);
    assert_error(client.refresh(&app, refresh).await, 400, "invalid_grant").await;

    // Revoking takes effect at once, even though the token was cached as valid.
    let access = rotated["access_token"].as_str().unwrap();
    assert_eq!(call(&app, access).await.status(), 200);
    for token in [access, new_refresh] {
        let revoke = app
            .post("/auth/revoke")
            .basic_auth(&client.id, Some(&client.secret));
        assert_eq!(
            revoke
                .form(&[("token", token)])
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
    }
    assert_eq!(call(&app, access).await.status(), 401);
    assert_error(
        client.refresh(&app, new_refresh).await,
        400,
        "invalid_grant",
    )
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn codes_work_once_and_only_for_their_owner() {
    let (app, sso, _) = sso::start(&[], true).await;
    let client = register(&app).await;
    let other = register(&app).await;

    // Simultaneous redemption: exactly one wins.
    let code = client.code(&app, &sso).await;
    let attempts = (0..8).map(|_| client.redeem(&app, &code, ("", "")));
    let results = futures::future::join_all(attempts).await;
    assert_eq!(results.iter().filter(|r| r.status() == 200).count(), 1);

    for change in [
        ("code_verifier", "wrong"),
        ("redirect_uri", "http://localhost:1/cb"),
    ] {
        let code = client.code(&app, &sso).await;
        assert_error(
            client.redeem(&app, &code, change).await,
            400,
            "invalid_grant",
        )
        .await;
        // A failed attempt burns the code.
        assert_error(
            client.redeem(&app, &code, ("", "")).await,
            400,
            "invalid_grant",
        )
        .await;
    }
    let code = client.code(&app, &sso).await;
    let stolen = Client {
        verifier: client.verifier.clone(),
        ..other
    };
    assert_error(
        stolen.redeem(&app, &code, ("", "")).await,
        400,
        "invalid_grant",
    )
    .await;
    let code = client.code(&app, &sso).await;
    let response = client.redeem(&app, &code, ("client_secret", "wrong")).await;
    assert_error(response, 401, "invalid_client").await;
    let response = client
        .redeem(&app, &code, ("grant_type", "client_credentials"))
        .await;
    assert_error(response, 400, "unsupported_grant_type").await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn authorize_validates_before_redirecting() {
    let (app, _, _) = sso::start(&[], true).await;
    let client = register(&app).await;
    let good = [
        ("response_type", "code"),
        ("client_id", &client.id),
        ("redirect_uri", REDIRECT),
        ("code_challenge", &code_challenge("v")),
        ("code_challenge_method", "S256"),
    ];
    for (key, value) in [
        ("response_type", "token"),
        ("client_id", "unknown"),
        ("redirect_uri", "https://evil.com/cb"),
        ("redirect_uri", "http://localhost:9999/cb/../x"),
        ("code_challenge", ""),
        ("code_challenge_method", "plain"),
    ] {
        let mut params = HashMap::from(good);
        params.insert(key, value);
        let response = app
            .get("/auth/authorize")
            .query(&params)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400, "{key}={value}");
        assert!(!response.headers().contains_key("location"));
    }
    // Same name and URIs: a new client, never the first one's credentials.
    assert_ne!(register(&app).await.id, client.id);
    let body = json!({"client_name": "x", "redirect_uris": ["http://evil.com/cb"]});
    let response = app.post("/auth/register").json(&body).send().await.unwrap();
    assert_error(response, 400, "invalid_redirect_uri").await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn the_login_is_tied_to_the_browser_and_its_consent() {
    let (app, sso, _) = sso::start(&[], true).await;
    let client = register(&app).await;
    let get = async |path: &str, cookie: &str| {
        app.get(path).header("cookie", cookie).send().await.unwrap()
    };

    let (cookie, csrf) = client.open_consent(&app).await;
    assert_error(
        decide(&app, &cookie, "forged", "allow").await,
        400,
        "invalid_request",
    )
    .await;
    assert_error(
        decide(&app, "", &csrf, "allow").await,
        400,
        "invalid_request",
    )
    .await;
    let denied = query(&location(&decide(&app, &cookie, &csrf, "deny").await));
    assert_eq!(denied["error"], "access_denied");

    // Skipping consent: the attacker's callback has no state from this browser.
    let skipped = get("/auth/callback/oidc?code=x&state=guess", &cookie).await;
    assert_error(skipped, 400, "invalid_request").await;

    // Login CSRF: a victim's browser without, or with another, login session.
    let (cookie, callback) = client.login(&app, &sso).await;
    let (other_cookie, _) = client.open_consent(&app).await;
    for wrong in ["", other_cookie.as_str(), "mcp_session=tampered"] {
        assert_error(get(&callback, wrong).await, 400, "invalid_request").await;
    }
    // The provider is down, then the user retries.
    sso.lock().unwrap().down = true;
    let failed = query(&location(&get(&callback, &cookie).await));
    assert_eq!(failed["error"], "temporarily_unavailable");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn cursor_mode_still_enforces_pkce() {
    let (app, sso, _) = sso::start(&[("COMPATIBLE_WITH_CURSOR", "true")], true).await;
    let client = register(&app).await;
    let redeem = async |verifier: &str| {
        let code = client.code(&app, &sso).await;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT),
            ("code_verifier", verifier),
        ];
        app.post("/auth/token").form(&form).send().await.unwrap()
    };
    assert_eq!(redeem(&client.verifier).await.status(), 200);
    assert_error(redeem("wrong").await, 400, "invalid_grant").await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn expired_rows_are_purged_and_unusable() {
    use std::time::Duration;
    use template_mcp_server::storage::storage_service::Client as Row;
    let (_, _, storage) = sso::start(&[], true).await;
    let storage = storage.unwrap();
    let row = Row {
        client_id: random(),
        client_secret_hash: None,
        client_name: "x".into(),
        redirect_uris: vec![],
    };
    storage.store_client(&row).await.unwrap();
    let (live, dead) = (random(), random());
    storage
        .store_refresh_token(&live, &row.client_id, Duration::from_secs(60))
        .await
        .unwrap();
    storage
        .store_refresh_token(&dead, &row.client_id, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(storage.refresh_token_client(&dead).await.unwrap(), None);
    assert!(storage.purge_expired().await.unwrap() >= 1);
    // The unused client is still inside its 7 days, and the live token is untouched.
    assert_eq!(
        storage.refresh_token_client(&live).await.unwrap(),
        Some(row.client_id)
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn missing_and_bad_tokens_get_a_discoverable_401() {
    let (app, sso, _) = sso::start(&[], true).await;
    let response = app
        .mcp("initialize", common::initialize_params())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    let challenge = response.headers()["www-authenticate"].to_str().unwrap();
    let metadata = challenge.split('"').nth(1).unwrap().parse::<Url>().unwrap();
    let resource = json_body(app.get(metadata.path()).send().await.unwrap()).await;
    assert_eq!(resource["resource"], "http://localhost:5001/mcp");
    let server = app
        .get("/.well-known/oauth-authorization-server")
        .send()
        .await
        .unwrap();
    assert_eq!(
        json_body(server).await["issuer"],
        resource["authorization_servers"][0]
    );

    let bad = call(&app, "bad").await;
    assert_eq!(bad.status(), 401);
    assert!(
        bad.headers()["www-authenticate"]
            .to_str()
            .unwrap()
            .contains("invalid_token")
    );

    // Verified once, then cached.
    let before = sso.lock().unwrap().introspections;
    for _ in 0..5 {
        assert_eq!(call(&app, "good-cached").await.status(), 200);
    }
    assert_eq!(sso.lock().unwrap().introspections, before + 1);

    // An outage is not a 401: clients would throw away a good token.
    sso.lock().unwrap().down = true;
    assert_eq!(call(&app, "good-other").await.status(), 503);
    assert_eq!(call(&app, "good-cached").await.status(), 200);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn tokens_for_another_audience_are_refused() {
    // The stand-in provider issues every token for the audience "mcp".
    for (audience, status) in [("mcp", 200), ("another-server", 401)] {
        let (app, _, _) = sso::start(&[("SSO_EXPECTED_AUDIENCE", audience)], true).await;
        assert_eq!(call(&app, "good").await.status(), status);
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn revocation_is_honest_without_a_provider_url() {
    let (app, _, _) = sso::start(&[("SSO_REVOCATION_URL", "")], true).await;
    let client = register(&app).await;
    let revoke = app
        .post("/auth/revoke")
        .basic_auth(&client.id, Some(&client.secret))
        .form(&[("token", "good")]);
    assert_error(revoke.send().await.unwrap(), 400, "unsupported_token_type").await;
}

#[tokio::test]
async fn local_browser_mode_lists_tools_but_does_not_trust_strangers() {
    let (app, _, _) = sso::start(&[("USE_EXTERNAL_BROWSER_AUTH", "true")], false).await;
    let list = app.mcp("tools/list", json!({})).send().await.unwrap();
    assert_eq!(list.status(), 200);
    // A tool call would open a real browser, so no test makes one.
    let forged = app
        .get("/auth/callback/oidc?code=x&state=guess")
        .send()
        .await
        .unwrap();
    assert_error(forged, 400, "invalid_request").await;
}
