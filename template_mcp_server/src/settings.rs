//! Configuration, loaded from environment variables (and `.env` in development).
//!
//! Variable names match the Python template, so an existing `.env` keeps working.

use std::{cell::RefCell, fmt::Display, path::PathBuf, str::FromStr};

use secrecy::{ExposeSecret, SecretString};
use sqlx::postgres::PgSslMode;
use url::{Host, Url};

const LOG_LEVELS: [&str; 5] = ["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"];
const MIN_SESSION_SECRET_LEN: usize = 32;

/// Every problem found, so a misconfigured deployment is fixed in one pass.
#[derive(Debug, thiserror::Error)]
#[error("invalid configuration:\n  - {}", .0.join("\n  - "))]
pub struct SettingsError(pub Vec<String>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Http,
    StreamableHttp,
    Sse,
}

impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::StreamableHttp => "streamable-http",
            Self::Sse => "sse",
        }
    }
}

impl FromStr for Transport {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "http" => Ok(Self::Http),
            "streamable-http" => Ok(Self::StreamableHttp),
            "sse" => Ok(Self::Sse),
            _ => Err("must be one of http, streamable-http, sse"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntrospectionMode {
    /// POST introspection (Keycloak, Auth0, Okta, Red Hat SSO).
    Rfc7662,
    /// `GET ?access_token=` for providers without RFC 7662, such as Google.
    TokenInfo,
}

impl FromStr for IntrospectionMode {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "rfc7662" => Ok(Self::Rfc7662),
            "tokeninfo" => Ok(Self::TokenInfo),
            _ => Err("must be rfc7662 or tokeninfo"),
        }
    }
}

/// `Debug` is safe to log: secrets are `SecretString`, which prints as redacted.
#[derive(Debug, Clone)]
pub struct Settings {
    pub mcp_host: String,
    pub mcp_port: u16,
    pub mcp_ssl_keyfile: Option<PathBuf>,
    pub mcp_ssl_certfile: Option<PathBuf>,
    pub mcp_transport_protocol: Transport,
    /// Public URL of this server; used for OAuth discovery and Host validation.
    pub mcp_host_endpoint: Url,
    /// Extra `Host` values to accept, besides loopback and `mcp_host_endpoint`. `*` accepts any.
    pub mcp_allowed_hosts: Vec<String>,
    /// Serve Streamable HTTP without server-side sessions, so any replica can answer.
    pub mcp_stateless: bool,
    pub mcp_request_timeout_seconds: u64,
    pub mcp_max_body_bytes: usize,
    pub mcp_max_concurrent_requests: usize,
    pub metrics_port: Option<u16>,
    pub log_level: String,
    pub environment: String,

    pub cors_enabled: bool,
    pub cors_origins: Vec<String>,
    pub cors_credentials: bool,
    pub cors_methods: Vec<String>,
    pub cors_headers: Vec<String>,

    pub enable_auth: bool,
    pub use_external_browser_auth: bool,
    pub compatible_with_cursor: bool,
    pub session_secret: SecretString,
    pub sso_client_id: String,
    pub sso_client_secret: SecretString,
    pub sso_callback_url: String,
    pub sso_authorization_url: String,
    pub sso_token_url: String,
    pub sso_introspection_url: String,
    pub sso_introspection_mode: IntrospectionMode,
    pub sso_introspection_cache_seconds: u64,
    pub sso_revocation_url: Option<String>,
    /// When set, only tokens issued for this audience are accepted.
    pub sso_expected_audience: Option<String>,
    pub sso_scopes: Vec<String>,

    pub postgres_host: String,
    pub postgres_port: u16,
    pub postgres_db: String,
    pub postgres_user: String,
    pub postgres_password: SecretString,
    pub postgres_sslmode: PgSslMode,
    pub postgres_pool_size: u32,
    pub postgres_max_connections: u32,
}

impl Settings {
    /// Load `.env` (real environment variables win), then read and validate everything.
    pub fn load() -> Result<Self, SettingsError> {
        match dotenvy::dotenv() {
            Err(e) if !e.not_found() => {
                return Err(SettingsError(vec![format!("could not read .env: {e}")]));
            }
            _ => {}
        }
        Self::from_lookup(&|key| std::env::var(key).ok())
    }

