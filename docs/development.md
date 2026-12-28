# Development

You need Rust 1.94 or later and a C compiler. Docker or Podman is needed for the database tests, and [pre-commit](https://pre-commit.com/) for the hooks. `make deps` shows what is installed. You can also open the project in a dev container.

```bash
make install
```

```bash
make local
```

`make local` creates `.env` on first use. Real environment variables win over `.env`.

## Tests

| Command | Runs |
|---|---|
| `make test` | Everything that needs no database |
| `make test-all` | Everything, with PostgreSQL in a throwaway container |
| `make coverage` | Everything, with coverage. Needs `TEST_POSTGRES_*` pointing at a database |

| File | Covers |
|---|---|
| `tests/test_settings.rs` | Validation of the environment variables |
| `tests/test_tools.rs` | Each tool, called over HTTP |
| `tests/test_mcp.rs` | Stateless, session and SSE transports |
| `tests/test_api.rs` | Host and Origin checks, CORS, headers, size limits |
| `tests/test_oauth_controller.rs` | The OAuth flow, and attacks on it, against a stand-in SSO provider |
| `tests/test_main.rs` | The real binary: health check, TLS, slow clients, shutdown |

Small rules, such as PKCE and redirect URIs, are tested next to the code.

`TEST_POSTGRES_HOST`, `_PORT`, `_DB`, `_USER` and `_PASSWORD` point the tests at another database. The default is `postgres:postgres@127.0.0.1:5432`.

## Logs

Logs are JSON lines. Every line of a request carries its `x-request-id`. `LOG_LEVEL=DEBUG` covers this project's own code only, because some libraries write tokens at that level. `RUST_LOG` overrides it; do not use it in production.

## Database changes

Add a new numbered file to `template_mcp_server/src/storage/migrations/`. It runs at the next start. Never edit one that has been released.
