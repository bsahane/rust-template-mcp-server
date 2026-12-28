# Authentication

| `ENABLE_AUTH` | `USE_EXTERNAL_BROWSER_AUTH` | Mode | Needs |
|---|---|---|---|
| `false` | any | None: anyone who can connect can call the tools | |
| `true` | `true` | Local development: you log in once in your own browser | `SSO_*` |
| `true` | `false` | Full OAuth 2.1 for MCP clients | `SSO_*`, `POSTGRES_*`, and `SESSION_SECRET` in production |

`ENABLE_AUTH` defaults to `true`. `.env.example` turns it off so that the template runs right away. If settings are missing, the server lists all of them and does not start.

## Set up your SSO provider

Any provider works that supports the authorization code flow and token introspection, such as Keycloak, Red Hat SSO, Auth0 or Okta.

1. Create a confidential client. Allow the `authorization_code` and `refresh_token` grants.
2. Register the redirect URI `https://your-server/auth/callback/oidc`. For local use: `http://localhost:5001/auth/callback/oidc`.
3. Copy the endpoint URLs from the provider's `/.well-known/openid-configuration` into `SSO_AUTHORIZATION_URL`, `SSO_TOKEN_URL`, `SSO_INTROSPECTION_URL` and, if there is one, `SSO_REVOCATION_URL`.
4. Set `SSO_EXPECTED_AUDIENCE` to the audience your provider puts in tokens for this server. Without it, any valid token from the same provider is accepted, including one issued to an unrelated app.

For Google, set `SSO_INTROSPECTION_MODE=tokeninfo` and `SSO_INTROSPECTION_URL=https://oauth2.googleapis.com/tokeninfo`. The audience check is always on in this mode.

## Try the full flow

Set `ENABLE_AUTH=true` and the `SSO_*` values in `.env`, then:

```bash
make container PROFILE=auth
```

## How the full flow works

1. A client calls `/mcp` without a token. The 401 answer points to `/.well-known/oauth-protected-resource/mcp`, which leads it to the OAuth endpoints.
2. It registers itself at `/auth/register` and sends the user's browser to `/auth/authorize`.
3. The user sees which app is asking and where access will be sent, and approves.
4. The user logs in at the SSO provider and returns to `/auth/callback/oidc`.
5. The client trades a one-time code for the tokens at `/auth/token` and calls `/mcp` with the access token.

Each access token is checked with the provider and then trusted for `SSO_INTROSPECTION_CACHE_SECONDS`. A token revoked at the provider can keep working for that long. Set it to `0` to check every request.

A valid token proves who the caller is. It does not decide what they may do; see "Who is calling?" in the [tools guide](../template_mcp_server/src/tools/README.md).

## What is stored

| Table | Contents | Removed |
|---|---|---|
| `mcp_oauth_clients` | Client name, redirect URIs, hash of the secret | 90 days after last use, or 7 days if never used |
| `mcp_oauth_codes` | Hash of the code, and the user's tokens until the client collects them | On use, or after 60 seconds |
| `mcp_oauth_refresh_tokens` | Hash of the token and the client it belongs to | After 30 days |

The tokens in `mcp_oauth_codes` are not encrypted by the server. Use an encrypted disk for the database and limit who can read it.

## Local development mode

Set `ENABLE_AUTH=true` and `USE_EXTERNAL_BROWSER_AUTH=true`. Listing tools works at once. The first tool call opens your browser; log in, then repeat the call. The token is kept in memory and used for every caller, so this mode works only on localhost and never with `ENVIRONMENT=production`.

## Cursor

Current versions of Cursor work without special settings. Older ones leave out `client_id` at `/auth/token`; for those, set `COMPATIBLE_WITH_CURSOR=true`. PKCE stays required either way.

## Troubleshooting

| Problem | Cause |
|---|---|
| 403 "Host not allowed" | Set `MCP_HOST_ENDPOINT` to the URL clients use, or add the name to `MCP_ALLOWED_HOSTS` |
| 403 "Origin not allowed" | A browser app is calling: set `CORS_ENABLED=true` and add its address to `CORS_ORIGINS` |
| 401 after a successful login | The log says why, for example the wrong audience or an expired token |
| 503 from `/mcp` | The SSO provider cannot be reached, or it refuses `SSO_CLIENT_ID` and `SSO_CLIENT_SECRET` |
| "Login session missing or expired" | More than 10 minutes passed, cookies are blocked, or replicas have different `SESSION_SECRET` values |
| "cannot connect to PostgreSQL" | Check `POSTGRES_*`. Inside Compose the host is `postgres`, not `localhost` |