    /// Build settings from any key/value source; tests pass a map instead of the environment.
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, SettingsError> {
        let env = Env {
            get,
            errors: RefCell::default(),
        };
        let default_endpoint = "http://localhost:5001";
        let settings = Self {
            mcp_host: env.text("MCP_HOST", "localhost"),
            mcp_port: env.parse("MCP_PORT", 5001),
            mcp_ssl_keyfile: env.value("MCP_SSL_KEYFILE").map(PathBuf::from),
            mcp_ssl_certfile: env.value("MCP_SSL_CERTFILE").map(PathBuf::from),
            mcp_transport_protocol: env.parse("MCP_TRANSPORT_PROTOCOL", Transport::Http),
            mcp_host_endpoint: env.url("MCP_HOST_ENDPOINT", default_endpoint),
            mcp_allowed_hosts: env.list("MCP_ALLOWED_HOSTS", &[]),
            mcp_stateless: env.flag("MCP_STATELESS", true),
            mcp_request_timeout_seconds: env.parse("MCP_REQUEST_TIMEOUT_SECONDS", 60),
            mcp_max_body_bytes: env.parse("MCP_MAX_BODY_BYTES", 4 * 1024 * 1024),
            mcp_max_concurrent_requests: env.parse("MCP_MAX_CONCURRENT_REQUESTS", 1024),
            metrics_port: env
                .value("METRICS_PORT")
                .map(|_| env.parse("METRICS_PORT", 0)),
            log_level: env
                .value("LOG_LEVEL")
                .unwrap_or_else(|| env.text("PYTHON_LOG_LEVEL", "INFO"))
                .to_uppercase(),
            environment: env.text("ENVIRONMENT", "development").to_lowercase(),

            cors_enabled: env.flag("CORS_ENABLED", false),
            cors_origins: env.list("CORS_ORIGINS", &["*"]),
            cors_credentials: env.flag("CORS_CREDENTIALS", false),
            cors_methods: env.list("CORS_METHODS", &["*"]),
            cors_headers: env.list("CORS_HEADERS", &["*"]),

            enable_auth: env.flag("ENABLE_AUTH", true),
            use_external_browser_auth: env.flag("USE_EXTERNAL_BROWSER_AUTH", false),
            compatible_with_cursor: env.flag("COMPATIBLE_WITH_CURSOR", false),
            session_secret: env.secret("SESSION_SECRET"),
            sso_client_id: env.text("SSO_CLIENT_ID", ""),
            sso_client_secret: env.secret("SSO_CLIENT_SECRET"),
            sso_callback_url: env.text("SSO_CALLBACK_URL", ""),
            sso_authorization_url: env.text("SSO_AUTHORIZATION_URL", ""),
            sso_token_url: env.text("SSO_TOKEN_URL", ""),
            sso_introspection_url: env.text("SSO_INTROSPECTION_URL", ""),
            sso_introspection_mode: env.parse("SSO_INTROSPECTION_MODE", IntrospectionMode::Rfc7662),
            sso_introspection_cache_seconds: env.parse("SSO_INTROSPECTION_CACHE_SECONDS", 30),
            sso_revocation_url: env.value("SSO_REVOCATION_URL"),
            sso_expected_audience: env.value("SSO_EXPECTED_AUDIENCE"),
            sso_scopes: env.list("SSO_SCOPES", &["email", "openid", "profile"]),

            postgres_host: env.text("POSTGRES_HOST", ""),
            postgres_port: env.parse("POSTGRES_PORT", 5432),
            postgres_db: env.text("POSTGRES_DB", ""),
            postgres_user: env.text("POSTGRES_USER", ""),
            postgres_password: env.secret("POSTGRES_PASSWORD"),
            postgres_sslmode: env.parse("POSTGRES_SSLMODE", PgSslMode::Prefer),
            postgres_pool_size: env.parse("POSTGRES_POOL_SIZE", 2),
            postgres_max_connections: env.parse("POSTGRES_MAX_CONNECTIONS", 20),
        };
        let mut errors = env.errors.into_inner();
        settings.validate(&mut errors);
        if errors.is_empty() {
            Ok(settings)
        } else {
            Err(SettingsError(errors))
        }
    }

