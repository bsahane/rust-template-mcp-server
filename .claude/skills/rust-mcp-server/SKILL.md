---
name: rust-mcp-server
description: Create a new MCP server in Rust, or port an existing MCP server (Python, FastMCP, TypeScript, Node, Go or any other) to Rust, using the rust-template-mcp-server template with OAuth, metrics, tests and Docker/Podman/OpenShift deployment. Use this whenever the user wants to build, start, scaffold, port, convert, migrate or rewrite an MCP server in Rust, wants an existing MCP server to be faster or lighter, or wants to turn an API, script or database into a Rust MCP server, even if they do not mention the template.
---

# Rust MCP server from the template

The result is a separate project that builds, passes its tests and is compared with the original when there is one. The template already has transport, login, limits, metrics and deployment, so the work is almost only tools and their settings. Do not rebuild any of the rest.

Needs `git`, `python3` and Rust 1.94 or later. Porting also needs `npx`, and whatever runs the original.

## 1. Know what to build

**Porting:** read the original's code, then save what clients see today. This file is the contract to keep:

```bash
npx -y @modelcontextprotocol/inspector --cli <command that starts it> --method tools/list > old-tools.json
```

For a server on HTTP, use `--cli http://localhost:8000/mcp --transport http` instead. Pass variables with `-e NAME=value`. Starting the server runs its code and may contact real services, so ask first if it is not the user's own. Save the answers of a few read-only calls too (`--method tools/call --tool-name X --tool-arg a=1`). Do not call tools that change things.

Also run `--method resources/list` and `--method prompts/list`, and look for sampling, elicitation, progress messages and state kept between calls.

**New server:** agree on the tools: name, inputs, output, and which service or data each one uses. Fewer, well-described tools work better for agents than one per API endpoint.

**Tell the user before you start if any of this applies**, because it changes the result:

- The template has tools only. Resources and prompts need extra methods on `ServerHandler` in `mcp.rs`, or can often become a tool.
- It speaks HTTP, not stdio. A client that only starts local commands needs a bridge such as `npx mcp-remote http://localhost:5001/mcp`.
- State kept in memory between calls needs `MCP_STATELESS=false` and one replica, or a database.
- A library without a Rust equivalent may mean calling a service, or keeping that tool where it is.

## 2. Create the project

Run the script in this skill's folder. The folder must not exist yet:

```bash
python3 <this skill>/scripts/new_server.py weather-mcp ./weather-mcp
```

It copies the template, renames everything and shortens the README. It leaves `NOTICE` and `LICENSE` alone; keep both, as the Apache License requires.

Then work in the new folder, and read these first. They hold the conventions, and this skill does not repeat them:

- `docs/tutorial.md`: a complete tool, its registration and its test
- `<name>/src/tools/README.md`: rules for tools, settings, API keys, HTTP calls and permissions

## 3. Write the tools

One file per tool in `<name>/src/tools/`, registered in `mcp.rs`. When porting, keep names, parameters, defaults and results the same: agents and prompts already depend on them. If the original has a bug or a security hole, do not copy it. Fix it and say so.

| Original | Here |
|---|---|
| Type hints, Pydantic, zod | A struct with `Deserialize, JsonSchema`; `///` comments become descriptions |
| Default value | `#[serde(default)]`, or `#[serde(default = "function")]` |
| `Literal`, `z.enum` | An enum with `#[serde(rename_all = "...")]` and `#[schemars(inline)]` |
| Ranges and other checks | Check in the function and return `failure(...)`, with the original message |
| `ToolError`, `isError` | `failure(...)` |
| Other exceptions | Log the details, return a general `failure(...)` |
| Returns a dict or object | `CallToolResult::structured(...)` |
| Returns plain text | Return `String` |
| `os.environ`, `process.env` | A field in `settings.rs` |
| `httpx`, `requests`, `fetch` | One shared `reqwest::Client` |
| Blocking or CPU-heavy work | `tokio::task::spawn_blocking` |

Validate anything a caller sends before it reaches a URL path, file path, SQL or command, even if the original did not: the caller is a model that reads untrusted text. Use `.query(...)` for query strings, bound parameters for SQL, and no shell.

FastMCP also sends a plain-text result as `structuredContent: {"result": ...}`. A Rust `String` does not. Most clients read the text; if one reads the structured copy, set it as well.

## 4. Remove the examples

Do this once your own tools work, so that you always have a passing build:

- Delete the example files in `tools/`, their lines in `tools/mod.rs` and `mcp.rs`, and `src/assets/` with the Red Hat logo, which is a trademark.
- The tests use `multiply_numbers`. In `tests/test_mcp.rs` and `tests/test_main.rs`, use one of your tools that needs no network, and update the `TOOLS` list. Replace `tests/test_tools.rs`.
- Remove `examples/` and its line in the README, or adapt the clients.
- If a setting is required, give it a test value in `try_settings` (`tests/common/mod.rs`) and in `command` (`tests/test_main.rs`), or nothing will start. Set it for the container test in `.github/workflows/test.yml` too.

Test every tool: a normal call, each refusal, and a failure of the service behind it. Test against a small local axum server, never the real service.

## 5. Check

```bash
make lint test
```

```bash
make test-all
```

`make test-all` needs Docker or Podman. If something cannot run, say so instead of skipping it silently.

**When porting**, start the new server with `make local` and compare:

```bash
npx -y @modelcontextprotocol/inspector --cli http://localhost:5001/mcp --transport http --method tools/list > new-tools.json
```

```bash
for f in old new; do jq -S '.tools | sort_by(.name) | map({name, description, inputSchema})' $f-tools.json > $f.json; done; diff old.json new.json
```

Expect `$schema`, `format`, number limits and added descriptions. A different name, type, default or `required` list is a mistake. Then repeat the calls you saved and compare the answers.

## 6. Finish

- README: replace the TODO, list the tools, and add your settings to the table and to `.env.example`. For OpenShift, add them to `configmap.yaml` or the Secret.
- `Cargo.toml`: `description` and `keywords`. `SECURITY.md`: response times and contact that the new owner can keep.
- Search for leftovers: `grep -rniE 'multiply_numbers|redhat_logo|code_review|TODO' . --exclude-dir=target`

Report which tools were built, what differs from the original and why, which checks ran and their results, and what was not tested, above all login with the user's real SSO provider. Create a repository, commit or publish only if the user asks.
