-- Credentials are stored as SHA-256 digests only. They are 256-bit random values, so a fast
-- hash is enough: there is nothing to brute-force.

CREATE TABLE mcp_oauth_clients (
    client_id          TEXT PRIMARY KEY,
    client_secret_hash BYTEA,                -- NULL for public clients (PKCE only)
    client_name        TEXT NOT NULL,
    redirect_uris      TEXT[] NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at       TIMESTAMPTZ
);

CREATE TABLE mcp_oauth_codes (
    code_hash      BYTEA PRIMARY KEY,
    client_id      TEXT NOT NULL REFERENCES mcp_oauth_clients ON DELETE CASCADE,
    redirect_uri   TEXT NOT NULL,
    code_challenge TEXT NOT NULL,
    sso_tokens     JSONB NOT NULL,
    expires_at     TIMESTAMPTZ NOT NULL
);
CREATE INDEX mcp_oauth_codes_expires ON mcp_oauth_codes (expires_at);

-- Which client a refresh token was issued to, so another client cannot redeem it.
CREATE TABLE mcp_oauth_refresh_tokens (
    token_hash BYTEA PRIMARY KEY,
    client_id  TEXT NOT NULL REFERENCES mcp_oauth_clients ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX mcp_oauth_refresh_tokens_expires ON mcp_oauth_refresh_tokens (expires_at);