    pub fn is_production(&self) -> bool {
        self.environment == "production"
    }

    /// `scheme://host[:port]`, without a trailing slash.
    pub fn public_origin(&self) -> String {
        self.mcp_host_endpoint.origin().ascii_serialization()
    }

    fn validate(&self, errors: &mut Vec<String>) {
        let mut check = |ok: bool, message: &str| {
            if !ok {
                errors.push(message.to_owned());
            }
        };
        check(self.mcp_port >= 1024, "MCP_PORT must be 1024-65535");
        check(
            self.metrics_port != Some(self.mcp_port),
            "METRICS_PORT must differ from MCP_PORT",
        );
        check(
            LOG_LEVELS.contains(&self.log_level.as_str()),
            "LOG_LEVEL must be one of DEBUG, INFO, WARNING, ERROR, CRITICAL",
        );
        check(
            self.mcp_ssl_keyfile.is_some() == self.mcp_ssl_certfile.is_some(),
            "MCP_SSL_KEYFILE and MCP_SSL_CERTFILE must be set together",
        );
        check(
            self.mcp_request_timeout_seconds > 0
                && self.mcp_max_body_bytes > 0
                && self.mcp_max_concurrent_requests > 0,
            "MCP_REQUEST_TIMEOUT_SECONDS, MCP_MAX_BODY_BYTES and MCP_MAX_CONCURRENT_REQUESTS must be above 0",
        );
        check(
            !(self.cors_enabled
                && self.cors_credentials
                && [&self.cors_origins, &self.cors_methods, &self.cors_headers]
                    .iter()
                    .any(|list| list.iter().any(|v| v == "*"))),
            "CORS_CREDENTIALS=true needs explicit CORS_ORIGINS, CORS_METHODS and CORS_HEADERS, not \"*\"",
        );
        if self.enable_auth {
            self.validate_auth(errors);
        }
    }

    fn validate_auth(&self, errors: &mut Vec<String>) {
        let production = self.is_production();
        for (name, value) in [
            ("SSO_CLIENT_ID", self.sso_client_id.as_str()),
            ("SSO_CLIENT_SECRET", self.sso_client_secret.expose_secret()),
        ] {
            if value.is_empty() {
                errors.push(format!("{name} is required when ENABLE_AUTH=true"));
            }
        }
        let revocation = self.sso_revocation_url.as_deref();
        for (name, value) in [
            ("SSO_CALLBACK_URL", Some(self.sso_callback_url.as_str())),
            (
                "SSO_AUTHORIZATION_URL",
                Some(self.sso_authorization_url.as_str()),
            ),
            ("SSO_TOKEN_URL", Some(self.sso_token_url.as_str())),
            (
                "SSO_INTROSPECTION_URL",
                Some(self.sso_introspection_url.as_str()),
            ),
            ("SSO_REVOCATION_URL", revocation),
        ] {
            let Some(value) = value else { continue };
            match Url::parse(value) {
                Ok(u) if u.scheme() == "https" || (u.scheme() == "http" && !production) => {}
                Ok(u) if u.scheme() == "http" && is_loopback(&u) => {}
                _ if value.is_empty() => {
                    errors.push(format!("{name} is required when ENABLE_AUTH=true"));
                }
                _ => errors.push(format!(
                    "{name} must be an https:// URL (http:// only outside production)"
                )),
            }
        }
        if self.sso_scopes.is_empty() {
            errors.push("SSO_SCOPES needs at least one scope when ENABLE_AUTH=true".into());
        }

        if self.use_external_browser_auth {
            // One token is shared by every caller in this mode, so it must stay on this machine.
            if production || !matches!(self.mcp_host.as_str(), "localhost" | "127.0.0.1" | "::1") {
                errors.push(
                    "USE_EXTERNAL_BROWSER_AUTH is for local development: it needs a loopback MCP_HOST and ENVIRONMENT other than production".into(),
                );
            }
            return;
        }

        for (name, value) in [
            ("POSTGRES_HOST", &self.postgres_host),
            ("POSTGRES_DB", &self.postgres_db),
            ("POSTGRES_USER", &self.postgres_user),
        ] {
            if value.is_empty() {
                errors.push(format!("{name} is required when ENABLE_AUTH=true"));
            }
        }
        if self.postgres_max_connections == 0
            || self.postgres_pool_size > self.postgres_max_connections
        {
            errors.push(
                "POSTGRES_MAX_CONNECTIONS must be above 0 and at least POSTGRES_POOL_SIZE".into(),
            );
        }
        let secret = self.session_secret.expose_secret();
        if production || !secret.is_empty() {
            if secret.len() < MIN_SESSION_SECRET_LEN {
                errors.push(format!(
                    "SESSION_SECRET must be at least {MIN_SESSION_SECRET_LEN} characters (try: openssl rand -hex 32)"
                ));
            }
            if secret.starts_with("CHANGE_ME") {
                errors.push("SESSION_SECRET still has its placeholder value".into());
            }
        }
        if production && self.postgres_password.expose_secret() == "CHANGE_ME" {
            errors.push("POSTGRES_PASSWORD still has its placeholder value".into());
        }
    }
}

