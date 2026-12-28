# Contributing

1. Fork the repository, create a branch, and run `make install`.
2. Make your change, with a test that fails without it.
3. Run `make lint test-all pre-commit`.
4. Open a pull request. Describe what changes for users and how you tested it.

## Commits

Use [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `build:`, `ci:`, `chore:`. Mark breaking changes with `!`, as in `feat!: require PKCE`.

## Code

- `cargo fmt` and Clippy decide style. Clippy refuses `unwrap`, `panic!` and `unsafe` outside tests.
- Handle errors with `Result`. Callers see what they did wrong; details of our own failures go to the log only.
- Never log tokens, secrets, request bodies or query strings. Keep secrets in `SecretString`.
- Comments explain why, not what.
- New dependencies must pass `make audit`. Prefer the standard library or a crate already in use.

New tools follow the [tool conventions](template_mcp_server/src/tools/README.md). To report a vulnerability, see [SECURITY.md](SECURITY.md).
