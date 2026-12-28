# Template MCP Server (Rust)

A template for production [MCP](https://modelcontextprotocol.io/) servers: a Rust port of Red Hat's Python [template-mcp-server](https://github.com/redhat-data-and-ai/template-mcp-server). It has the same layout, tools, endpoints and environment variables, starts faster, uses far less memory, and closes the security gaps listed [below](#differences-from-the-python-template).

- **MCP** over Streamable HTTP, with SSE for older clients, using the official Rust SDK
- **Three example tools** and a [5-minute tutorial](docs/tutorial.md) for adding your own
- **OAuth 2.1** in front of your SSO provider, with PostgreSQL
- **Docker, Podman and OpenShift**, running without root on a read-only file system
- **JSON logs, Prometheus metrics**, health and readiness checks, graceful shutdown
- **CI** with tests, dependency audit, image scan, signed multi-architecture releases and SBOM

## Quick start

```bash
git clone https://github.com/bsahane/rust-template-mcp-server.git
```

```bash
cd rust-template-mcp-server
```

With Docker or Podman:

```bash
make container
```

Or with Rust 1.94 or later:

```bash
make local
```

Check it in another terminal:

```bash
curl http://localhost:5001/health
```

Then connect an MCP client to `http://localhost:5001/mcp`. Authentication is off in `.env.example`, and only your own machine can connect.

## Performance

Calls to `multiply_numbers` with 32 clients, on an Apple silicon Mac that was also doing other work. Ranges cover three alternating 5-second rounds.

| | Python template | Rust, default | Rust, `MCP_STATELESS=false` |
|---|---|---|---|
| Requests per second | 510 to 590 | 21,000 to 26,000 | 12,400 (one round) |
| Median response | 46 to 50 ms | 1.1 to 1.3 ms | 2.2 ms |
| 99th percentile | 127 to 405 ms | 4 to 7 ms | 9.4 ms |
| Startup | 2.1 to 2.7 s | 0.04 to 0.16 s | |
| Memory when idle | about 100 MB | under 10 MB | |

The Python server keeps sessions, so the last column is the closest like-for-like comparison. This tool does almost no work, so the numbers show the overhead of the server. A tool that waits for a database or an API will gain much less.

## Configuration

Settings come from environment variables or `.env`. Lists are JSON arrays or separated by commas. For any secret you can set `NAME_FILE` to a file path instead.

| Variable | Default | Description |
|---|---|---|
| `MCP_HOST` | `localhost` | Address to listen on |
| `MCP_PORT` | `5001` | Port, 1024 or higher |
| `MCP_TRANSPORT_PROTOCOL` | `http` | `http` or `streamable-http` (the same), or `sse` |
| `MCP_HOST_ENDPOINT` | `http://localhost:5001` | The URL clients use |
| `MCP_ALLOWED_HOSTS` | | More host names to accept; `*` accepts any |
| `MCP_STATELESS` | `true` | `false` keeps a session per client in memory |
| `MCP_SSL_CERTFILE`, `MCP_SSL_KEYFILE` | | Serve HTTPS |
| `MCP_REQUEST_TIMEOUT_SECONDS` | `60` | |
| `MCP_MAX_BODY_BYTES` | `4194304` | |
| `MCP_MAX_CONCURRENT_REQUESTS` | `1024` | More than this get a 503 |
| `METRICS_PORT` | off | Serves Prometheus metrics at `/metrics` |
| `LOG_LEVEL` | `INFO` | `PYTHON_LOG_LEVEL` works too |
| `ENVIRONMENT` | `development` | `production` refuses weak settings |
| `CORS_ENABLED` | `false` | Allow browser apps |
| `CORS_ORIGINS`, `CORS_METHODS`, `CORS_HEADERS` | `*` | |
| `CORS_CREDENTIALS` | `false` | Needs explicit lists above, not `*` |
| `ENABLE_AUTH` | `true` | See [authentication](docs/authentication.md) |
| `USE_EXTERNAL_BROWSER_AUTH` | `false` | Log in with your own browser; local development only |
| `COMPATIBLE_WITH_CURSOR` | `false` | Accept token requests without `client_id` |
| `SESSION_SECRET` | random | At least 32 characters. Required in production |
| `SSO_CLIENT_ID`, `SSO_CLIENT_SECRET`, `SSO_CALLBACK_URL` | | Your client at the SSO provider |
| `SSO_AUTHORIZATION_URL`, `SSO_TOKEN_URL`, `SSO_INTROSPECTION_URL` | | The provider's endpoints |
| `SSO_REVOCATION_URL` | | Lets clients revoke access tokens |
| `SSO_EXPECTED_AUDIENCE` | | Accept only tokens issued for this audience |
| `SSO_SCOPES` | `email,openid,profile` | |
| `SSO_INTROSPECTION_MODE` | `rfc7662` | `tokeninfo` for Google |
| `SSO_INTROSPECTION_CACHE_SECONDS` | `30` | How long a checked token is trusted |
| `POSTGRES_HOST`, `POSTGRES_DB`, `POSTGRES_USER`, `POSTGRES_PASSWORD` | | Only for full OAuth |
| `POSTGRES_PORT` | `5432` | |
| `POSTGRES_SSLMODE` | `prefer` | `verify-full` for a database across a network |
| `POSTGRES_POOL_SIZE`, `POSTGRES_MAX_CONNECTIONS` | `2`, `20` | Connections kept open, and the maximum |

## Differences from the Python template

The upstream version compared is commit `583039c`.

### Security problems fixed

| Python template | Here |
|---|---|
| Registering a client with a known name and redirect URI returns the existing client's secret | Always creates a new client |
| No approval page, so a malicious app can get a user's tokens from one click | The user approves each app |
| The SSO `state` is never checked (login CSRF) | Tied to the user's browser |
| Codes are not tied to a client, and two simultaneous requests can both redeem one | One client, one use |
| PKCE is skipped with `COMPATIBLE_WITH_CURSOR=True`, the value in `.env.example` | Always required |
| Token requests are logged with secrets and codes | Never logged |
| Secrets and tokens are stored in plain text | Hashes only, except the user's tokens for up to 60 seconds |
| Any web page can call a server on localhost (DNS rebinding) | `Host` and `Origin` are checked |
| Turning CORS on allows every origin, with credentials | That combination is refused |
| Setting only one of the TLS files silently serves plain HTTP | Refuses to start |
| Compose opens PostgreSQL to the network with the password `postgres` | Localhost only, random password |

### Things that did not work

- Refresh tokens and `/auth/revoke` were advertised but not functional. Both work.
- An SSO outage looked like an invalid token (401), which made clients log in again. It is now a 503.
- SSO calls blocked the whole server while they waited. They no longer do, and results are cached.
- The OpenShift ConfigMap had no `POSTGRES_HOST`, and each deployment overwrote the Secret with placeholders.

### Changes you may notice

- Requests under an unknown host name get a 403. Set `MCP_HOST_ENDPOINT` or `MCP_ALLOWED_HOSTS`.
- Failed tools set `isError: true`. The Python tools report success with an error inside.
- Existing OAuth clients must register again: the tables are new and start with `mcp_oauth_`.
- The `client_credentials` grant is gone. It returned a placeholder instead of a token.
- `/auth/*` and `/.well-known/*` exist only while authentication is on.
- There is no `/docs` page; FastAPI generated it.
- The default scopes no longer include `session:role-any`, which is specific to Snowflake.

## Use it for your own server

Create a copy under a new name. This needs Python 3 and renames everything, including the folders:

```bash
python3 .claude/skills/rust-mcp-server/scripts/new_server.py weather-mcp ../weather-mcp
```

Then [add your tools](docs/tutorial.md) and remove the examples. The logo is a Red Hat trademark. Keep `NOTICE` and `LICENSE`.

### With Claude Code

The `rust-mcp-server` skill does the whole job: it creates a server, or ports one from Python, TypeScript or another language and compares the two. Open this repository in Claude Code and ask, for example:

> Port the MCP server in ../my-python-server to Rust

To use the skill in every project:

```bash
mkdir -p ~/.claude/skills && cp -R .claude/skills/rust-mcp-server ~/.claude/skills/
```

## Documentation

| Guide | |
|---|---|
| [Tutorial](docs/tutorial.md) | Your first tool |
| [Architecture](docs/architecture.md) | How requests flow, and where each Python file went |
| [Authentication](docs/authentication.md) | SSO setup and troubleshooting |
| [Deployment](docs/deployment.md) | Docker, Podman, OpenShift, production checklist |
| [Development](docs/development.md) | Tests, logs, database changes |
| [CI/CD](docs/ci-cd.md) | Workflows and releases |
| [Examples](examples/README.md) | Python clients |
| [Contributing](CONTRIBUTING.md), [Security](SECURITY.md), [Changelog](CHANGELOG.md) | |

## License

[Apache 2.0](LICENSE). [NOTICE](NOTICE) lists what comes from the Python template.