/// True for `localhost`, `127.0.0.0/8` and `::1`.
pub fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Typed access to raw variables that records errors instead of stopping at the first.
struct Env<'a> {
    get: &'a dyn Fn(&str) -> Option<String>,
    errors: RefCell<Vec<String>>,
}

impl Env<'_> {
    fn error(&self, message: String) {
        self.errors.borrow_mut().push(message);
    }

    /// Empty means unset, because ConfigMaps and `.env` files often carry blank entries.
    fn value(&self, key: &str) -> Option<String> {
        (self.get)(key)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }

    fn text(&self, key: &str, default: &str) -> String {
        self.value(key).unwrap_or_else(|| default.to_owned())
    }

    fn parse<T: FromStr<Err: Display>>(&self, key: &str, default: T) -> T {
        match self.value(key).map(|v| v.parse()) {
            None => default,
            Some(Ok(value)) => value,
            Some(Err(e)) => {
                self.error(format!("{key}: {e}"));
                default
            }
        }
    }

    fn flag(&self, key: &str, default: bool) -> bool {
        match self.value(key).map(|v| v.to_lowercase()).as_deref() {
            None => default,
            Some("true" | "1" | "yes" | "on") => true,
            Some("false" | "0" | "no" | "off") => false,
            Some(_) => {
                self.error(format!("{key} must be true or false"));
                default
            }
        }
    }

    /// A JSON array (`["a","b"]`, as Pydantic expects) or a comma-separated list.
    fn list(&self, key: &str, default: &[&str]) -> Vec<String> {
        let Some(raw) = self.value(key) else {
            return default.iter().map(|&s| s.to_owned()).collect();
        };
        if raw.starts_with('[') {
            return serde_json::from_str(&raw).unwrap_or_else(|e| {
                self.error(format!("{key} is not a JSON array of strings: {e}"));
                Vec::new()
            });
        }
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn url(&self, key: &str, default: &str) -> Url {
        let raw = self.text(key, default);
        match Url::parse(&raw) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => url,
            _ => {
                self.error(format!("{key} must be an http:// or https:// URL"));
                // Never used: a recorded error makes `from_lookup` fail.
                #[allow(clippy::expect_used)]
                Url::parse(default).expect("default URL is valid")
            }
        }
    }

    /// Read `KEY`, or the file named by `KEY_FILE` (Docker and Podman secrets).
    fn secret(&self, key: &str) -> SecretString {
        let file_key = format!("{key}_FILE");
        let value = match (self.value(key), self.value(&file_key)) {
            (Some(value), _) => value,
            (None, None) => String::new(),
            (None, Some(path)) => match std::fs::read_to_string(&path) {
                Ok(content) => content.trim().to_owned(),
                Err(e) => {
                    self.error(format!("{file_key}: cannot read {path}: {e}"));
                    String::new()
                }
            },
        };
        value.into()
    }
}
