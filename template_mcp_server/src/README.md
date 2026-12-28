# Source layout

| File | Contents |
|---|---|
| `main.rs` | Startup, TLS, health check command, shutdown |
| `lib.rs` | Module list |
| `settings.rs` | Every environment variable, with validation |
| `api.rs` | HTTP routes, access control, middleware |
| `mcp.rs` | Tool registration and dispatch |
| `sse.rs` | The legacy SSE transport |
| `oauth/` | OAuth endpoints and calls to the SSO provider |
| `storage/` | PostgreSQL access and migrations |
| `tools/` | [One file per tool](tools/README.md) |
| `assets/` | [Files compiled into the binary](assets/README.md) |

Logging and metrics are in `../utils/`. See [docs/architecture.md](../../docs/architecture.md) for how the parts work together.
