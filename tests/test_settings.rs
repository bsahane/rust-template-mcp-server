#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{settings, try_settings};
use secrecy::ExposeSecret;
use template_mcp_server::settings::Transport;

const AUTH: &[(&str, &str)] = &[
    ("SSO_CLIENT_ID", "id"),
    ("SSO_CLIENT_SECRET", "secret"),
    (
        "SSO_CALLBACK_URL",
        "https://mcp.example.com/auth/callback/oidc",
    ),
    ("SSO_AUTHORIZATION_URL", "https://sso.example.com/auth"),
    ("SSO_TOKEN_URL", "https://sso.example.com/token"),
    (
        "SSO_INTROSPECTION_URL",
        "https://sso.example.com/introspect",
    ),
    ("POSTGRES_HOST", "db"),
    ("POSTGRES_DB", "db"),
    ("POSTGRES_USER", "user"),
];

fn errors(base: &[(&str, &str)], extra: &[(&str, &str)]) -> String {
    match try_settings(&[base, extra].concat()) {
        Ok(_) => String::new(),
        Err(e) => e.to_string(),
    }
}

#[test]
fn defaults() {
    let s = settings(&[("ENABLE_AUTH", "false")]);
    assert_eq!((s.mcp_host.as_str(), s.mcp_port), ("localhost", 5001));
    assert_eq!(s.mcp_transport_protocol, Transport::Http);
    assert_eq!(s.public_origin(), "http://localhost:5001");
    assert!(s.mcp_stateless && !s.cors_enabled && !s.cors_credentials);
}

#[test]
fn auth_is_on_by_default_and_reports_everything_missing() {
    let message = errors(&[], &[]);
    for (name, _) in AUTH {
        assert!(message.contains(name), "{name} not reported in {message}");
    }
    assert_eq!(errors(AUTH, &[]), "");
}

#[test]
fn invalid_values_are_refused() {
    let base = &[("ENABLE_AUTH", "false")];
    for (key, value) in [
        ("MCP_PORT", "80"),
        ("MCP_PORT", "70000"),
        ("MCP_PORT", "x"),
        ("METRICS_PORT", "5001"),
        ("MCP_TRANSPORT_PROTOCOL", "carrier-pigeon"),
        ("MCP_HOST_ENDPOINT", "not a url"),
        ("MCP_HOST_ENDPOINT", "ftp://example.com"),
        ("LOG_LEVEL", "LOUD"),
        ("MCP_STATELESS", "maybe"),
        ("MCP_REQUEST_TIMEOUT_SECONDS", "0"),
        ("CORS_ORIGINS", "[not json"),
    ] {
        let message = errors(base, &[(key, value)]);
        assert!(message.contains(key), "{key}={value}: {message:?}");
    }
    // Half a TLS pair must fail, not silently serve plain HTTP.
    assert!(errors(base, &[("MCP_SSL_CERTFILE", "/c.pem")]).contains("set together"));
    // Browsers and the CORS layer both reject this combination.
    let cors = [("CORS_ENABLED", "true"), ("CORS_CREDENTIALS", "true")];
    assert!(errors(base, &cors).contains("CORS_CREDENTIALS"));
}

#[test]
fn production_auth_is_strict() {
    let production =
        |extra: &[(&str, &str)]| errors(AUTH, &[&[("ENVIRONMENT", "production")], extra].concat());
    let secret = "x".repeat(32);
    let good = ("SESSION_SECRET", secret.as_str());
    assert_eq!(production(&[good]), "");
    assert!(production(&[]).contains("SESSION_SECRET"));
    assert!(production(&[("SESSION_SECRET", "short")]).contains("SESSION_SECRET"));
    let placeholder = ("SESSION_SECRET", "CHANGE_ME_CHANGE_ME_CHANGE_ME_CHANGE_ME");
    assert!(production(&[placeholder]).contains("placeholder"));
    let plain = ("SSO_TOKEN_URL", "http://sso.example.com/token");
    assert!(production(&[good, plain]).contains("SSO_TOKEN_URL"));
    assert_eq!(errors(AUTH, &[plain]), "");
}

#[test]
fn local_browser_mode_stays_on_this_machine() {
    let mode = ("USE_EXTERNAL_BROWSER_AUTH", "true");
    // It needs no database.
    assert_eq!(errors(&AUTH[..6], &[mode]), "");
    for extra in [("ENVIRONMENT", "production"), ("MCP_HOST", "0.0.0.0")] {
        assert!(errors(AUTH, &[mode, extra]).contains("USE_EXTERNAL_BROWSER_AUTH"));
    }
}

#[test]
fn lists_accept_json_and_commas() {
    for raw in [r#"["a", "b"]"#, "a, b", "a,b,"] {
        let s = settings(&[("ENABLE_AUTH", "false"), ("CORS_ORIGINS", raw)]);
        assert_eq!(s.cors_origins, ["a", "b"], "{raw}");
    }
}

#[test]
fn secrets_come_from_files_and_stay_out_of_debug_output() {
    let path = std::env::temp_dir().join(format!("mcp-secret-{}", std::process::id()));
    std::fs::write(&path, "from-file\n").unwrap();
    let file = [
        ("SSO_CLIENT_SECRET", ""),
        ("SSO_CLIENT_SECRET_FILE", path.to_str().unwrap()),
    ];
    let s = settings(&[AUTH, &file].concat());
    std::fs::remove_file(&path).unwrap();
    assert_eq!(s.sso_client_secret.expose_secret(), "from-file");
    assert!(!format!("{s:?}").contains("from-file"));
    assert!(errors(AUTH, &[("POSTGRES_PASSWORD_FILE", "/does/not/exist")]).contains("cannot read"));
}
