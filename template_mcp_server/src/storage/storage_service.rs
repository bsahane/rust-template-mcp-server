//! PostgreSQL storage for OAuth clients, one-time codes and refresh token bindings.

use std::time::Duration;

use secrecy::ExposeSecret;
use sha2::{Digest, Sha256};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
    types::Json,
};

use crate::{oauth::models::SsoTokens, settings::Settings};

/// How long to wait for a connection, including for a database that is still starting.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Client {
    pub client_id: String,
    pub client_secret_hash: Option<Vec<u8>>,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
}

pub struct AuthorizationCode {
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub tokens: SsoTokens,
}

pub fn hash(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}

#[derive(Clone)]
pub struct StorageService {
    pool: PgPool,
}

impl StorageService {
    /// Connect and apply pending migrations. Migrations take an advisory lock, so several
    /// replicas can start at once.
    pub async fn connect(settings: &Settings) -> Result<Self, sqlx::Error> {
        let options = PgConnectOptions::new()
            .host(&settings.postgres_host)
            .port(settings.postgres_port)
            .database(&settings.postgres_db)
            .username(&settings.postgres_user)
            .password(settings.postgres_password.expose_secret())
            .ssl_mode(settings.postgres_sslmode)
            .application_name(env!("CARGO_PKG_NAME"))
            .options([("statement_timeout", "30s")]);
        let pool = PgPoolOptions::new()
            .min_connections(settings.postgres_pool_size)
            .max_connections(settings.postgres_max_connections)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_with(options)
            .await?;
        sqlx::migrate!("template_mcp_server/src/storage/migrations")
            .run(&pool)
            .await?;
        Ok(Self { pool })
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub async fn is_healthy(&self) -> bool {
        let ping = sqlx::query("SELECT 1").execute(&self.pool);
        match tokio::time::timeout(Duration::from_secs(2), ping).await {
            Ok(Ok(_)) => true,
            Ok(Err(error)) => {
                tracing::warn!(%error, "database health check failed");
                false
            }
            Err(_) => {
                tracing::warn!("database health check timed out");
                false
            }
        }
    }

    pub async fn store_client(&self, client: &Client) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO mcp_oauth_clients (client_id, client_secret_hash, client_name, redirect_uris)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(&client.client_id)
        .bind(&client.client_secret_hash)
        .bind(&client.client_name)
        .bind(&client.redirect_uris)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_client(&self, client_id: &str) -> Result<Option<Client>, sqlx::Error> {
        type Row = (String, Option<Vec<u8>>, String, Vec<String>);
        let row: Option<Row> = sqlx::query_as(
            "SELECT client_id, client_secret_hash, client_name, redirect_uris
             FROM mcp_oauth_clients WHERE client_id = $1",
        )
        .bind(client_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(
            |(client_id, client_secret_hash, client_name, redirect_uris)| Client {
                client_id,
                client_secret_hash,
                client_name,
                redirect_uris,
            },
        ))
    }

    pub async fn store_code(
        &self,
        code: &str,
        data: &AuthorizationCode,
        ttl: Duration,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO mcp_oauth_codes
                 (code_hash, client_id, redirect_uri, code_challenge, sso_tokens, expires_at)
             VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6))",
        )
        .bind(hash(code))
        .bind(&data.client_id)
        .bind(&data.redirect_uri)
        .bind(&data.code_challenge)
        .bind(Json(&data.tokens))
        .bind(ttl.as_secs_f64())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Return the code's data and delete it in one statement, so a code can only ever be
    /// redeemed once, even by simultaneous requests on different replicas.
    pub async fn take_code(&self, code: &str) -> Result<Option<AuthorizationCode>, sqlx::Error> {
        type Row = (String, String, String, Json<SsoTokens>, bool);
        let row: Option<Row> = sqlx::query_as(
            "DELETE FROM mcp_oauth_codes WHERE code_hash = $1
             RETURNING client_id, redirect_uri, code_challenge, sso_tokens, expires_at > now()",
        )
        .bind(hash(code))
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(
            |(client_id, redirect_uri, code_challenge, Json(tokens), valid)| {
                valid.then_some(AuthorizationCode {
                    client_id,
                    redirect_uri,
                    code_challenge,
                    tokens,
                })
            },
        ))
    }

    pub async fn store_refresh_token(
        &self,
        token: &str,
        client_id: &str,
        ttl: Duration,
    ) -> Result<(), sqlx::Error> {
        // Providers that do not rotate return the same token again; that extends it. The WHERE
        // clause keeps a token bound to the client it was first issued to.
        sqlx::query(
            "INSERT INTO mcp_oauth_refresh_tokens (token_hash, client_id, expires_at)
             VALUES ($1, $2, now() + make_interval(secs => $3))
             ON CONFLICT (token_hash) DO UPDATE SET expires_at = EXCLUDED.expires_at
             WHERE mcp_oauth_refresh_tokens.client_id = EXCLUDED.client_id",
        )
        .bind(hash(token))
        .bind(client_id)
        .bind(ttl.as_secs_f64())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Record a successful token request, which keeps the client out of `purge_expired`.
    pub async fn touch_client(&self, client_id: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE mcp_oauth_clients SET last_used_at = now() WHERE client_id = $1")
            .bind(client_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The client a refresh token belongs to, if the token is known and not expired.
    pub async fn refresh_token_client(&self, token: &str) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT client_id FROM mcp_oauth_refresh_tokens
             WHERE token_hash = $1 AND expires_at > now()",
        )
        .bind(hash(token))
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn delete_refresh_token(&self, token: &str) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM mcp_oauth_refresh_tokens WHERE token_hash = $1")
            .bind(hash(token))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Drop expired rows, and registrations nobody completed a login with. Registration is
    /// open to anyone, so without this the clients table would grow forever.
    pub async fn purge_expired(&self) -> Result<u64, sqlx::Error> {
        let mut deleted = 0;
        for statement in [
            "DELETE FROM mcp_oauth_codes WHERE expires_at < now()",
            "DELETE FROM mcp_oauth_refresh_tokens WHERE expires_at < now()",
            "DELETE FROM mcp_oauth_clients
             WHERE COALESCE(last_used_at + interval '90 days', created_at + interval '7 days') < now()",
        ] {
            deleted += sqlx::query(statement)
                .execute(&self.pool)
                .await?
                .rows_affected();
        }
        Ok(deleted)
    }
}
