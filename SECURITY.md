# Security

## Reporting a vulnerability

Do not open a public issue. Use **Report a vulnerability** on the repository's Security tab. Include the affected version, steps to reproduce, and the impact.

One person maintains this project, so please allow some time. The goal is a reply within a week and a first assessment within two. Serious problems are fixed first; there is no fixed deadline. If you hear nothing for two weeks, please add a comment to your report.

Once a fix is released, an advisory is published that credits you, unless you prefer otherwise.

Only the latest release is supported.

## What the server does

| Risk | Protection |
|---|---|
| Web pages reaching a local server | `Host` and `Origin` are checked on every MCP request |
| Stolen or replayed OAuth codes | Codes work once, for 60 seconds, for one client, with PKCE |
| Malicious apps using the user's SSO session | The user approves each app before the login |
| Login CSRF | The SSO `state` is tied to the browser by an encrypted cookie |
| Tokens meant for another service | `SSO_EXPECTED_AUDIENCE` (you must set it) |
| Database leaks | Client secrets, codes and refresh tokens are stored as hashes |
| Secrets in logs | Secrets have types that cannot be printed; query strings are never logged |
| Overload | Limits on body size, header time, request time and concurrency |
| Memory errors | `unsafe` is forbidden in this code |
| Container escape | Non-root, read-only, no capabilities, minimal image |
| Supply chain | Locked and audited dependencies, pinned actions and base images, signed releases with SBOM |

## What it does not do

- **Decide what a user may do.** Each tool must check the caller's permissions.
- **Limit requests per client.** Do that in a proxy or gateway.
- **Encrypt tokens in the database.** A user's tokens are readable there for up to 60 seconds after login.
- **Judge what tools return.** Text from outside can carry instructions aimed at the model.
