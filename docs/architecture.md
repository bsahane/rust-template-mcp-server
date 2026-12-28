# Architecture

```mermaid
flowchart LR
    Client[MCP client] -->|/mcp| Checks
    Browser -->|/auth/*| OAuth
    subgraph Server
        Checks[Host and Origin check] --> Token[Token check] --> MCP[Tool dispatch] --> Tools
        OAuth[OAuth endpoints]
    end
    Token -->|introspect| SSO[SSO provider]
    OAuth --> SSO
    OAuth --> DB[(PostgreSQL)]
```

Without authentication there is no token check, no `/auth`, and no database.

## A request to `/mcp`

1. Middleware gives the request an ID, starts the time limit, and refuses it with 503 when too many are already running.
2. `check_host_and_origin` refuses unknown `Host` and `Origin` headers with 403. This stops web pages from reaching a server on the user's own machine (DNS rebinding).
3. `require_token` answers 401 with a pointer to the OAuth metadata when the token is missing or invalid. If the SSO provider is down it answers 503, so that clients keep their token.
4. The MCP SDK ([rmcp](https://crates.io/crates/rmcp)) parses the message and `mcp.rs` calls the tool.

## Files

| Python template | This project | Notes |
|---|---|---|
| `src/main.py` | `src/main.rs` | Adds graceful shutdown and `--healthcheck` |
| `src/api.py` | `src/api.rs` | |
| `src/mcp.py` | `src/mcp.rs` | |
| (inside FastMCP) | `src/sse.rs` | The Rust SDK has no SSE transport |
| `src/settings.py` | `src/settings.rs` | |
| `src/oauth/*.py` | `src/oauth/*.rs` | Same file names |
| `src/storage/storage_service.py` | `src/storage/storage_service.rs` | Tables are created by `migrations/*.sql` |
| `src/tools/*.py` | `src/tools/*.rs` | Same file names |
| `utils/pylogger.py` | `utils/logger.rs` | |
| | `utils/metrics.rs` | New |
| `pyproject.toml` | `Cargo.toml`, `deny.toml` | |
| `.containerignore` | `.dockerignore` | Docker and Podman both read it |

## Endpoints

| Path | Purpose |
|---|---|
| `POST /mcp` | MCP over Streamable HTTP |
| `GET /sse`, `POST /sse/message` | MCP over SSE, instead of `/mcp`, when `MCP_TRANSPORT_PROTOCOL=sse` |
| `GET /health` | The process is running. Use it for liveness |
| `GET /ready` | The database is reachable too. Use it for readiness |
| `GET /metrics` | Prometheus metrics, on `METRICS_PORT` only |
| `/.well-known/*`, `/auth/*` | OAuth; see [authentication](authentication.md) |

`http` and `streamable-http` are the same transport. The Python template treats them alike too.

## Sessions and scaling

With `MCP_STATELESS=true`, the default, each request stands alone and any replica can answer it. A login in progress is kept in an encrypted cookie, so replicas share it as long as they have the same `SESSION_SECRET`.

`MCP_STATELESS=false` and the `sse` transport keep sessions in memory. Run one replica, or route each client to the same one. You need sessions only for tools that send messages to the client while they run.

## Errors

- **A tool refuses its input:** HTTP 200 with `isError: true` and a message the model can act on.
- **A malformed or unknown MCP request:** a JSON-RPC error.
- **OAuth endpoints:** `{"error", "error_description"}`, as RFC 6749 defines.
- **A panic in a tool:** a JSON-RPC error without details, and the server keeps running.

## Metrics

| Name | Labels |
|---|---|
| `http_requests_total` | method, path, status |
| `http_request_duration_seconds` | method, path |
| `mcp_tool_calls_total` | tool, outcome |
| `mcp_tool_duration_seconds` | tool |

Labels never contain values a client chose, so clients cannot create endless series.
